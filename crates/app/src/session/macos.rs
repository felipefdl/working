//! macOS: the `WKWebView` cookie store, reached directly through `WebKit`.
#![allow(unsafe_code, reason = "WKWebView cookie FFI")]

use std::ptr::NonNull;

use gchat_core::SessionCookie;
use objc2_foundation::{NSArray, NSHTTPCookie};
use wry::WebViewExtMacOS;

/// Reads the session's cookies as the webview holds them now.
pub(crate) fn read(web: &wry::WebView) -> flume::Receiver<Vec<SessionCookie>> {
  let (read_tx, read_rx) = flume::bounded(1);
  let read = block2::RcBlock::new(move |cookies: NonNull<NSArray<NSHTTPCookie>>| {
    // SAFETY: WebKit hands over a valid array for the duration of the call.
    let cookies = unsafe { cookies.as_ref() };
    let session = cookies
      .iter()
      .filter_map(|cookie| {
        let domain = cookie.domain().to_string();
        matches!(domain.as_str(), ".google.com" | "chat.google.com" | "accounts.google.com").then(|| SessionCookie {
          name: cookie.name().to_string(),
          value: cookie.value().to_string(),
          domain,
          path: cookie.path().to_string(),
        })
      })
      .collect();
    let _ = read_tx.send(session);
  });
  // SAFETY: called on the main thread, on a live WKWebView.
  unsafe {
    web
      .webview()
      .configuration()
      .websiteDataStore()
      .httpCookieStore()
      .getAllCookies(&read);
  };
  read_rx
}
