//! Welcome and Google sign-in: shown while the core has no session.
#![allow(
  clippy::too_many_lines,
  reason = "sign-in webview setup and the two phases share one view"
)]

use std::sync::Arc;

use gchat_core::{SessionCookie, SignOutReason};
use gpui_kit::component::input::Escape;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, PageLoadEvent};

use crate::chrome;
use crate::root::TOP_BAR_HEIGHT;
use crate::session;
use crate::store::Store;
use crate::theme::{
  ACCENT, ACCENT_BG, BG, FIELD, FONT_DISPLAY, FONT_LG, FONT_MD, FONT_SM, MUTED, RADIUS_MD, TEXT, is_light, rgb,
};
use crate::ui::{Icon, icon};
use crate::webview;

const SECURITY_CODE_URL: &str = "https://g.co/sc";
const SECURITY_CODE_PAGE: &str = "https://myaccount.google.com/signinoptions/two-step-verification/security-code";

fn login_url(language: &str) -> String {
  format!("https://accounts.google.com/ServiceLogin?continue=https://chat.google.com/&hl={language}")
}

enum Nav {
  Loaded(String),
  Open(String),
  SecurityCode,
}

/// Keep Google's challenge in place while the browser opens the code generator. Never forward
/// query parameters from the sign-in page to the browser.
fn allow_navigation(url: String, new_window: bool, nav: &flume::Sender<Nav>) -> bool {
  if !url.starts_with("https://") && !url.starts_with("about:") {
    return false;
  }
  let page = url.split_once(['?', '#']).map_or(url.as_str(), |(page, _)| page);
  let request = match page.trim_end_matches('/') {
    SECURITY_CODE_URL | SECURITY_CODE_PAGE => Nav::SecurityCode,
    _ if new_window => Nav::Open(url),
    _ => return true,
  };
  let _ = nav.send(request);
  false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
  Welcome,
  SignIn,
}

pub(crate) struct WelcomeView {
  store: Entity<Store>,
  logo: [Arc<Image>; 2],
  phase: Phase,
  web: Option<Entity<WebView>>,
  error: Option<SharedString>,
  saving: bool,
  connecting: bool,
  _nav: Option<Task<()>>,
  _store: Subscription,
}

impl WelcomeView {
  pub(crate) fn new(store: Entity<Store>, logo: [Arc<Image>; 2], cx: &mut Context<Self>) -> Self {
    let _store = cx.observe(&store, |this, store, cx| {
      if !this.connecting {
        return;
      }
      if store.read(cx).signed_out.is_some() {
        this.connecting = false;
        this.saving = false;
        this.error = Some(tr!("auth.session_refused").into());
        cx.notify();
      }
    });
    Self {
      store,
      logo,
      phase: Phase::Welcome,
      web: None,
      error: None,
      saving: false,
      connecting: false,
      _nav: None,
      _store,
    }
  }

  fn start(&mut self, window: &Window, cx: &mut Context<Self>) {
    if self.saving || self.phase == Phase::SignIn {
      return;
    }
    self.error = None;
    self.phase = Phase::SignIn;
    Self::open_login(window, cx);
    cx.notify();
  }

  fn cancel(&mut self, cx: &mut Context<Self>) {
    if self.saving {
      return;
    }
    self.web = None;
    self._nav = None;
    self.phase = Phase::Welcome;
    cx.notify();
  }

  fn open_login(window: &Window, cx: &mut Context<Self>) {
    let (nav_tx, nav_rx) = flume::unbounded::<Nav>();
    let (r, g, b) = if is_light() {
      (0xf0, 0xf4, 0xf9)
    } else {
      (0x13, 0x13, 0x14)
    };
    webview::build(
      move |builder| {
        // Meet and Google account pages accept Safari; a Chrome agent in a `WebKit` view (macOS `WKWebView`, Linux
        // `WebKitGTK`) is often refused, so sign-in presents `gchat_core::user_agent`, the engine's Safari agent.
        // Windows' `WebView2` is Chromium and keeps its own agent.
        #[cfg(not(target_os = "windows"))]
        let builder = builder.with_user_agent(gchat_core::user_agent());
        builder
          .with_background_color((r, g, b, 255))
          .with_navigation_handler({
            let nav_tx = nav_tx.clone();
            move |url| allow_navigation(url, false, &nav_tx)
          })
          .with_on_page_load_handler({
            let nav_tx = nav_tx.clone();
            move |event, url| {
              if matches!(event, PageLoadEvent::Finished) {
                let _ = nav_tx.send(Nav::Loaded(url));
              }
            }
          })
          .with_new_window_req_handler(move |url, _| {
            allow_navigation(url, true, &nav_tx);
            NewWindowResponse::Deny
          })
          .with_url(login_url(gchat_core::language::tag()))
      },
      window,
      cx,
      move |this, web, window, cx| this.login_ready(web, nav_rx, window, cx),
    );
  }

