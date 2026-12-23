//! Authenticated HTTP to chat.google.com: cookie session, XSRF token, and protobuf API calls.
#![allow(
  clippy::unreadable_literal,
  clippy::string_slice,
  clippy::indexing_slicing,
  clippy::as_conversions,
  reason = "bootstrap page scraping and protobuf request headers"
)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use prost::Message;
use regex::Regex;
use serde::Deserialize;
use wreq::cookie::{CookieStore, Cookies, Jar};
use wreq::header::{self, HeaderValue};
use wreq::redirect::Policy;
use wreq::{Method, StatusCode, Uri, Version};

use crate::browser::{self, Kind};
use crate::model::SignOutReason;
use crate::proto;

const ORIGIN: &str = "https://chat.google.com";
const API_BASE: &str = "https://chat.google.com/u/0/api";
/// Public web client key the Chat web app sends with every API call.
const API_KEY: &str = "AIzaSyD7InnYR3VKdb4j2rMUEbTCIr2VyEazl6k";

/// One cookie of the signed-in Google session.
#[derive(Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct SessionCookie {
  /// Cookie name.
  pub name: String,
  /// Cookie value.
  pub value: String,
  /// Cookie domain.
  pub domain: String,
  /// Cookie path. Defaults to `/`.
  #[serde(default = "root_path")]
  pub path: String,
}

/// Reads session cookies from the JSON file the app or `scripts/login.sh` writes.
pub fn read_cookies(path: &std::path::Path) -> Result<Vec<SessionCookie>> {
  let text = std::fs::read_to_string(path).map_err(|_| SignOutReason::FirstSignIn)?;
  serde_json::from_str(&text).context(tr!("auth.invalid_cookies"))
}

/// Puts the chat cookies of the file at `path` into `jar`, replacing same-named ones.
fn load_cookies(jar: &Jar, path: &std::path::Path) -> Result<()> {
  let url = ORIGIN.parse::<Uri>()?;
  for cookie in &read_cookies(path)? {
    let domain = cookie.domain.trim_start_matches('.');
    // The file also holds cookies of other Google hosts, kept for Meet calls; the chat API never sends those.
    if domain != "google.com" && domain != "chat.google.com" {
      continue;
    }
    // `__Host-` cookies must not carry a Domain attribute; everything else keeps the one it was issued for.
    let line = if cookie.name.starts_with("__Host-") || domain == "chat.google.com" {
      format!("{}={}; Path={}; Secure", cookie.name, cookie.value, cookie.path)
    } else {
      format!(
        "{}={}; Domain={}; Path={}; Secure",
        cookie.name, cookie.value, domain, cookie.path
      )
    };
    jar.add(line.as_str(), &url);
  }
  Ok(())
}

/// The chat session's cookie jar, which also keeps what Google sets while the session runs (it refreshes
/// cookies such as `SIDCC` on ordinary answers), until `Http::save_refreshed` writes that to the session file.
/// Without it the file would hold the cookies of the sign-in for as long as the session lasts.
#[derive(Default)]
struct SessionJar {
  jar: Jar,
  refreshed: Mutex<Vec<SessionCookie>>,
}

impl SessionJar {
  fn refreshed(&self) -> std::sync::MutexGuard<'_, Vec<SessionCookie>> {
    self.refreshed.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
  }
}

impl CookieStore for SessionJar {
  fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Uri) {
    let headers: Vec<&HeaderValue> = cookie_headers.collect();
    {
      let mut refreshed = self.refreshed();
      let set = headers.iter().filter_map(|header| set_cookie(header.to_str().ok()?, url));
      for cookie in set {
        refreshed.retain(|held| !same_cookie(held, &cookie));
        refreshed.push(cookie);
      }
    }
    self.jar.set_cookies(&mut headers.into_iter(), url);
  }

  fn cookies(&self, url: &Uri, version: Version) -> Cookies {
    self.jar.cookies(url, version)
  }
}

/// Two cookies are one when name, domain, and path agree.
pub(crate) fn same_cookie(a: &SessionCookie, b: &SessionCookie) -> bool {
  a.name == b.name && a.domain == b.domain && a.path == b.path
}

/// Reads a `Set-Cookie` header from `url` as a cookie of the session file: one for `chat.google.com` alone or
/// for every `google.com` host, written as the file writes them. A header that takes a cookie away, or sets one
/// for any other host, reads as none, and so does one for `google.com` that a host outside it sent: the file
/// keeps what this reads, whatever the requests' own jar refuses.
fn set_cookie(header: &str, url: &Uri) -> Option<SessionCookie> {
  let mut parts = header.split(';').map(str::trim);
  let (name, value) = parts.next()?.split_once('=')?;
  let mut domain = None;
  let mut path = None;
  for part in parts {
    let (key, setting) = part.split_once('=').unwrap_or((part, ""));
    match key.to_ascii_lowercase().as_str() {
      "domain" => domain = Some(setting.trim_start_matches('.').to_ascii_lowercase()),
      "path" => path = Some(setting),
      // How a cookie is taken away: no time left to live, or an expiry at the start of the epoch.
      "max-age" if setting.parse::<i64>().is_ok_and(|seconds| seconds <= 0) => return None,
      "expires" if setting.contains("1970") => return None,
      _ => {},
    }
  }
  if name.is_empty() || value.is_empty() {
    return None;
  }
  let domain = match domain.as_deref() {
    Some("google.com") if is_google(url) => ".google.com",
    None if url.host() == Some("chat.google.com") => "chat.google.com",
    _ => return None,
  };
  Some(SessionCookie {
    name: name.into(),
    value: value.into(),
    domain: domain.into(),
    path: path.filter(|path| !path.is_empty()).unwrap_or("/").into(),
  })
}

/// Whether `url` is an HTTPS address of `google.com` or a host under it: the only ones that set a cookie for
/// every `google.com` host.
fn is_google(url: &Uri) -> bool {
  url.scheme_str() == Some("https")
    && url
      .host()
      .is_some_and(|host| host == "google.com" || host.ends_with(".google.com"))
}

fn root_path() -> String {
  "/".into()
}

/// Whether `url` is Google's sign-in page, where a service sends a session it does not take.
pub(crate) fn asks_sign_in(url: &Uri) -> bool {
  let path = url.path();
  url.host() == Some("accounts.google.com")
    && ["/ServiceLogin", "/InteractiveLogin", "/signin", "/v3/signin"]
      .iter()
      .any(|page| path.starts_with(page))
}

