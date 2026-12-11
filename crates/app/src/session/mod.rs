//! The Google session in a webview's cookie store, read out after a sign-in.
//!
//! Each OS has a file of its own (`macos.rs`, `linux.rs`, `windows.rs`) with the function below, which only passes
//! the call on, so callers never name an OS. It runs on the main thread, inside a GPUI update, and answers through a
//! channel: an implementation must not wait by spinning the platform's event loop there, which re-enters GPUI while
//! the app is borrowed. Session cookies are domain cookies (`.google.com`): an implementation keeps the leading dot.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(target_os = "windows")]
use windows as os;

use gchat_core::SessionCookie;

/// Reads the session's cookies as the webview holds them now: those of `.google.com`, `chat.google.com`, and
/// `accounts.google.com`.
pub fn read(web: &wry::WebView) -> flume::Receiver<Vec<SessionCookie>> {
  os::read(web)
}
