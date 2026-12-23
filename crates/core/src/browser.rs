//! The one browser the engine presents to Google, matching the app's own webviews on each OS: Safari on macOS
//! (`WKWebView`) and on Linux (`WebKitGTK`, which presents Safari's agent because Google's sign-in refuses its own),
//! and Microsoft Edge on Windows (`WebView2`). The TLS and HTTP/2 handshakes come from that browser's `wreq-util`
//! profile; the request headers are the ones the browser sends for each kind of request (`Kind`), in its order.
//! Nothing else in the engine names a profile, a user agent, or a browser header.

use std::sync::LazyLock;
use std::time::Duration;

use wreq::header::{
  ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue, ORIGIN,
  OrigHeaderMap, REFERER, USER_AGENT,
};
use wreq::tls::trust::CertStore;
use wreq::{Client, ClientBuilder, IntoEmulation as _, Method, RequestBuilder};
use wreq_util::{Platform, Profile};

/// Safari 26's handshakes are byte for byte those of `WKWebView` on macOS 26 and later. Linux presents the same Safari
/// as macOS, the agent its `WebKitGTK` webviews claim.
#[cfg(not(target_os = "windows"))]
const BROWSER: (Profile, Platform, Family) = (Profile::Safari26, Platform::MacOS, Family::Safari);
#[cfg(target_os = "windows")]
const BROWSER: (Profile, Platform, Family) = (Profile::Edge148, Platform::Windows, Family::Chromium);

const SEC_CH_UA: HeaderName = HeaderName::from_static("sec-ch-ua");
const SEC_CH_UA_MOBILE: HeaderName = HeaderName::from_static("sec-ch-ua-mobile");
const SEC_CH_UA_PLATFORM: HeaderName = HeaderName::from_static("sec-ch-ua-platform");
const SEC_FETCH_DEST: HeaderName = HeaderName::from_static("sec-fetch-dest");
const SEC_FETCH_MODE: HeaderName = HeaderName::from_static("sec-fetch-mode");
const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const SEC_FETCH_USER: HeaderName = HeaderName::from_static("sec-fetch-user");
const UPGRADE_INSECURE_REQUESTS: HeaderName = HeaderName::from_static("upgrade-insecure-requests");
const PRIORITY: HeaderName = HeaderName::from_static("priority");

static LANGUAGES: LazyLock<String> = LazyLock::new(|| accept_language(crate::language::region()));

fn accept_language(region: &str) -> String {
  match region.split_once('-') {
    Some((language, _)) => format!("{region},{language};q=0.9"),
    None => region.to_string(),
  }
}

/// The request headers a browser sends: Safari's, or Chromium's (Edge: client hints, `upgrade-insecure-requests`,
/// `sec-fetch-user`, its own `accept` and `priority` values, and its order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
  #[cfg_attr(
    all(target_os = "windows", not(test)),
    expect(
      dead_code,
      reason = "Windows presents Edge; only the tests build Safari's identity there"
    )
  )]
  Safari,
  Chromium,
}

impl Family {
  /// `accept-encoding`. Safari 26.0, the version the agent names, sends no `zstd`: Safari adds it in 26.3, on macOS
  /// 26.3 and later only.
  const fn accept_encoding(self) -> &'static str {
    match self {
      Self::Safari => "gzip, deflate, br",
      Self::Chromium => "gzip, deflate, br, zstd",
    }
  }
}