const ACCOUNTS: &str = "https://accounts.google.com";
/// The redirects followed back to the service after the hand-back form, as many as a browser follows.
const HAND_BACK_REDIRECTS: usize = 10;

/// Where opening a service's page ended.
pub(crate) enum Landing {
  /// The page the load ended on, and its text: the service's own, a sign-in page, or any other.
  Page { landed: Uri, text: String },
  /// Google answered with a page that hands the session back to the service, and the hand-back did not end on a
  /// page: the page was not one this reads, or its redirects went where a browser would post the session's form
  /// again or did not end. The session was not refused: the service did not open.
  NotOpened,
}

/// Loads a service's page (`page`, on the host `service`) as the user opening it in a tab.
///
/// A session that goes back to the service through Google's accounts comes to Safari as a page whose script posts a
/// form to the service's `/accounts/SetOSID`, rather than as a redirect there. That page is passed as Safari passes it,
/// once: its form is posted, and the redirects back are followed here, each a new `GET` of the tab without the form's
/// `origin` and body headers, its `sec-fetch-site` the whole chain's. Any other page, a sign-in included, is the load's
/// answer as it came. The caller bounds the whole load in time.
pub(crate) async fn open_page(client: &wreq::Client, page: &str, service: &str) -> wreq::Result<Landing> {
  let response = browser::get(client, Kind::Page, page).send().await?;
  let landed = response.uri().clone();
  let text = response.text().await?;
  let form = match hand_back(&landed, &text, service) {
    HandBack::None => return Ok(Landing::Page { landed, text }),
    HandBack::NotUnderstood => {
      let lower = text.to_ascii_lowercase();
      tracing::warn!(
        "{service}: Google's page that hands the session back could not be read ({} forms, {} fields)",
        lower.matches("<form").count(),
        lower.matches("<input").count(),
      );
      return Ok(Landing::NotOpened);
    },
    HandBack::Post(form) => form,
  };
  let body = url::form_urlencoded::Serializer::new(String::new())
    .extend_pairs(&form.fields)
    .finish();
  let referrer = format!("{ACCOUNTS}/");
  let mut response = browser::post(client, Kind::Form(ACCOUNTS), &form.action)
    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
    .header(header::ORIGIN, ACCOUNTS)
    .header(header::REFERER, &referrer)
    .redirect(Policy::none())
    .body(body)
    .send()
    .await?;
  let mut site = browser::site(ACCOUNTS, &form.action);
  let mut redirects = 0;
  loop {
    let status = response.status();
    if !status.is_redirection() {
      let landed = response.uri().clone();
      return Ok(Landing::Page { landed, text: response.text().await? });
    }
    if redirects == HAND_BACK_REDIRECTS {
      tracing::warn!("{service}: the hand-back's redirects did not end");
      return Ok(Landing::NotOpened);
    }
    redirects += 1;
    // Only a redirect that turns the post into a `GET` is followed: a 307 or 308 would post the session's form again,
    // wherever it points.
    let next = [StatusCode::MOVED_PERMANENTLY, StatusCode::FOUND, StatusCode::SEE_OTHER]
      .contains(&status)
      .then(|| redirect_target(&response))
      .flatten();
    let Some(next) = next else {
      tracing::warn!("{service}: the hand-back's redirect ({status}) was not followed");
      return Ok(Landing::NotOpened);
    };
    site = site.max(browser::site(ACCOUNTS, &next));
    response = browser::redirected(client, Kind::Form(ACCOUNTS), site, &next)
      .header(header::REFERER, &referrer)
      .redirect(Policy::none())
      .send()
      .await?;
  }
}

/// Where a redirect answer sends the tab, when it is an HTTPS address.
fn redirect_target(response: &wreq::Response) -> Option<String> {
  let location = response.headers().get(header::LOCATION)?.to_str().ok()?;
  let next = url::Url::parse(&response.uri().to_string()).ok()?.join(location).ok()?;
  (next.scheme() == "https").then(|| next.into())
}

/// What Google's answer to a service's page load asks of the browser.
#[derive(Debug, PartialEq, Eq)]
enum HandBack {
  /// Nothing: the answer is the load's (the service's page, a sign-in page, or any other).
  None,
  /// Post this form, which hands the session back to the service.
  Post(SetOsidForm),
  /// The answer is a page of Google's accounts that hands the session back, but not as `set_osid_form` reads it.
  NotUnderstood,
}

/// What the page `page`, where a load of the service at the host `service` landed (`landed`), asks of the browser.
#[expect(clippy::expect_used, reason = "a fixed pattern")]
fn hand_back(landed: &Uri, page: &str, service: &str) -> HandBack {
  static HANDS_BACK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)<form\b[^>]*/accounts/setosid|\bname\s*=\s*["']?osidt\b"#).expect("valid"));
  if landed.host() != ACCOUNTS.strip_prefix("https://") {
    return HandBack::None;
  }
  if let Some(form) = set_osid_form(page, service) {
    return HandBack::Post(form);
  }
  if HANDS_BACK.is_match(page) {
    HandBack::NotUnderstood
  } else {
    HandBack::None
  }
}

/// The form of Google's page that hands a session back to a service.
#[derive(PartialEq, Eq)]
struct SetOsidForm {
  /// `https://<service>/accounts/SetOSID`, as the form names it.
  action: String,
  /// The fields the form posts, in its order. Session material: never logged.
  fields: Vec<(String, String)>,
}

/// The action and the fields' names: the values are session material.
impl std::fmt::Debug for SetOsidForm {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    let names: Vec<&str> = self.fields.iter().map(|(name, _)| name.as_str()).collect();
    formatter
      .debug_struct("SetOsidForm")
      .field("action", &self.action)
      .field("fields", &names)
      .finish_non_exhaustive()
  }
}

