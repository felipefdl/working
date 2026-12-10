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
const BROWSER: (Profile, Platform) = (Profile::Safari26, Platform::MacOS);
#[cfg(target_os = "windows")]
const BROWSER: (Profile, Platform) = (Profile::Edge148, Platform::Windows);

/// Chromium's request headers (Edge: client hints, `upgrade-insecure-requests`, `sec-fetch-user`) rather than
/// Safari's.
const CHROMIUM: bool = cfg!(target_os = "windows");

const SEC_CH_UA: HeaderName = HeaderName::from_static("sec-ch-ua");
const SEC_CH_UA_MOBILE: HeaderName = HeaderName::from_static("sec-ch-ua-mobile");
const SEC_CH_UA_PLATFORM: HeaderName = HeaderName::from_static("sec-ch-ua-platform");
const SEC_FETCH_DEST: HeaderName = HeaderName::from_static("sec-fetch-dest");
const SEC_FETCH_MODE: HeaderName = HeaderName::from_static("sec-fetch-mode");
const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const SEC_FETCH_USER: HeaderName = HeaderName::from_static("sec-fetch-user");
const UPGRADE_INSECURE_REQUESTS: HeaderName = HeaderName::from_static("upgrade-insecure-requests");
const PRIORITY: HeaderName = HeaderName::from_static("priority");

const ACCEPT_ENCODINGS: &str = "gzip, deflate, br, zstd";
const LANGUAGES: &str = "en-US,en;q=0.9";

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

/// The profile's transport, its agent, and its client hints.
struct Identity {
  /// TLS and HTTP/2 settings, with no default headers: each request carries its kind's.
  emulation: wreq::Emulation,
  user_agent: HeaderValue,
  /// `sec-ch-ua`, `sec-ch-ua-mobile`, and `sec-ch-ua-platform` (Chromium only).
  hints: Vec<(HeaderName, HeaderValue)>,
}

static IDENTITY: LazyLock<Identity> = LazyLock::new(|| {
  let (profile, platform) = BROWSER;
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
  Identity {
    emulation,
    // Every browser profile has one.
    user_agent: headers.get(USER_AGENT).cloned().unwrap_or_else(|| HeaderValue::from_static("")),
    hints,
  }
});

/// The user agent of the engine and of the app's `WebKit` webviews. Windows' `WebView2` keeps its own (Edge's), which
/// the engine's matches.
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

/// A request of `kind` to `url`, with the headers the browser sends for it. Headers the caller adds after replace
/// the kind's (`accept`, say) or join them; all of them go out in the browser's order.
pub(crate) fn request(client: &Client, method: Method, kind: Kind, url: &str) -> RequestBuilder {
  client
    .request(method, url)
    .headers(headers(kind, url))
    .orig_headers(order(kind))
}

/// `request` with `GET`.
pub(crate) fn get(client: &Client, kind: Kind, url: &str) -> RequestBuilder {
  request(client, Method::GET, kind, url)
}

/// `request` with `POST`.
pub(crate) fn post(client: &Client, kind: Kind, url: &str) -> RequestBuilder {
  request(client, Method::POST, kind, url)
}

const fn navigates(kind: Kind) -> bool {
  matches!(kind, Kind::Page | Kind::Frame(_) | Kind::Download(_) | Kind::Form(_))
}

fn headers(kind: Kind, url: &str) -> HeaderMap {
  let (dest, mode) = match kind {
    Kind::Fetch(_) => ("empty", "cors"),
    Kind::Page | Kind::Download(_) | Kind::Form(_) => ("document", "navigate"),
    Kind::Frame(_) => ("iframe", "navigate"),
    Kind::Image(_) => ("image", "no-cors"),
  };
  let site = match kind {
    Kind::Page => "none",
    Kind::Fetch(page) | Kind::Frame(page) | Kind::Image(page) | Kind::Download(page) | Kind::Form(page) => {
      site(page, url)
    },
  };
  let accept = match kind {
    Kind::Fetch(_) => "*/*",
    Kind::Image(_) if CHROMIUM => "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
    Kind::Image(_) => {
      "image/webp,image/avif,image/jxl,image/heic,image/heic-sequence,video/*;q=0.8,image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5"
    },
    _ if CHROMIUM => {
      "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7"
    },
    _ => "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
  };
  let priority = match kind {
    Kind::Fetch(_) if CHROMIUM => "u=1, i",
    Kind::Fetch(_) => "u=3, i",
    Kind::Image(_) if CHROMIUM => "i",
    Kind::Image(_) => "u=5, i",
    _ => "u=0, i",
  };
  let mut headers = HeaderMap::with_capacity(16);
  if CHROMIUM {
    for (name, value) in &IDENTITY.hints {
      headers.insert(name.clone(), value.clone());
    }
    if navigates(kind) {
      headers.insert(UPGRADE_INSECURE_REQUESTS, HeaderValue::from_static("1"));
      if matches!(kind, Kind::Page | Kind::Download(_)) {
        headers.insert(SEC_FETCH_USER, HeaderValue::from_static("?1"));
      }
    }
  }
  headers.insert(USER_AGENT, IDENTITY.user_agent.clone());
  headers.insert(ACCEPT, HeaderValue::from_static(accept));
  headers.insert(SEC_FETCH_SITE, HeaderValue::from_static(site));
  headers.insert(SEC_FETCH_MODE, HeaderValue::from_static(mode));
  headers.insert(SEC_FETCH_DEST, HeaderValue::from_static(dest));
  headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static(LANGUAGES));
  headers.insert(PRIORITY, HeaderValue::from_static(priority));
  headers.insert(ACCEPT_ENCODING, HeaderValue::from_static(ACCEPT_ENCODINGS));
  headers
}