/// What a request is to the browser, which sets its `sec-fetch-*`, `accept`, and `priority` headers. Each names the
/// origin of the page that makes it, to tell a same-origin request from a same-site or cross-site one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
  /// A `fetch` or `XMLHttpRequest` call of the page at this origin.
  Fetch(&'static str),
  /// The user opens the address in a tab: a top-level page from nowhere.
  Page,
  /// A frame the page at this origin loads.
  Frame(&'static str),
  /// An image the page at this origin shows.
  Image(&'static str),
  /// A file the user downloads with a link on the page at this origin.
  Download(&'static str),
  /// A form the page at this origin submits from its own script, which takes the tab to the answer.
  Form(&'static str),
}

/// `sec-fetch-site`: where a request goes, seen from the page that makes it. Ordered from the narrowest to the
/// widest, so a redirect chain is the widest of its hops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FetchSite {
  SameOrigin,
  SameSite,
  CrossSite,
}

impl FetchSite {
  const fn as_str(self) -> &'static str {
    match self {
      Self::SameOrigin => "same-origin",
      Self::SameSite => "same-site",
      Self::CrossSite => "cross-site",
    }
  }
}

/// A browser's transport, its agent, its client hints, and the family of its request headers.
struct Identity {
  /// TLS and HTTP/2 settings, with no default headers: each request carries its kind's.
  emulation: wreq::Emulation,
  user_agent: HeaderValue,
  /// `sec-ch-ua`, `sec-ch-ua-mobile`, and `sec-ch-ua-platform` (Chromium only).
  hints: Vec<(HeaderName, HeaderValue)>,
  family: Family,
}

impl Identity {
  fn new(profile: Profile, platform: Platform, family: Family) -> Self {
    let mut emulation = wreq_util::Emulation::builder()
      .profile(profile)
      .platform(platform)
      .build()
      .into_emulation();
    let headers = std::mem::take(&mut emulation.headers);
    emulation.orig_headers = OrigHeaderMap::new();
    let hints = [SEC_CH_UA, SEC_CH_UA_MOBILE, SEC_CH_UA_PLATFORM]
      .into_iter()
      .filter_map(|name| headers.get(&name).cloned().map(|value| (name, value)))
      .collect();
    Self {
      emulation,
      // Every browser profile has one.
      user_agent: headers.get(USER_AGENT).cloned().unwrap_or_else(|| HeaderValue::from_static("")),
      hints,
      family,
    }
  }
}

static IDENTITY: LazyLock<Identity> = LazyLock::new(|| {
  let (profile, platform, family) = BROWSER;
  Identity::new(profile, platform, family)
});

/// The user agent of the engine and of the app's `WebKit` webviews.
///
/// Windows' `WebView2` keeps its own: the agent of the installed `WebView2` runtime, an Edge that updates itself, so
/// it is the engine's browser (Edge on Windows) but not always its version (148).
pub fn user_agent() -> &'static str {
  IDENTITY.user_agent.to_str().unwrap_or_default()
}

/// A client with the browser's TLS and HTTP/2 handshakes, following redirects as a browser does.
pub(crate) fn client() -> ClientBuilder {
  builder(IDENTITY.emulation.clone())
}

/// `client`, with HTTP/2 pings every `interval` that fail the connection after `timeout`, while idle too.
pub(crate) fn pinging_client(interval: Duration, timeout: Duration) -> ClientBuilder {
  let mut emulation = IDENTITY.emulation.clone();
  if let Some(http2) = emulation.http2_options.as_mut() {
    http2.keep_alive_interval = Some(interval);
    http2.keep_alive_timeout = timeout;
    http2.keep_alive_while_idle = true;
  }
  builder(emulation)
}

fn builder(emulation: wreq::Emulation) -> ClientBuilder {
  let builder = Client::builder()
    .emulation(emulation)
    .redirect(wreq::redirect::Policy::default());
  match ROOTS.as_ref() {
    Some(roots) => builder.tls_cert_store(roots.clone()),
    None => builder,
  }
}

/// The certificates the operating system trusts, read once: the browser's own trust, and the webviews'. A company
/// root installed in the system (a proxy that inspects TLS) is trusted here as it is there. `None` when the system
/// gave none that could be read: the client is then left with the TLS library's own default paths, which hold
/// nothing on macOS and Windows, so connections fail on the certificate, and the log says why.
static ROOTS: LazyLock<Option<CertStore>> = LazyLock::new(|| {
  let found = rustls_native_certs::load_native_certs();
  for error in &found.errors {
    tracing::warn!("reading the system's trusted certificates: {error}");
  }
  if found.certs.is_empty() {
    tracing::error!("the system gave no trusted certificates: no connection can be verified");
    return None;
  }
  CertStore::from_der_certs(found.certs.iter())
    .inspect_err(|error| tracing::error!("the system's trusted certificates could not be used: {error}"))
    .ok()
});

/// A request of `kind` to `url`, with the headers the browser sends for it, all of them in the browser's order.
///
/// The kind's headers go out once each. A call that changes one of them (`accept`, say) passes it in a map to
/// `RequestBuilder::headers`, which replaces it; `RequestBuilder::header` adds a second value beside the kind's.
/// Headers the kind does not set (`content-type`, `origin`, `referer`, a call's own `x-…` headers) take either.
pub(crate) fn request(client: &Client, method: Method, kind: Kind, url: &str) -> RequestBuilder {
  client
    .request(method, url)
    .headers(headers(&IDENTITY, kind, url))
    .orig_headers(order(IDENTITY.family, kind))
}

/// `request` with `GET`.
pub(crate) fn get(client: &Client, kind: Kind, url: &str) -> RequestBuilder {
  request(client, Method::GET, kind, url)
}

/// `request` with `POST`.
pub(crate) fn post(client: &Client, kind: Kind, url: &str) -> RequestBuilder {
  request(client, Method::POST, kind, url)
}

/// A `GET` to `url` that a navigation of `kind` was redirected to, for a caller that follows the redirects itself:
/// the kind's headers, with `site`, the `sec-fetch-site` of the whole chain so far, as a browser works it out again at
/// each hop.
pub(crate) fn redirected(client: &Client, kind: Kind, site: FetchSite, url: &str) -> RequestBuilder {
  let mut fetch = HeaderMap::with_capacity(1);
  fetch.insert(SEC_FETCH_SITE, HeaderValue::from_static(site.as_str()));
  get(client, kind, url).headers(fetch)
}

const fn navigates(kind: Kind) -> bool {
  matches!(kind, Kind::Page | Kind::Frame(_) | Kind::Download(_) | Kind::Form(_))
}

/// The headers `identity` sends for a request of `kind` to `url`, without the ones a call adds.
fn headers(identity: &Identity, kind: Kind, url: &str) -> HeaderMap {
  let chromium = identity.family == Family::Chromium;
  let (dest, mode) = match kind {
    Kind::Fetch(_) => ("empty", "cors"),
    Kind::Page | Kind::Download(_) | Kind::Form(_) => ("document", "navigate"),
    Kind::Frame(_) => ("iframe", "navigate"),
    Kind::Image(_) => ("image", "no-cors"),
  };
  let site = match kind {
    Kind::Page => "none",
    Kind::Fetch(page) | Kind::Frame(page) | Kind::Image(page) | Kind::Download(page) | Kind::Form(page) => {
      site(page, url).as_str()
    },
  };
  let accept = match kind {
    Kind::Fetch(_) => "*/*",
    Kind::Image(_) if chromium => "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
    Kind::Image(_) => {
      "image/webp,image/avif,image/jxl,image/heic,image/heic-sequence,video/*;q=0.8,image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5"
    },
    _ if chromium => {
      "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7"
    },
    _ => "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
  };
  let priority = match kind {
    Kind::Fetch(_) if chromium => "u=1, i",
    Kind::Fetch(_) => "u=3, i",
    Kind::Image(_) if chromium => "i",
    Kind::Image(_) => "u=5, i",
    _ => "u=0, i",
  };
  let mut headers = HeaderMap::with_capacity(16);
  if chromium {
    for (name, value) in &identity.hints {
      headers.insert(name.clone(), value.clone());
    }
    if navigates(kind) {
      headers.insert(UPGRADE_INSECURE_REQUESTS, HeaderValue::from_static("1"));
      if matches!(kind, Kind::Page | Kind::Download(_)) {
        headers.insert(SEC_FETCH_USER, HeaderValue::from_static("?1"));
      }
    }
  }
  headers.insert(USER_AGENT, identity.user_agent.clone());
  headers.insert(ACCEPT, HeaderValue::from_static(accept));
  headers.insert(SEC_FETCH_SITE, HeaderValue::from_static(site));
  headers.insert(SEC_FETCH_MODE, HeaderValue::from_static(mode));
  headers.insert(SEC_FETCH_DEST, HeaderValue::from_static(dest));
  headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static(&LANGUAGES));
  headers.insert(PRIORITY, HeaderValue::from_static(priority));
  headers.insert(ACCEPT_ENCODING, HeaderValue::from_static(identity.family.accept_encoding()));
  headers
}