/// The page's form when the page is exactly the one that hands the session back to `service`: one form, posted to
/// `https://<service>/accounts/SetOSID`, carrying an `osidt` field. `None` for any other page. The fields are the
/// ones a script's `submit()` sends: no button, no disabled field.
#[expect(clippy::expect_used, reason = "fixed patterns")]
fn set_osid_form(page: &str, service: &str) -> Option<SetOsidForm> {
  static FORM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<form\b([^>]*)>(.*?)</form>").expect("valid"));
  static INPUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<input\b([^>]*)>").expect("valid"));
  let mut forms = FORM.captures_iter(page);
  let form = forms.next()?;
  if forms.next().is_some() || page.to_ascii_lowercase().matches("<form").count() != 1 {
    return None;
  }
  let form_attributes = attributes(form.get(1)?.as_str());
  if !form_attributes.get("method")?.eq_ignore_ascii_case("post") {
    return None;
  }
  let action = form_attributes.get("action")?.clone();
  let target = action.parse::<Uri>().ok()?;
  if target.scheme_str() != Some("https") || target.host() != Some(service) || target.path() != "/accounts/SetOSID" {
    return None;
  }
  let mut fields = Vec::new();
  for input in INPUT.captures_iter(form.get(2)?.as_str()) {
    let input = attributes(input.get(1)?.as_str());
    let kind = input.get("type").map_or("text", String::as_str);
    // A script's `submit()` sends no button.
    if input.contains_key("disabled")
      || ["submit", "button", "image", "reset"]
        .iter()
        .any(|button| kind.eq_ignore_ascii_case(button))
    {
      continue;
    }
    let Some(name) = input.get("name") else {
      continue;
    };
    fields.push((name.clone(), input.get("value").cloned().unwrap_or_default()));
  }
  fields
    .iter()
    .any(|(name, _)| name == "osidt")
    .then_some(SetOsidForm { action, fields })
}

/// A tag's attributes by lowercase name, as HTML reads them: double-quoted, single-quoted, unquoted, or bare (an
/// empty value), the first of a repeated name kept, values with character references decoded.
#[expect(clippy::expect_used, reason = "a fixed pattern")]
fn attributes(tag: &str) -> std::collections::HashMap<String, String> {
  static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|\s)([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?"#).expect("valid")
  });
  let mut found = std::collections::HashMap::new();
  for attribute in ATTRIBUTE.captures_iter(tag) {
    let Some(name) = attribute.get(1) else {
      continue;
    };
    let value = attribute
      .get(2)
      .or_else(|| attribute.get(3))
      .or_else(|| attribute.get(4))
      .map_or_else(String::new, |value| unescape(value.as_str()));
    found.entry(name.as_str().to_ascii_lowercase()).or_insert(value);
  }
  found
}

/// `text` with HTML's character references (`&amp;`, `&#61;`, `&#x3d;`, and the like) decoded; an unknown one stays.
fn unescape(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find('&') {
    out.push_str(&rest[..start]);
    rest = &rest[start..];
    let decoded = rest.find(';').and_then(|end| {
      let character = match &rest[1..end] {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        reference => numeric_reference(reference),
      }?;
      Some((character, end))
    });
    if let Some((character, end)) = decoded {
      out.push(character);
      rest = &rest[end + 1..];
    } else {
      out.push('&');
      rest = &rest[1..];
    }
  }
  out.push_str(rest);
  out
}

/// The character of a numeric reference (`#61`, `#x3d`) without its `&` and `;`. One that names no character (zero, a
/// surrogate, or past U+10FFFF) reads as U+FFFD, as HTML reads it.
fn numeric_reference(reference: &str) -> Option<char> {
  let number = reference.strip_prefix('#')?;
  let (digits, radix) = number.strip_prefix(['x', 'X']).map_or((number, 10), |hex| (hex, 16));
  if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
    return None;
  }
  Some(
    u32::from_str_radix(digits, radix)
      .ok()
      .filter(|&code| code != 0)
      .and_then(char::from_u32)
      .unwrap_or(char::REPLACEMENT_CHARACTER),
  )
}

/// Adds a line to `session.log`, beside the session file at `cookie_path`: when `who` refused the session, and how
/// long ago the session file was written. A file written moments ago was refused while fresh, an old one may only
/// have gone stale. Never a cookie's name or value.
fn log_refusal(cookie_path: &std::path::Path, who: &str) {
  let written = std::fs::metadata(cookie_path)
    .and_then(|file| file.modified())
    .ok()
    .and_then(|at| at.elapsed().ok())
    .map_or_else(|| "at an unknown time".to_string(), |age| format!("{} s before", age.as_secs()));
  let line = format!(
    "{} {who} refused the session; the session file was written {written}\n",
    jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S")
  );
  tracing::warn!("{}", line.trim_end());
  let log = std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(cookie_path.with_file_name("session.log"));
  if let Ok(mut log) = log {
    let _ = std::io::Write::write_all(&mut log, line.as_bytes());
  }
}

/// What Gmail or Google Calendar does when Google sends its session to the sign-in page: the app is signed out as
/// a whole, as when Chat is refused, rather than left running with one service dead. One sign-in serves them all,
/// so a session one of them refuses is not a whole session.
pub(crate) struct ServiceSession {
  service: &'static str,
  cookie_path: std::path::PathBuf,
  events: flume::Sender<crate::model::Event>,
  /// The refusal is in `session.log` already, until the session opens again.
  logged: AtomicBool,
}

impl ServiceSession {
  pub(crate) const fn new(
    service: &'static str,
    cookie_path: std::path::PathBuf,
    events: flume::Sender<crate::model::Event>,
  ) -> Self {
    Self {
      service,
      cookie_path,
      events,
      logged: AtomicBool::new(false),
    }
  }

  pub(crate) fn cookie_path(&self) -> &std::path::Path {
    &self.cookie_path
  }

  /// The error of a session that asked to sign in again.
  pub(crate) fn refused(&self) -> anyhow::Error {
    SignOutReason::Service(self.service).into()
  }

  /// Takes the answer of opening the service's session: a refusal signs the app out and is logged once.
  pub(crate) fn opened<T>(&self, result: Result<T>) -> Result<T> {
    match &result {
      Ok(_) => self.logged.store(false, Ordering::Relaxed),
      Err(error) => {
        if let Some(reason) = error.downcast_ref::<SignOutReason>() {
          if !self.logged.swap(true, Ordering::Relaxed) {
            log_refusal(&self.cookie_path, self.service);
          }
          let _ = self.events.send(crate::model::Event::SignedOut(reason.clone()));
        }
      },
    }
    result
  }
}