  fn login_ready(
    &mut self,
    web: wry::Result<WebView>,
    nav_rx: flume::Receiver<Nav>,
    window: &Window,
    cx: &mut Context<Self>,
  ) {
    // Cancelled meanwhile, or a page from an earlier start is already there.
    if self.phase != Phase::SignIn || self.web.is_some() {
      return;
    }
    let web = match web {
      Ok(web) => web,
      Err(error) => {
        tracing::error!("failed to open the sign-in page: {error}");
        self.phase = Phase::Welcome;
        self.error = Some(tr!("auth.open_failed").into());
        cx.notify();
        return;
      },
    };
    self.web = Some(cx.new(|_| web));
    self._nav = Some(cx.spawn_in(window, async move |this, cx| {
      while let Ok(nav) = nav_rx.recv_async().await {
        let result = this.update(cx, |this, cx| match nav {
          Nav::SecurityCode => cx.open_url(SECURITY_CODE_URL),
          Nav::Loaded(url) => {
            if chat_signed_in(&url) {
              this.capture(cx);
            }
          },
          Nav::Open(url) => {
            if let Some(web) = &this.web {
              web.read(cx).raw().load_url(&url).ok();
            }
          },
        });
        if result.is_err() {
          break;
        }
      }
    }));
    cx.notify();
  }

  fn capture(&mut self, cx: &mut Context<Self>) {
    if self.saving {
      return;
    }
    let Some(web) = &self.web else {
      return;
    };
    let read = session::read(web.read(cx).raw());
    self.saving = true;
    cx.notify();
    self._nav = Some(cx.spawn(async move |this, cx| {
      let Ok(cookies) = read.recv_async().await else {
        this
          .update(cx, |this, cx| {
            this.saving = false;
            this.error = Some(tr!("auth.read_failed").into());
            cx.notify();
          })
          .ok();
        return;
      };
      let result = cx.background_executor().spawn(async move { persist_session(cookies) }).await;
      this
        .update(cx, |this, cx| match result {
          Ok(()) => {
            this.web = None;
            this.phase = Phase::Welcome;
            this.connecting = true;
            this.store.update(cx, Store::connect);
            cx.notify();
          },
          Err(message) => {
            this.saving = false;
            this.error = Some(message);
            cx.notify();
          },
        })
        .ok();
    }));
  }

  fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
    let signing = self.phase == Phase::SignIn;
    let row = h_flex()
      .id("welcome-bar")
      .w_full()
      .flex_shrink_0()
      .pl(px(chrome::inset(92.)))
      .pr_4()
      .items_center()
      .child(
        div()
          .text_size(FONT_LG)
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(rgb(TEXT))
          .child(if signing {
            tr!("auth.sign_in")
          } else {
            "Working"
          }),
      )
      .child(div().flex_1())
      .when(signing, |bar| {
        let action = |id: &'static str| {
          h_flex()
            .id(id)
            .occlude()
            .flex_shrink_0()
            .px_3()
            .h(px(28.))
            .items_center()
            .rounded(RADIUS_MD)
            .text_size(FONT_MD)
            .cursor_pointer()
            .hover(|style| style.bg(rgb(FIELD)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        bar
          .child(
            div()
              .mx_3()
              .text_right()
              .text_size(FONT_SM)
              .text_color(rgb(MUTED))
              .child(tr!("auth.passkey_help")),
          )
          .child(
            action("security-code")
              .gap_1()
              .text_color(rgb(ACCENT))
              .on_click(|_, _, cx| cx.open_url(SECURITY_CODE_URL))
              .child(tr!("auth.passkey_code"))
              .child(icon(Icon::ExternalLink, 14., ACCENT)),
          )
          .child(
            action("welcome-cancel")
              .text_color(rgb(MUTED))
              .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
              .child(tr!("common.cancel")),
          )
      });
    chrome::top_bar(row, TOP_BAR_HEIGHT)
  }

  fn welcome_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let [dark, light] = &self.logo;
    let logo = if is_light() { light } else { dark };
    let busy = self.saving;
    let status = self.status_line(cx);
    v_flex()
      .flex_1()
      .w_full()
      .items_center()
      .justify_center()
      .gap_4()
      .child(img(logo.clone()).size(px(64.)).flex_shrink_0())
      .child(
        div()
          .text_size(FONT_DISPLAY)
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(rgb(TEXT))
          .child("Working"),
      )
      .child(div().text_size(FONT_LG).text_color(rgb(MUTED)).child(tr!("auth.subtitle")))
      .child(
        div()
          .id("sign-in")
          .mt_2()
          .h(px(32.))
          .px_4()
          .min_w(px(168.))
          .flex()
          .items_center()
          .justify_center()
          .rounded(RADIUS_MD)
          .bg(rgb(ACCENT_BG))
          .text_size(FONT_MD)
          .text_color(rgb(ACCENT))
          .when(!busy, |button| {
            button
              .cursor_pointer()
              .hover(|style| style.opacity(0.85))
              .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
          })
          .child(if busy {
            tr!("auth.signing_in")
          } else {
            tr!("auth.with_google")
          }),
      )
      .child(
        div()
          .h(px(36.))
          .w(px(320.))
          .flex()
          .items_center()
          .justify_center()
          .text_center()
          .text_size(FONT_SM)
          .text_color(rgb(MUTED))
          .children(status),
      )
  }

  fn status_line(&self, cx: &App) -> Option<SharedString> {
    if let Some(error) = &self.error {
      return Some(error.clone());
    }
    self.store.read(cx).signed_out.as_ref().and_then(sign_out_status)
  }
}

fn sign_out_status(reason: &SignOutReason) -> Option<SharedString> {
  match reason {
    SignOutReason::FirstSignIn | SignOutReason::Unavailable(_) => None,
    SignOutReason::Expired | SignOutReason::Service(_) => Some(reason.to_string().into()),
  }
}

fn persist_session(cookies: Vec<SessionCookie>) -> Result<(), SharedString> {
  if !session_looks_complete(&cookies) {
    return Err(tr!("auth.incomplete").into());
  }
  gchat_core::write_session_cookies(&cookies).map_err(|_| SharedString::from(tr!("auth.save_failed")))
}

fn chat_signed_in(url: &str) -> bool {
  let Some(rest) = url.strip_prefix("https://chat.google.com") else {
    return false;
  };
  rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

/// Whether the cookies are a whole Google session: the account's own (`SID` and its kin), and the ones
/// `accounts.google.com` keeps (`LSID` and its kin), which Gmail and Google Calendar are let in by. Chat alone
/// opens without the second kind, and the rest of the app would then ask to sign in again.
fn session_looks_complete(cookies: &[SessionCookie]) -> bool {
  let account = cookies
    .iter()
    .any(|cookie| cookie.name == "SID" || cookie.name == "SAPISID" || cookie.name.ends_with("PSID"));
  let sign_in = cookies
    .iter()
    .any(|cookie| cookie.domain == "accounts.google.com" && cookie.name.ends_with("LSID"));
  account && sign_in
}

impl Render for WelcomeView {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let signing = self.phase == Phase::SignIn;
    v_flex()
      .size_full()
      .bg(rgb(BG))
      .text_color(rgb(TEXT))
      .key_context("Welcome")
      .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel(cx)))
      .child(self.bar(cx))
      .when(signing, |root| {
        root.child(div().flex_1().w_full().min_h_0().children(self.web.clone()))
      })
      .when(!signing, |root| root.child(self.welcome_body(cx)))
  }
}