/// The order the browser writes a request's headers in. Headers it does not name (a call's own `x-…` headers)
/// follow these.
fn order(kind: Kind) -> OrigHeaderMap {
  let names: &[HeaderName] = if !CHROMIUM {
    &[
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
    ]
  } else if navigates(kind) {
    &[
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
    ]
  } else {
    &[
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
    ]
  };
  let mut order = OrigHeaderMap::with_capacity(names.len());
  for name in names {
    order.insert(name.clone());
  }
  order
}

/// `sec-fetch-site` of a request to `url` from the page at the origin `page`. The site is the host's last two
/// labels, which holds for the Google hosts the engine calls (`google.com`, `googleusercontent.com`, `gstatic.com`).
fn site(page: &str, url: &str) -> &'static str {
  let (Ok(page), Ok(url)) = (page.parse::<wreq::Uri>(), url.parse::<wreq::Uri>()) else {
    return "cross-site";
  };
  if page.scheme() == url.scheme() && page.authority() == url.authority() {
    return "same-origin";
  }
  let registrable = |uri: &wreq::Uri| {
    let host = uri.host().unwrap_or_default();
    let mut labels = host.rsplitn(3, '.');
    let top = labels.next().unwrap_or_default();
    let second = labels.next().unwrap_or_default();
    (second.to_ascii_lowercase(), top.to_ascii_lowercase())
  };
  if page.scheme() == url.scheme() && registrable(&page) == registrable(&url) {
    "same-site"
  } else {
    "cross-site"
  }
}

#[cfg(test)]
mod tests {
  use super::{Kind, headers, site, user_agent};

  #[test]
  fn site_tells_origin_site_and_cross_site() {
    let chat = "https://chat.google.com";
    assert_eq!(site(chat, "https://chat.google.com/u/0/api/list_topics?c=1"), "same-origin");
    assert_eq!(site(chat, "https://drive.usercontent.google.com/download?id=x"), "same-site");
    assert_eq!(site(chat, "https://lh3.googleusercontent.com/a/x=s64"), "cross-site");
    assert_eq!(
      site("https://calendar.google.com", "https://clients6.google.com/calendar/v3/x"),
      "same-site"
    );
  }

  #[test]
  fn requests_are_a_pages_not_a_navigations() {
    let fetch = headers(Kind::Fetch("https://chat.google.com"), "https://chat.google.com/u/0/api/x");
    assert_eq!(fetch["sec-fetch-dest"], "empty");
    assert_eq!(fetch["sec-fetch-mode"], "cors");
    assert_eq!(fetch["sec-fetch-site"], "same-origin");
    assert_eq!(fetch["accept"], "*/*");
    assert!(!fetch.contains_key("upgrade-insecure-requests"));
    assert!(!fetch.contains_key("sec-fetch-user"));
    assert_eq!(fetch["user-agent"], user_agent());
    assert_ne!(user_agent(), "");
    // Edge sends its client hints with every request; Safari sends none.
    assert_eq!(fetch.contains_key("sec-ch-ua"), cfg!(target_os = "windows"));
    let page = headers(Kind::Page, "https://mail.google.com/mail/u/0/");
    assert_eq!(page["sec-fetch-site"], "none");
    assert_eq!(page["sec-fetch-mode"], "navigate");
    assert_eq!(page["sec-fetch-dest"], "document");
  }
}