/// Where a Drive file opens in a browser: the address its attachment carries.
const DRIVE_OPEN: &str = "https://drive.google.com/open?id=";

/// The browser address of the Drive file `id`.
pub(crate) fn drive_open_url(id: &str) -> String {
  format!("{DRIVE_OPEN}{}", urlencoding::encode(id))
}

/// The download address of the Drive file a `drive_open_url` address opens; `None` for any other address.
pub(crate) fn drive_download_url(url: &str) -> Option<String> {
  let id = url.strip_prefix(DRIVE_OPEN)?;
  (!id.is_empty() && !id.contains('&'))
    .then(|| format!("https://drive.usercontent.google.com/download?id={id}&export=download"))
}

pub struct Http {
  /// Short requests: API calls and downloads.
  client: wreq::Client,
  /// Long-lived streaming requests, without an overall timeout.
  stream_client: wreq::Client,
  /// The session cookies, shared with both clients, and the file they come from. A Meet call rotates the
  /// session's cookies and saves the new ones to that file; they are read again when the old ones stop working.
  jar: Arc<SessionJar>,
  cookie_path: std::path::PathBuf,
  xsrf: RwLock<Xsrf>,
  /// One bootstrap read at a time: callers that wait on it take what the read before them found.
  refreshing: tokio::sync::Mutex<()>,
  /// Token the web app's page RPCs require, read with the XSRF token.
  page_token: RwLock<Option<String>>,
  request_id: AtomicU64,
  /// The session was refused and `session.log` has a line about it: one line a sign-out, however many
  /// requests run into it.
  refused: AtomicBool,
}

impl Http {
  pub fn from_cookie_file(path: &std::path::Path) -> Result<Self> {
    let jar = Arc::new(SessionJar::default());
    load_cookies(&jar.jar, path)?;

    // No default Origin or Referer: with them, attachment URLs answer 204 instead of redirecting to the file.
    let builder = || {
      browser::client()
        .cookie_provider(jar.clone())
        .connect_timeout(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(120))
        .tcp_nodelay(true)
    };
    Ok(Self {
      client: builder().timeout(Duration::from_secs(45)).build()?,
      stream_client: builder().build()?,
      jar,
      cookie_path: path.to_path_buf(),
      xsrf: RwLock::new(Xsrf::default()),
      refreshing: tokio::sync::Mutex::new(()),
      page_token: RwLock::new(None),
      request_id: AtomicU64::new(1),
      refused: AtomicBool::new(false),
    })
  }

  /// Takes the session file's cookies again, after a sign-in or a Meet call wrote it. What Google set for the
  /// session held before is dropped: it is not the file's session any more.
  pub fn reload_cookies(&self) -> Result<()> {
    self.jar.refreshed().clear();
    load_cookies(&self.jar.jar, &self.cookie_path)
  }

  /// Writes the cookies Google set since the last call into the session file, so the next launch, and the next
  /// Meet call, start from the session as it is now. Does nothing while there is no file: signed out.
  pub fn save_refreshed(&self) {
    let refreshed = std::mem::take(&mut *self.jar.refreshed());
    if refreshed.is_empty() || !self.cookie_path.is_file() {
      return;
    }
    if let Err(error) = crate::merge_session_cookies(&self.cookie_path, refreshed) {
      tracing::warn!("could not save the session's refreshed cookies: {error}");
    }
  }

  pub const fn stream_client(&self) -> &wreq::Client {
    &self.stream_client
  }

  pub fn xsrf(&self) -> Option<String> {
    self
      .xsrf
      .read()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .token
      .clone()
  }

  /// The token held and the generation it belongs to, read together.
  fn xsrf_state(&self) -> (Option<String>, u64) {
    let xsrf = self.xsrf.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    (xsrf.token.clone(), xsrf.generation)
  }

  pub fn set_xsrf(&self, token: String) {
    let mut xsrf = self.xsrf.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    xsrf.token = Some(token);
    xsrf.refused = None;
    xsrf.generation += 1;
  }

  /// Reads the XSRF token from the web app's bootstrap page. Also the cheapest check that the session is alive.
  /// A read already under way is waited for and its answer taken, rather than a second one made.
  pub async fn refresh_xsrf(&self) -> Result<String> {
    let (_, generation) = self.xsrf_state();
    self.refresh_since(generation).await
  }

  /// Reads the bootstrap page again unless a read finished after the token of `seen` was held: then its new
  /// token, or its refusal, is the answer.
  async fn refresh_since(&self, seen: u64) -> Result<String> {
    let _refreshing = self.refreshing.lock().await;
    {
      let xsrf = self.xsrf.read().unwrap_or_else(std::sync::PoisonError::into_inner);
      if xsrf.generation != seen {
        if let Some(reason) = &xsrf.refused {
          return Err(reason.clone().into());
        }
        if let Some(token) = &xsrf.token {
          return Ok(token.clone());
        }
      }
    }
    let result = match self.read_bootstrap().await {
      Err(error) if error.is::<SignOutReason>() => {
        // The cookies in use were rotated away (by a Meet call): take the saved ones and try once more.
        load_cookies(&self.jar.jar, &self.cookie_path)?;
        self.read_bootstrap().await
      },
      result => result,
    };
    match &result {
      Ok(_) => self.refused.store(false, Ordering::Relaxed),
      Err(error) => {
        if let Some(reason) = error.downcast_ref::<SignOutReason>() {
          let mut xsrf = self.xsrf.write().unwrap_or_else(std::sync::PoisonError::into_inner);
          xsrf.refused = Some(reason.clone());
          xsrf.generation += 1;
          drop(xsrf);
          self.note_refused();
        }
      },
    }
    result
  }

  /// Google refused the session, with the saved cookies too: `session.log` gets a line, once.
  fn note_refused(&self) {
    if self.refused.swap(true, Ordering::Relaxed) {
      return;
    }
    log_refusal(&self.cookie_path, "Google");
  }