/// The order `family` writes a request's headers in. Headers it does not name (a call's own `x-…` headers) follow
/// these.
fn order(family: Family, kind: Kind) -> OrigHeaderMap {
  let names: &[HeaderName] = match family {
    Family::Safari => &[
      SEC_FETCH_DEST,
      USER_AGENT,
      ACCEPT,
      CONTENT_TYPE,
      ORIGIN,
      REFERER,
      SEC_FETCH_SITE,
      SEC_FETCH_MODE,
      ACCEPT_LANGUAGE,
      PRIORITY,
      ACCEPT_ENCODING,
      COOKIE,
    ],
    Family::Chromium if navigates(kind) => &[
      SEC_CH_UA,
      SEC_CH_UA_MOBILE,
      SEC_CH_UA_PLATFORM,
      UPGRADE_INSECURE_REQUESTS,
      USER_AGENT,
      ACCEPT,
      SEC_FETCH_SITE,
      SEC_FETCH_MODE,
      SEC_FETCH_USER,
      SEC_FETCH_DEST,
      REFERER,
      ACCEPT_ENCODING,
      ACCEPT_LANGUAGE,
      COOKIE,
      PRIORITY,
    ],
    Family::Chromium => &[
      SEC_CH_UA_PLATFORM,
      USER_AGENT,
      SEC_CH_UA,
      CONTENT_TYPE,
      SEC_CH_UA_MOBILE,
      ACCEPT,
      ORIGIN,
      SEC_FETCH_SITE,
      SEC_FETCH_MODE,
      SEC_FETCH_DEST,
      REFERER,
      ACCEPT_ENCODING,
      ACCEPT_LANGUAGE,
      COOKIE,
      PRIORITY,
    ],
  };
  let mut order = OrigHeaderMap::with_capacity(names.len());
  for name in names {
    order.insert(name.clone());
  }
  order
}

