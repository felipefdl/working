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
use wreq::header::HeaderValue;
use wreq::{Method, StatusCode, Uri, Version};

use crate::browser::{self, Kind};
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
  let text = std::fs::read_to_string(path).map_err(|_| SignedOut("Sign in to start.".into()))?;
  serde_json::from_str(&text).context("cookies.json is not valid")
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

/// The session was refused: the cookies are missing, expired, or signed out.
#[derive(Debug)]
pub struct SignedOut(pub String);

impl std::fmt::Display for SignedOut {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(&self.0)
  }
}

impl std::error::Error for SignedOut {}

/// Whether `url` is Google's sign-in page, where a service sends a session it does not take.
pub(crate) fn asks_sign_in(url: &Uri) -> bool {
  let path = url.path();
  url.host() == Some("accounts.google.com")
    && ["/ServiceLogin", "/InteractiveLogin", "/signin", "/v3/signin"]
      .iter()
      .any(|page| path.starts_with(page))
}

const ACCOUNTS: &str = "https://accounts.google.com";

/// Loads a service's page (`page`, on the host `service`) as the user opening it in a tab: where the load ended and
/// the page's text.
///
/// A session that goes back to the service through Google's accounts comes to Safari as a page whose script posts a
/// form to the service's `/accounts/SetOSID`, rather than as a redirect there. That page is passed as Safari passes it,
/// once: its form is posted, and the answer the redirects end on is the load's. Any other page, a sign-in included, is
/// the load's answer as it came.
pub(crate) async fn open_page(
  client: &wreq::Client,
  page: &str,
  service: &str,
  timeout: Option<Duration>,
) -> wreq::Result<(Uri, String)> {
  let send = |request: wreq::RequestBuilder| match timeout {
    Some(limit) => request.timeout(limit).send(),
    None => request.send(),
  };
  let response = send(browser::get(client, Kind::Page, page)).await?;
  let landed = response.uri().clone();
  let text = response.text().await?;
  if landed.host() != ACCOUNTS.strip_prefix("https://") {
    return Ok((landed, text));
  }
  let Some(form) = set_osid_form(&text, service) else {
    return Ok((landed, text));
  };
  let body = url::form_urlencoded::Serializer::new(String::new())
    .extend_pairs(&form.fields)
    .finish();
  let request = browser::post(client, Kind::Form(ACCOUNTS), &form.action)
    .header("content-type", "application/x-www-form-urlencoded")
    .header("origin", ACCOUNTS)
    .header("referer", format!("{ACCOUNTS}/"))
    .body(body);
  let response = send(request).await?;
  let landed = response.uri().clone();
  Ok((landed, response.text().await?))
}

/// The form of Google's page that hands a session back to a service.
#[derive(Debug, PartialEq, Eq)]
struct SetOsidForm {
  /// `https://<service>/accounts/SetOSID`, as the form names it.
  action: String,
  /// The fields the form posts, in its order. Session material: never logged.
  fields: Vec<(String, String)>,
}

/// The page's form when the page is exactly the one that hands the session back to `service`: one form, posted to
/// `https://<service>/accounts/SetOSID`, carrying an `osidt` field. `None` for any other page.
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
    if ["submit", "button", "image", "reset"]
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

/// A tag's double-quoted attributes by lowercase name, their values with character references decoded.
#[expect(clippy::expect_used, reason = "a fixed pattern")]
fn attributes(tag: &str) -> std::collections::HashMap<String, String> {
  static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([A-Za-z][A-Za-z0-9_-]*)\s*=\s*"([^"]*)""#).expect("valid"));
  ATTRIBUTE
    .captures_iter(tag)
    .filter_map(|attribute| {
      Some((
        attribute.get(1)?.as_str().to_ascii_lowercase(),
        unescape(attribute.get(2)?.as_str()),
      ))
    })
    .collect()
}