  async fn read_bootstrap(&self) -> Result<String> {
    // `hs` identifies the captured Gmail build and its script, not the user's language.
    let hs = r#"["h_hs",null,null,[1,0],null,null,"gmail.pinto-server_20230730.06_p0",1,null,[15,38,36,35,26,30,41,18,24,11,21,14,6],null,null,"3Mu86PSulM4.en..es5",0,null,null,[0]]"#;
    // The page Gmail loads in its Chat frame.
    let response = browser::get(
      &self.client,
      Kind::Frame("https://mail.google.com"),
      "https://chat.google.com/u/0/mole/world",
    )
    .query(&[
      ("origin", "https://mail.google.com"),
      ("shell", "9"),
      ("hl", crate::language::tag()),
      ("wfi", "gtn-roster-iframe-id"),
      ("hs", hs),
    ])
    .header("referer", "https://mail.google.com/")
    .send()
    .await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
      bail!("bootstrap page answered {status}");
    }
    let marker = ">window.WIZ_global_data = ";
    let start = body
      .find(marker)
      .ok_or_else(|| anyhow!("bootstrap page has no WIZ_global_data"))?
      + marker.len();
    let end = body[start..]
      .find(";</script>")
      .ok_or_else(|| anyhow!("bootstrap data is not terminated"))?
      + start;
    let wiz: serde_json::Value = serde_json::from_str(&body[start..end]).context("bootstrap data is not JSON")?;
    if wiz["qwAQke"].as_str() == Some("AccountsSignInUi") {
      return Err(SignOutReason::Expired.into());
    }
    let token = wiz["SMqcke"]
      .as_str()
      .ok_or_else(|| anyhow!("bootstrap data has no XSRF token"))?
      .to_string();
    self.set_xsrf(token.clone());
    *self.page_token.write().unwrap_or_else(std::sync::PoisonError::into_inner) =
      wiz["SNlM0e"].as_str().map(str::to_string);
    Ok(token)
  }

  /// Calls one of the web app's page RPCs (`batchexecute`), which carry what the protobuf API lacks, such as
  /// message search. `arguments` is the RPC's JSON argument list; the answer is its JSON payload.
  pub async fn page_rpc(&self, rpc: &str, arguments: &serde_json::Value) -> Result<serde_json::Value> {
    let held = self
      .page_token
      .read()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .clone();
    let token = if let Some(token) = held {
      token
    } else {
      self.refresh_xsrf().await?;
      self
        .page_token
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or_else(|| anyhow!("bootstrap data has no page token"))?
    };
    let request = serde_json::json!([[[rpc, arguments.to_string(), null, "generic"]]]).to_string();
    let body = format!("f.req={}&at={}", urlencoding::encode(&request), urlencoding::encode(&token));
    let response = browser::post(
      &self.client,
      Kind::Fetch(ORIGIN),
      "https://chat.google.com/u/0/_/DynamiteWebUi/data/batchexecute",
    )
    .query(&[("rpcids", rpc), ("hl", crate::language::tag()), ("rt", "c")])
    .header("content-type", "application/x-www-form-urlencoded;charset=UTF-8")
    .header("x-same-domain", "1")
    .header("referer", "https://chat.google.com/")
    .body(body)
    .send()
    .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
      // The page token expires with the page; the next call reads a new one.
      *self.page_token.write().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
      bail!("{rpc} answered {status}");
    }
    // The answer is a stream of length-prefixed JSON lines; the one for this RPC starts with `[["wrb.fr"`.
    // Writes such as do-not-disturb often have no payload; the HTTP status is the answer. A refusal comes with a 200
    // too: no payload and an error at `[0][5]` (`[16, null, [[<error type>, …]]]` for an invalid argument).
    for line in text.lines().filter(|line| line.starts_with("[[\"wrb.fr\"")) {
      let envelope: serde_json::Value = serde_json::from_str(line)?;
      if let Some(payload) = envelope[0][2].as_str() {
        return Ok(serde_json::from_str(payload)?);
      }
      let error = &envelope[0][5];
      if !error.is_null() {
        let kind = error[2][0][0]
          .as_str()
          .unwrap_or_default()
          .rsplit('.')
          .next()
          .unwrap_or_default();
        bail!("{rpc} refused the request: {} {kind}", error[0]);
      }
    }
    Ok(serde_json::Value::Null)
  }

  /// Calls a Chat API endpoint with a binary protobuf body and decodes the protobuf answer.
  pub async fn api<Req: Message, Resp: Message + Default>(&self, endpoint: &str, request: &Req) -> Result<Resp> {
    let body = prost::bytes::Bytes::from(request.encode_to_vec());
    let result = self.api_once(endpoint, body.clone()).await;
    match stale(&result) {
      Some(seen) => {
        self.refresh_since(seen).await?;
        self.api_once(endpoint, body).await
      },
      None => result,
    }
  }

  /// The token to send and its generation, read from the bootstrap page when none is held.
  async fn token(&self) -> Result<(String, u64)> {
    match self.xsrf_state() {
      (Some(token), generation) => Ok((token, generation)),
      (None, generation) => {
        self.refresh_since(generation).await?;
        match self.xsrf_state() {
          (Some(token), generation) => Ok((token, generation)),
          (None, _) => bail!("bootstrap data has no XSRF token"),
        }
      },
    }
  }

  async fn api_once<Resp: Message + Default>(&self, endpoint: &str, body: prost::bytes::Bytes) -> Result<Resp> {
    let (token, generation) = self.token().await?;
    let counter = self.request_id.fetch_add(1, Ordering::Relaxed).to_string();
    let response = browser::post(&self.client, Kind::Fetch(ORIGIN), &format!("{API_BASE}/{endpoint}"))
      .query(&[("c", counter.as_str()), ("rt", "b"), ("alt", "proto"), ("key", API_KEY)])
      .header("content-type", "application/x-protobuf")
      .header("x-framework-xsrf-token", token)
      .header("x-goog-encode-response-if-executable", "base64")
      .body(body)
      .send()
      .await?;
    let status = response.status();
    let base64_encoded = response
      .headers()
      .get("x-goog-safety-encoding")
      .is_some_and(|value| value == "base64");
    let bytes = response.bytes().await?;
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
      return Err(StaleToken(generation).into());
    }
    if !status.is_success() {
      let body = String::from_utf8_lossy(&bytes);
      let body = body.chars().take(300).collect::<String>();
      bail!("{endpoint} answered {status}: {body}");
    }
    let decoded = if base64_encoded {
      Resp::decode(BASE64.decode(&bytes)?.as_slice())
    } else {
      Resp::decode(bytes)
    };
    decoded.with_context(|| format!("{endpoint} answer does not decode"))
  }

  /// Calls a Chat API endpoint the way the web app does for requests the protobuf schema here cannot express: the
  /// body and the answer are the positional JSON form of the protobuf messages (index `n` is field `n + 1`).
  pub async fn api_json(&self, endpoint: &str, request: &serde_json::Value) -> Result<serde_json::Value> {
    let result = self.api_json_once(endpoint, request).await;
    match stale(&result) {
      Some(seen) => {
        self.refresh_since(seen).await?;
        self.api_json_once(endpoint, request).await
      },
      None => result,
    }
  }

  async fn api_json_once(&self, endpoint: &str, request: &serde_json::Value) -> Result<serde_json::Value> {
    let (token, generation) = self.token().await?;
    let counter = self.request_id.fetch_add(1, Ordering::Relaxed).to_string();
    let response = browser::post(&self.client, Kind::Fetch(ORIGIN), &format!("{API_BASE}/{endpoint}"))
      .query(&[("c", counter.as_str())])
      .header("content-type", "application/json")
      .header("x-framework-xsrf-token", token)
      .header("referer", "https://chat.google.com/")
      .body(request.to_string())
      .send()
      .await?;
    let status = response.status();
    let text = response.text().await?;
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
      return Err(StaleToken(generation).into());
    }
    if !status.is_success() {
      let body = text.chars().take(300).collect::<String>();
      bail!("{endpoint} answered {status}: {body}");
    }
    // The answer starts with an anti-JSON-hijacking line.
    let json = text.trim_start_matches(")]}'").trim_start();
    serde_json::from_str(json).with_context(|| format!("{endpoint} answer is not JSON"))
  }

  /// Plain authenticated GET of an image or file the Chat page shows, following redirects.
  pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
    let response = browser::get(&self.client, Kind::Image(ORIGIN), url).send().await?;
    let status = response.status();
    if !status.is_success() {
      bail!("GET answered {status}");
    }
    // Reuses the answer's buffer when it holds it alone.
    Ok(Vec::from(response.bytes().await?))
  }

  /// A Drive file's bytes from its `drive_download_url`. Drive serves a file as `application/octet-stream`, so an
  /// answer that is a page is never the file: it asks to sign in, to request access, or to confirm a file too large
  /// for its virus scan.
  pub async fn get_drive_file(&self, url: &str) -> Result<Vec<u8>> {
    let response = browser::get(&self.client, Kind::Download(ORIGIN), url).send().await?;
    let status = response.status();
    if !status.is_success() {
      bail!(tr!("google.drive_status", status = status));
    }
    let page = response
      .headers()
      .get(wreq::header::CONTENT_TYPE)
      .and_then(|value| value.to_str().ok())
      .is_some_and(|kind| kind.starts_with("text/html"));
    if page {
      bail!(tr!("google.drive_page"));
    }
    Ok(Vec::from(response.bytes().await?))
  }

  /// Uploads a file to attach to a message in the conversation with the plain id `group`. The answer is what
  /// the message carries as its attachment.
  pub async fn upload(&self, group: &str, name: &str, mime: &str, bytes: Vec<u8>) -> Result<proto::UploadMetadata> {
    // Two steps, as the web app does: ask where the bytes go, then put them there.
    let start = browser::post(&self.client, Kind::Fetch(ORIGIN), "https://chat.google.com/uploads")
      .query(&[("group_id", group), ("key", API_KEY)])
      .header("x-goog-upload-protocol", "resumable")
      .header("x-goog-upload-command", "start")
      .header("x-goog-upload-content-length", bytes.len())
      .header("x-goog-upload-content-type", mime)
      .header("x-goog-upload-file-name", HeaderValue::from_bytes(name.as_bytes())?)
      .send()
      .await?;
    if !start.status().is_success() {
      bail!(tr!("google.upload_refused", status = start.status()));
    }
    let target = start.headers().get("x-goog-upload-url").and_then(|value| value.to_str().ok());
    let target = target.ok_or_else(|| anyhow!(tr!("google.upload_destination")))?.to_string();
    // No overall timeout: a large file takes as long as the connection needs.
    let sent = browser::request(&self.stream_client, Method::PUT, Kind::Fetch(ORIGIN), &target)
      .header("x-goog-upload-protocol", "resumable")
      .header("x-goog-upload-command", "upload, finalize")
      .header("x-goog-upload-offset", "0")
      .body(bytes)
      .send()
      .await?;
    let status = sent.status();
    let answer = sent.bytes().await?;
    if !status.is_success() {
      bail!(tr!("google.upload_failed", status = status));
    }
    let decoded = BASE64.decode(&answer).context("the upload answer is not base64")?;
    proto::UploadMetadata::decode(decoded.as_slice()).context("the upload answer does not decode")
  }
}