/// `sec-fetch-site` of a request to `url` from the page at the origin `page`. The site is the host's last two
/// labels, which holds for the Google hosts the engine calls (`google.com`, `googleusercontent.com`, `gstatic.com`).
pub(crate) fn site(page: &str, url: &str) -> FetchSite {
  let (Ok(page), Ok(url)) = (page.parse::<wreq::Uri>(), url.parse::<wreq::Uri>()) else {
    return FetchSite::CrossSite;
  };
  if page.scheme() == url.scheme() && page.authority() == url.authority() {
    return FetchSite::SameOrigin;
  }
  let registrable = |uri: &wreq::Uri| {
    let host = uri.host().unwrap_or_default();
    let mut labels = host.rsplitn(3, '.');
    let top = labels.next().unwrap_or_default();
    let second = labels.next().unwrap_or_default();
    (second.to_ascii_lowercase(), top.to_ascii_lowercase())
  };
  if page.scheme() == url.scheme() && registrable(&page) == registrable(&url) {
    FetchSite::SameSite
  } else {
    FetchSite::CrossSite
  }
}

#[cfg(test)]
mod tests {
  use wreq::header::HeaderMap;
  use wreq_util::{Platform, Profile};

  use super::{Family, FetchSite, Identity, Kind, headers, order, site, user_agent};

  fn safari() -> Identity {
    Identity::new(Profile::Safari26, Platform::MacOS, Family::Safari)
  }

  fn edge() -> Identity {
    Identity::new(Profile::Edge148, Platform::Windows, Family::Chromium)
  }

  /// The header names of `kind`'s order for `family`.
  fn names(family: Family, kind: Kind) -> Vec<String> {
    order(family, kind).iter().map(|(name, _)| name.as_str().to_string()).collect()
  }

  #[test]
  fn site_tells_origin_site_and_cross_site() {
    let chat = "https://chat.google.com";
    assert_eq!(
      site(chat, "https://chat.google.com/u/0/api/list_topics?c=1"),
      FetchSite::SameOrigin
    );
    assert_eq!(
      site(chat, "https://drive.usercontent.google.com/download?id=x"),
      FetchSite::SameSite
    );
    assert_eq!(site(chat, "https://lh3.googleusercontent.com/a/x=s64"), FetchSite::CrossSite);
    assert_eq!(
      site("https://calendar.google.com", "https://clients6.google.com/calendar/v3/x"),
      FetchSite::SameSite
    );
    // A redirect chain is as wide as its widest hop.
    assert_eq!(
      FetchSite::SameOrigin.max(FetchSite::SameSite).max(FetchSite::SameOrigin),
      FetchSite::SameSite
    );
    assert_eq!(FetchSite::CrossSite.max(FetchSite::SameSite), FetchSite::CrossSite);
  }