#[cfg(test)]
mod tests {
  use super::{Nav, allow_navigation, chat_signed_in, login_url, session_looks_complete, sign_out_status};
  use gchat_core::{SessionCookie, SignOutReason};

  #[test]
  fn only_google_refusals_show_a_sign_in_prompt() {
    assert!(sign_out_status(&SignOutReason::FirstSignIn).is_none());
    assert!(sign_out_status(&SignOutReason::Unavailable("expired".into())).is_none());
    assert!(sign_out_status(&SignOutReason::Expired).is_some());
    for service in ["Gmail", "Google Calendar"] {
      let status = sign_out_status(&SignOutReason::Service(service)).expect("service prompt");
      assert!(status.contains(service));
    }
  }

  #[test]
  fn login_language_keeps_chat_as_the_destination() {
    for language in ["en", "pt-BR"] {
      let url = login_url(language);
      let uri = url.parse::<wry::http::Uri>().expect("sign-in URL");
      assert_eq!(uri.scheme_str(), Some("https"));
      assert_eq!(uri.host(), Some("accounts.google.com"));
      assert_eq!(uri.path(), "/ServiceLogin");
      assert_eq!(uri.query().unwrap(), format!("continue=https://chat.google.com/&hl={language}"));
      assert!(!chat_signed_in(&url));
      let (tx, rx) = flume::unbounded();
      assert!(allow_navigation(url, false, &tx));
      assert!(rx.is_empty());
    }
  }

  fn cookie(name: &str, domain: &str) -> SessionCookie {
    SessionCookie {
      name: name.into(),
      value: "x".into(),
      domain: domain.into(),
      path: "/".into(),
    }
  }

  #[test]
  fn code_links_leave_the_sign_in_page_in_place() {
    let (tx, rx) = flume::unbounded();
    for link in [
      "https://g.co/sc",
      "https://g.co/sc/?hl=en",
      "https://myaccount.google.com/signinoptions/two-step-verification/security-code#top",
    ] {
      for new_window in [false, true] {
        assert!(!allow_navigation(link.into(), new_window, &tx));
        assert!(matches!(rx.try_recv(), Ok(Nav::SecurityCode)));
      }
    }
  }

  #[test]
  fn other_links_stay_in_the_sign_in_view() {
    let (tx, rx) = flume::unbounded();
    for link in [
      "https://accounts.google.com/ServiceLogin?continue=https://g.co/sc",
      "https://g.co.example/sc",
      "https://g.co/school",
    ] {
      assert!(allow_navigation(link.into(), false, &tx));
      assert!(!allow_navigation(link.into(), true, &tx));
      assert!(matches!(rx.try_recv(), Ok(Nav::Open(url)) if url == link));
    }
    for new_window in [false, true] {
      assert!(!allow_navigation("http://g.co/sc".into(), new_window, &tx));
    }
    assert!(rx.is_empty());
  }

  #[test]
  fn chat_home_counts_as_signed_in() {
    assert!(chat_signed_in("https://chat.google.com/"));
    assert!(chat_signed_in("https://chat.google.com/u/0/#chat/home"));
    assert!(chat_signed_in("https://chat.google.com?pli=1"));
    assert!(!chat_signed_in(
      "https://accounts.google.com/ServiceLogin?continue=https://chat.google.com/"
    ));
    assert!(!chat_signed_in("https://chat.google.com.example/"));
  }

  #[test]
  fn session_needs_the_account_and_the_sign_in_cookies() {
    let lsid = cookie("__Host-1PLSID", "accounts.google.com");
    assert!(!session_looks_complete(&[]));
    assert!(!session_looks_complete(&[cookie("NID", ".google.com"), lsid.clone()]));
    // What Chat alone opens with: Gmail and Calendar would ask to sign in again.
    assert!(!session_looks_complete(&[cookie("SAPISID", ".google.com")]));
    assert!(!session_looks_complete(&[
      cookie("SID", ".google.com"),
      cookie("LSID", ".google.com")
    ]));
    assert!(session_looks_complete(&[cookie("SAPISID", ".google.com"), lsid.clone()]));
    assert!(session_looks_complete(&[cookie("__Secure-1PSID", ".google.com"), lsid]));
  }
}