/// The API refused the XSRF token of the generation it carries.
#[derive(Debug)]
struct StaleToken(u64);

impl std::fmt::Display for StaleToken {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("the request token was refused")
  }
}

impl std::error::Error for StaleToken {}

/// The generation of the token the API refused, when that is why `result` failed.
fn stale<T>(result: &Result<T>) -> Option<u64> {
  result.as_ref().err()?.downcast_ref::<StaleToken>().map(|stale| stale.0)
}

/// The XSRF token, with a generation that moves each time the token changes or a bootstrap read is refused.
#[derive(Default)]
struct Xsrf {
  token: Option<String>,
  generation: u64,
  /// Why the last bootstrap read was refused, until a token arrives.
  refused: Option<SignOutReason>,
}

/// Header every API request carries: who we are and which features the answers may use.
pub fn request_header() -> proto::RequestHeader {
  request_header_for(crate::language::tag())
}

fn request_header_for(locale: &str) -> proto::RequestHeader {
  use proto::client_feature_capabilities::CapabilityLevel::FullySupported;
  let full = Some(FullySupported as i32);
  proto::RequestHeader {
    client_type: Some(proto::request_header::ClientType::Web as i32),
    client_version: Some(2440378181258),
    locale: Some(locale.to_string()),
    client_feature_capabilities: Some(proto::ClientFeatureCapabilities {
      // Both tombstone levels, so that a deleted message comes as its tombstone. `tombstone_level` alone makes
      // `list_topics` answer 500 for spaces.
      tombstone_level: full,
      tombstone_in_dms_and_ufrs_level: full,
      spam_room_invites_level: full,
      rich_text_viewing_level: full,
      quoted_message_support_level: full,
      custom_hyperlink_level: full,
      snippets_for_named_rooms: full,
      longer_group_snippets_level: full,
      can_handle_batch_reaction_update: full,
      dm_inline_threading_support_level: full,
      named_gdms_support_level: full,
      // Without it, messages come back without their labels, and so without the user's star.
      starred_shortcut_level: full,
      // Without it, a forward is stored as a quote in reply.
      forward_level: full,
      // Without it, `list_members` reports a manager as a plain member.
      manager_role_level: full,
      ..Default::default()
    }),
    ..Default::default()
  }
}