/// `text` with HTML's character references (`&amp;`, `&#61;`, `&#x3d;`, and the like) decoded; an unknown one stays.
fn unescape(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find('&') {
    out.push_str(&rest[..start]);
    rest = &rest[start..];
    let decoded = rest.find(';').and_then(|end| {
      let reference = &rest[1..end];
      let character = match reference {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => reference
          .strip_prefix("#x")
          .or_else(|| reference.strip_prefix("#X"))
          .map(|hex| u32::from_str_radix(hex, 16))
          .or_else(|| reference.strip_prefix('#').map(str::parse::<u32>))
          .and_then(Result::ok)
          .and_then(char::from_u32),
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
    SignedOut(format!("{} asks you to sign in again.", self.service)).into()
  }

  /// Takes the answer of opening the service's session: a refusal signs the app out and is logged once.
  pub(crate) fn opened<T>(&self, result: Result<T>) -> Result<T> {
    match &result {
      Ok(_) => self.logged.store(false, Ordering::Relaxed),
      Err(error) => {
        if let Some(SignedOut(reason)) = error.downcast_ref::<SignedOut>() {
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
          return Err(SignedOut(reason.clone()).into());
        }
        if let Some(token) = &xsrf.token {
          return Ok(token.clone());
        }
      }
    }
    let result = match self.read_bootstrap().await {
      Err(error) if error.downcast_ref::<SignedOut>().is_some() => {
        // The cookies in use were rotated away (by a Meet call): take the saved ones and try once more.
        load_cookies(&self.jar.jar, &self.cookie_path)?;
        self.read_bootstrap().await
      },
      result => result,
    };
    match &result {
      Ok(_) => self.refused.store(false, Ordering::Relaxed),
      Err(error) => {
        if let Some(SignedOut(reason)) = error.downcast_ref::<SignedOut>() {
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
      ("hl", "en"),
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
      return Err(SignedOut("The Google session expired. Sign in again.".into()).into());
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
    .query(&[("rpcids", rpc), ("hl", "en"), ("rt", "c")])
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
      bail!("Drive answered {status}");
    }
    let page = response
      .headers()
      .get(wreq::header::CONTENT_TYPE)
      .and_then(|value| value.to_str().ok())
      .is_some_and(|kind| kind.starts_with("text/html"));
    if page {
      bail!("Drive answered with a page, not the file");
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
      bail!("the upload was refused ({})", start.status());
    }
    let target = start.headers().get("x-goog-upload-url").and_then(|value| value.to_str().ok());
    let target = target
      .ok_or_else(|| anyhow!("the upload was not given a destination"))?
      .to_string();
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
      bail!("the upload failed ({status})");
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
  refused: Option<String>,
}

/// Header every API request carries: who we are and which features the answers may use.
pub fn request_header() -> proto::RequestHeader {
  use proto::client_feature_capabilities::CapabilityLevel::FullySupported;
  let full = Some(FullySupported as i32);
  proto::RequestHeader {
    client_type: Some(proto::request_header::ClientType::Web as i32),
    client_version: Some(2440378181258),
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

#[cfg(test)]
mod tests {
  use wreq::Version;
  use wreq::cookie::{CookieStore, Cookies};
  use wreq::header::HeaderValue;

  use super::{SessionJar, SetOsidForm, asks_sign_in, set_cookie, set_osid_form, unescape};

  /// The `Cookie` header the jar sends to `url` over HTTP/1.1, when it sends one.
  fn sent(jar: &dyn CookieStore, url: &str) -> Option<String> {
    match jar.cookies(&url.parse().expect("url"), Version::HTTP_11) {
      Cookies::Compressed(value) => Some(value.to_str().expect("text").to_string()),
      _ => None,
    }
  }

  /// Google's hand-back page as Safari gets it, with made-up values.
  const HAND_BACK: &str = r#"<!DOCTYPE html><html><head><title>Redirecting</title></head><body>
<form id="f" method="POST" action="https://mail.google.com/accounts/SetOSID?authuser=0&amp;service=mail">
<input type="hidden" name="authuser" value="0">
<input type="hidden" name="continue" value="https://mail.google.com/mail/u/0/?a=1&amp;b=2">
<input type="hidden" name="osidt" value="made-up&#61;token&#x2B;1">
<noscript><input type="submit" name="nojssubmit" value="Continue"></noscript>
</form><script>document.getElementById("f").submit();</script></body></html>"#;

  #[test]
  fn the_hand_back_form_is_read_for_its_own_service() {
    let form = set_osid_form(HAND_BACK, "mail.google.com").expect("the form");
    assert_eq!(
      form,
      SetOsidForm {
        action: "https://mail.google.com/accounts/SetOSID?authuser=0&service=mail".into(),
        fields: vec![
          ("authuser".into(), "0".into()),
          ("continue".into(), "https://mail.google.com/mail/u/0/?a=1&b=2".into()),
          ("osidt".into(), "made-up=token+1".into()),
        ],
      }
    );
  }

  #[test]
  fn any_other_page_is_no_hand_back() {
    // Another service's form is never posted for this one.
    assert_eq!(set_osid_form(HAND_BACK, "calendar.google.com"), None);
    let elsewhere = HAND_BACK.replace("https://mail.google.com/accounts", "https://mail.example.com/accounts");
    assert_eq!(set_osid_form(&elsewhere, "mail.google.com"), None);
    let plain = HAND_BACK.replace("https://mail.google.com/accounts", "http://mail.google.com/accounts");
    assert_eq!(set_osid_form(&plain, "mail.google.com"), None);
    let other_path = HAND_BACK.replace("/accounts/SetOSID", "/accounts/Other");
    assert_eq!(set_osid_form(&other_path, "mail.google.com"), None);
    assert_eq!(set_osid_form(&HAND_BACK.replace("POST", "GET"), "mail.google.com"), None);
    assert_eq!(set_osid_form(&HAND_BACK.replace("osidt", "other"), "mail.google.com"), None);
    let two = HAND_BACK.replace("</body>", "<form method=\"POST\" action=\"/x\"></form></body>");
    assert_eq!(set_osid_form(&two, "mail.google.com"), None);
    // A sign-in page.
    let sign_in = r#"<form method="POST" action="https://accounts.google.com/v3/signin/identifier">
<input type="email" name="identifier" value=""></form>"#;
    assert_eq!(set_osid_form(sign_in, "mail.google.com"), None);
  }

  #[test]
  fn character_references_decode() {
    assert_eq!(unescape("a&amp;b&lt;&gt;&quot;&apos;&#61;&#x3D;&#X3d;"), "a&b<>\"'===");
    // Unknown or unfinished references stay as written.
    assert_eq!(unescape("&nbsp;&bogus &#xZZ; &"), "&nbsp;&bogus &#xZZ; &");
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