  #[test]
  fn requests_are_a_pages_not_a_navigations() {
    let fetch = headers(
      &safari(),
      Kind::Fetch("https://chat.google.com"),
      "https://chat.google.com/u/0/api/x",
    );
    assert_eq!(fetch["sec-fetch-dest"], "empty");
    assert_eq!(fetch["sec-fetch-mode"], "cors");
    assert_eq!(fetch["sec-fetch-site"], "same-origin");
    assert_eq!(fetch["accept"], "*/*");
    assert!(!fetch.contains_key("upgrade-insecure-requests"));
    assert!(!fetch.contains_key("sec-fetch-user"));
    let page = headers(&safari(), Kind::Page, "https://mail.google.com/mail/u/0/");
    assert_eq!(page["sec-fetch-site"], "none");
    assert_eq!(page["sec-fetch-mode"], "navigate");
    assert_eq!(page["sec-fetch-dest"], "document");
  }

  #[test]
  fn the_engine_sends_the_agent_the_webviews_take() {
    let fetch = super::headers(
      &super::IDENTITY,
      Kind::Fetch("https://chat.google.com"),
      "https://chat.google.com/",
    );
    assert_ne!(user_agent(), "");
    assert_eq!(fetch["user-agent"], user_agent());
    // Edge sends its client hints with every request; Safari sends none.
    assert_eq!(fetch.contains_key("sec-ch-ua"), cfg!(target_os = "windows"));
  }

  #[test]
  fn safari_sends_no_client_hints_and_safari_26_encodings() {
    for kind in [
      Kind::Page,
      Kind::Fetch("https://mail.google.com"),
      Kind::Form("https://accounts.google.com"),
    ] {
      let sent = headers(&safari(), kind, "https://mail.google.com/mail/u/0/");
      for chromium_only in [
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "sec-ch-ua-platform",
        "upgrade-insecure-requests",
      ] {
        assert!(!sent.contains_key(chromium_only), "{chromium_only} on {kind:?}");
      }
      assert_eq!(sent["accept-encoding"], "gzip, deflate, br");
      assert!(sent["user-agent"].to_str().expect("text").contains("Version/26.0 Safari/"));
    }
  }

  #[test]
  fn edge_sends_its_client_hints_with_every_request() {
    let edge = edge();
    for kind in [
      Kind::Page,
      Kind::Fetch("https://chat.google.com"),
      Kind::Image("https://chat.google.com"),
    ] {
      let sent = headers(&edge, kind, "https://chat.google.com/u/0/");
      assert!(sent["sec-ch-ua"].to_str().expect("text").contains("Microsoft Edge"));
      assert_eq!(sent["sec-ch-ua-mobile"], "?0");
      assert_eq!(sent["sec-ch-ua-platform"], "\"Windows\"");
      assert_eq!(sent["accept-encoding"], "gzip, deflate, br, zstd");
      assert!(sent["user-agent"].to_str().expect("text").contains("Edg/148"));
    }
  }

  #[test]
  fn edge_marks_navigations_and_only_the_users_own() {
    let edge = edge();
    let url = "https://mail.google.com/mail/u/0/";
    let sent = |kind| headers(&edge, kind, url);
    // The user opens a page, or downloads a file with a click: a navigation the user made.
    for kind in [Kind::Page, Kind::Download("https://chat.google.com")] {
      let sent = sent(kind);
      assert_eq!(sent["upgrade-insecure-requests"], "1");
      assert_eq!(sent["sec-fetch-user"], "?1");
      assert!(sent["accept"].to_str().expect("text").contains("signed-exchange"));
      assert_eq!(sent["priority"], "u=0, i");
    }
    // A frame, or a form a script submits: a navigation the user did not make.
    for kind in [
      Kind::Frame("https://mail.google.com"),
      Kind::Form("https://accounts.google.com"),
    ] {
      let sent = sent(kind);
      assert_eq!(sent["upgrade-insecure-requests"], "1");
      assert!(!sent.contains_key("sec-fetch-user"));
    }
    // Not a navigation.
    let fetch = sent(Kind::Fetch("https://mail.google.com"));
    assert!(!fetch.contains_key("upgrade-insecure-requests"));
    assert!(!fetch.contains_key("sec-fetch-user"));
    assert_eq!(fetch["priority"], "u=1, i");
    assert_eq!(sent(Kind::Image("https://mail.google.com"))["priority"], "i");
  }