/// The web app's positional JSON header has a different client version and capability list from protobuf.
pub(crate) fn web_request_header() -> Result<serde_json::Value> {
  web_request_header_for(crate::language::tag())
}

fn web_request_header_for(locale: &str) -> Result<serde_json::Value> {
  const TEMPLATE: &str = "[0,3,1,null,[null,null,null,null,2,2,null,2,2,2,2,null,null,null,null,2,2,2,2,2,2,2,2,2,2,2,2,2,2,null,null,2,2,null,null,2,2,2,null,null,null,null,2,2,2,2,null,2,null,null,2,null,2,2,2,2,null,2,null,2,2,2,2,2,2,2,2,2,2,2,null,2,2,null,2,2,null,2]]";
  let mut header: serde_json::Value = serde_json::from_str(TEMPLATE)?;
  header[3] = locale.into();
  Ok(header)
}

#[cfg(test)]
mod tests {
  use wreq::Version;
  use wreq::cookie::{CookieStore, Cookies};
  use wreq::header::HeaderValue;

  use super::{HandBack, SessionJar, SetOsidForm, asks_sign_in, attributes, hand_back, set_cookie, unescape};

  #[test]
  fn chat_headers_agree_on_field_four_without_replacing_capabilities() {
    for locale in ["en", "pt-BR"] {
      let proto = super::request_header_for(locale);
      assert_eq!(proto.locale.as_deref(), Some(locale));
      assert!(proto.client_feature_capabilities.is_some());
      let web = super::web_request_header_for(locale).expect("web header");
      assert_eq!(web[3], locale);
      assert_eq!(web[4][4], 2);
    }
  }

  /// The `Cookie` header the jar sends to `url` over HTTP/1.1, when it sends one.
  fn sent(jar: &dyn CookieStore, url: &str) -> Option<String> {
    match jar.cookies(&url.parse().expect("url"), Version::HTTP_11) {
      Cookies::Compressed(value) => Some(value.to_str().expect("text").to_string()),
      _ => None,
    }
  }

  /// Google's hand-back page with the shape Safari gets (its tags, attributes, and fields, as read live), with
  /// made-up values.
  const HAND_BACK: &str = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Redirecting</title>
<script nonce="made-up">var started = Date.now();</script></head><body>
<form jsname="made-up" action="https://mail.google.com/accounts/SetOSID?authuser=0&amp;service=mail" method="POST" id="hiddenpost">
<input type="hidden" name="authuser" value="0">
<input type="hidden" name="continue" value="https://mail.google.com/mail/u/0/?a=1&amp;b=2">
<input type="hidden" name="osidt" value="made-up&#61;token&#x2B;1">
<noscript><input type="submit" name="nojssubmit" id="nojssubmit" value="Continue"></noscript>
</form><script nonce="made-up">document.getElementById('hiddenpost').submit();</script></body></html>"#;

  /// The page's form, as `hand_back` reads it at an address of Google's accounts.
  fn at_accounts(page: &str, service: &str) -> HandBack {
    let landed = "https://accounts.google.com/ServiceLogin?service=mail&passive=1209600&osid=1"
      .parse()
      .expect("url");
    hand_back(&landed, page, service)
  }

  fn mail_form(osidt: &str) -> SetOsidForm {
    SetOsidForm {
      action: "https://mail.google.com/accounts/SetOSID?authuser=0&service=mail".into(),
      fields: vec![
        ("authuser".into(), "0".into()),
        ("continue".into(), "https://mail.google.com/mail/u/0/?a=1&b=2".into()),
        ("osidt".into(), osidt.into()),
      ],
    }
  }