  #[test]
  fn each_browser_writes_its_own_order() {
    assert_eq!(
      names(Family::Chromium, Kind::Page),
      [
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "sec-ch-ua-platform",
        "upgrade-insecure-requests",
        "user-agent",
        "accept",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-user",
        "sec-fetch-dest",
        "referer",
        "accept-encoding",
        "accept-language",
        "cookie",
        "priority",
      ]
    );
    assert_eq!(
      names(Family::Chromium, Kind::Form("https://accounts.google.com")),
      names(Family::Chromium, Kind::Page)
    );
    assert_eq!(
      names(Family::Chromium, Kind::Fetch("https://chat.google.com")),
      [
        "sec-ch-ua-platform",
        "user-agent",
        "sec-ch-ua",
        "content-type",
        "sec-ch-ua-mobile",
        "accept",
        "origin",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-dest",
        "referer",
        "accept-encoding",
        "accept-language",
        "cookie",
        "priority",
      ]
    );
    // Safari writes every kind in one order.
    let safari_order = names(Family::Safari, Kind::Page);
    assert_eq!(safari_order.first().map(String::as_str), Some("sec-fetch-dest"));
    assert_eq!(safari_order, names(Family::Safari, Kind::Fetch("https://chat.google.com")));
    // Every header a kind sends has its place in the order.
    for (identity, family) in [(safari(), Family::Safari), (edge(), Family::Chromium)] {
      for kind in [
        Kind::Page,
        Kind::Fetch("https://chat.google.com"),
        Kind::Image("https://chat.google.com"),
      ] {
        let order = names(family, kind);
        for name in headers(&identity, kind, "https://chat.google.com/").keys() {
          assert!(
            order.iter().any(|placed| placed == name.as_str()),
            "{name} has no place for {kind:?}"
          );
        }
      }
    }
  }

  #[test]
  fn the_regional_language_precedes_its_base_and_is_sent_once() {
    assert_eq!(super::accept_language("pt-BR"), "pt-BR,pt;q=0.9");
    assert_eq!(super::accept_language("en-GB"), "en-GB,en;q=0.9");
    assert_eq!(super::accept_language("en"), "en");
    for browser in [safari(), edge()] {
      let sent = headers(&browser, Kind::Page, "https://mail.google.com/mail/u/0/");
      let languages: Vec<_> = sent.get_all("accept-language").iter().collect();
      assert_eq!(languages, ["en-US,en;q=0.9"]);
    }
  }

  #[test]
  fn a_call_replaces_a_kinds_header_through_a_map() {
    let client = wreq::Client::builder().build().expect("client");
    let url = "https://chat.google.com/u/0/api/x";
    let kind = Kind::Fetch("https://chat.google.com");
    let mut json = HeaderMap::new();
    json.insert("accept", "application/json".parse().expect("value"));
    let replaced = super::get(&client, kind, url).headers(json).build().expect("request");
    let accepted: Vec<_> = replaced.headers().get_all("accept").iter().collect();
    assert_eq!(accepted, ["application/json"]);
    // `header` adds a second value beside the kind's, as `request`'s documentation warns.
    let added = super::get(&client, kind, url)
      .header("accept", "application/json")
      .build()
      .expect("request");
    assert_eq!(added.headers().get_all("accept").iter().count(), 2);
  }

  #[test]
  fn a_redirect_hop_is_a_plain_navigation_with_the_chains_site() {
    let client = wreq::Client::builder().build().expect("client");
    let hop = super::redirected(
      &client,
      Kind::Form("https://accounts.google.com"),
      FetchSite::CrossSite,
      "https://mail.google.com/mail/u/0/",
    )
    .build()
    .expect("request");
    let sent = hop.headers();
    assert_eq!(hop.method(), wreq::Method::GET);
    assert_eq!(sent.get_all("sec-fetch-site").iter().collect::<Vec<_>>(), ["cross-site"]);
    assert_eq!(sent["sec-fetch-mode"], "navigate");
    assert_eq!(sent["sec-fetch-dest"], "document");
    for posted in ["origin", "content-type", "content-length"] {
      assert!(!sent.contains_key(posted), "{posted}");
    }
  }
}