  #[test]
  fn the_hand_back_form_is_posted_for_its_own_service() {
    assert_eq!(
      at_accounts(HAND_BACK, "mail.google.com"),
      HandBack::Post(mail_form("made-up=token+1"))
    );
    // As HTML reads them: single quotes, the first of a repeated attribute, no disabled field.
    let quoted = HAND_BACK
      .replace(r#"method="POST""#, r#"method='POST' action="https://elsewhere.example.com/""#)
      .replace(
        r#"name="osidt" value="made-up&#61;token&#x2B;1""#,
        "name='osidt' value='made-up'",
      )
      .replace("</form>", r#"<input type="hidden" name="extra" value="1" disabled></form>"#);
    assert_eq!(at_accounts(&quoted, "mail.google.com"), HandBack::Post(mail_form("made-up")));
  }

  #[test]
  fn a_hand_back_this_cannot_take_is_not_posted_and_not_a_refusal() {
    let not_taken = [
      // Another service's form is never posted for this one.
      HAND_BACK.to_string(),
      HAND_BACK.replace("https://mail.google.com/accounts", "https://mail.example.com/accounts"),
      HAND_BACK.replace("https://mail.google.com/accounts", "http://mail.google.com/accounts"),
      HAND_BACK.replace("POST", "GET"),
      HAND_BACK.replace(r#"name="osidt""#, r#"name="other""#),
      HAND_BACK.replace("</body>", r#"<form method="POST" action="/x"></form></body>"#),
    ];
    for (index, page) in not_taken.iter().enumerate() {
      let service = if index == 0 {
        "calendar.google.com"
      } else {
        "mail.google.com"
      };
      assert_eq!(at_accounts(page, service), HandBack::NotUnderstood, "page {index}");
    }
    let other_path = HAND_BACK.replace("/accounts/SetOSID", "/accounts/Other");
    assert_eq!(at_accounts(&other_path, "mail.google.com"), HandBack::NotUnderstood);
  }

  #[test]
  fn any_other_page_is_the_loads_answer() {
    // A sign-in page: the caller's `asks_sign_in` refuses the session.
    let sign_in = r#"<form method="POST" action="https://accounts.google.com/v3/signin/identifier">
<input type="email" name="identifier" value=""></form>"#;
    assert_eq!(at_accounts(sign_in, "mail.google.com"), HandBack::None);
    assert_eq!(
      at_accounts("<p>This service is not available.</p>", "mail.google.com"),
      HandBack::None
    );
    // The service's own page is the answer, whatever it holds.
    let service = "https://mail.google.com/mail/u/0/".parse().expect("url");
    assert_eq!(hand_back(&service, HAND_BACK, "mail.google.com"), HandBack::None);
  }

  #[test]
  fn the_form_shows_no_value_when_printed() {
    let printed = format!("{:?}", mail_form("made-up-secret"));
    assert!(printed.contains("osidt"));
    assert!(!printed.contains("made-up-secret"));
    assert!(!printed.contains("mail/u/0"));
  }

  #[test]
  fn attributes_read_as_html_reads_them() {
    let read = attributes(r#" Name="a" value='b&amp;c' NAME="later" checked id=plain data-x="1""#);
    assert_eq!(read["name"], "a");
    assert_eq!(read["value"], "b&c");
    assert_eq!(read["checked"], "");
    assert_eq!(read["id"], "plain");
    // A name inside another attribute's value is not an attribute.
    assert!(!attributes(r#" title="x action=y""#).contains_key("action"));
    assert!(!read.contains_key("x"));
  }

  #[test]
  fn character_references_decode() {
    assert_eq!(unescape("a&amp;b&lt;&gt;&quot;&apos;&#61;&#x3D;&#X3d;"), "a&b<>\"'===");
    // Unknown or unfinished references stay as written.
    assert_eq!(unescape("&nbsp;&bogus &#xZZ; &# ; &"), "&nbsp;&bogus &#xZZ; &# ; &");
    // A reference to no character reads as U+FFFD, never as NUL.
    assert_eq!(unescape("&#0;&#x0;&#xD800;&#1114112;&#99999999999;"), "\u{FFFD}".repeat(5));
  }

  #[test]
  fn only_the_sign_in_page_asks_to_sign_in() {
    let asks = |url: &str| asks_sign_in(&url.parse().expect("url"));
    assert!(asks("https://accounts.google.com/ServiceLogin?service=mail&passive=1"));
    assert!(asks("https://accounts.google.com/v3/signin/identifier?continue=x"));
    assert!(asks("https://accounts.google.com/InteractiveLogin"));
    // A service the account does not have is not a refused session.
    assert!(!asks("https://accounts.google.com/ServiceNotAllowed?service=mail"));
    assert!(!asks("https://mail.google.com/mail/u/0/"));
    assert!(!asks("https://accounts.example.com/ServiceLogin"));
  }

  fn from(host: &str, header: &str) -> Option<(String, String, String, String)> {
    let url = format!("https://{host}/u/0/").parse().expect("url");
    set_cookie(header, &url).map(|cookie| (cookie.name, cookie.value, cookie.domain, cookie.path))
  }

  #[test]
  fn set_cookie_reads_what_the_session_file_holds() {
    let all = |name: &str, value: &str, domain: &str| Some((name.into(), value.into(), domain.into(), "/".into()));
    assert_eq!(
      from(
        "chat.google.com",
        "SIDCC=a=b; expires=Tue, 16-Nov-2027 03:20:21 GMT; path=/; domain=.google.com"
      ),
      all("SIDCC", "a=b", ".google.com")
    );
    // No Domain: the cookie of the host that set it.
    assert_eq!(
      from("chat.google.com", "COMPASS=x; path=/; Secure; HttpOnly"),
      all("COMPASS", "x", "chat.google.com")
    );
    assert_eq!(
      from("chat.google.com", "OSID=x; Domain=google.com"),
      all("OSID", "x", ".google.com")
    );
  }

  #[test]
  fn set_cookie_skips_removals_and_other_hosts() {
    assert_eq!(from("chat.google.com", "SID=; path=/; domain=.google.com"), None);
    assert_eq!(from("chat.google.com", "SID=x; Max-Age=0; domain=.google.com"), None);
    assert_eq!(
      from(
        "chat.google.com",
        "SID=EXPIRED; expires=Thu, 01-Jan-1970 00:00:00 GMT; domain=.google.com"
      ),
      None
    );
    assert_eq!(from("lh3.googleusercontent.com", "NID=x; path=/"), None);
    assert_eq!(from("chat.google.com", "NID=x; domain=.example.com"), None);
    // Any host can name `google.com` in a header; only a `google.com` host over HTTPS sets its cookies.
    assert_eq!(from("images.example.com", "SID=x; path=/; domain=.google.com"), None);
    assert_eq!(from("notgoogle.com", "SID=x; domain=google.com"), None);
    assert_eq!(from("google.com.example.com", "SID=x; domain=google.com"), None);
    let plain = "http://chat.google.com/".parse().expect("url");
    assert!(set_cookie("SID=x; domain=google.com", &plain).is_none());
  }

  #[test]
  fn the_jar_keeps_no_google_cookie_from_another_host() {
    let jar = SessionJar::default();
    let url = "https://images.example.com/card.png".parse().expect("url");
    let header = HeaderValue::from_static("SID=x; path=/; domain=.google.com");
    jar.set_cookies(&mut std::iter::once(&header), &url);
    assert!(jar.refreshed().is_empty());
    assert!(sent(&jar, "https://chat.google.com/").is_none());
  }

  #[test]
  fn the_jar_keeps_the_newest_of_each_refreshed_cookie() {
    let jar = SessionJar::default();
    let url = "https://chat.google.com/u/0/".parse().expect("url");
    let headers = ["SIDCC=one; path=/; domain=.google.com", "SIDCC=two; path=/; domain=.google.com"]
      .map(|header| HeaderValue::from_str(header).expect("header"));
    jar.set_cookies(&mut headers.iter(), &url);
    let refreshed = jar.refreshed();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].value, "two");
    drop(refreshed);
    // The requests send it too.
    assert_eq!(sent(&jar, "https://chat.google.com/u/0/").as_deref(), Some("SIDCC=two"));
  }
}
