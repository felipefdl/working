//! What macOS lets the app use, for the checklist in Settings: read here, and asked for from there.
#![allow(unsafe_code, reason = "AVFoundation authorization FFI")]

use block2::RcBlock;
use objc2::msg_send;
use objc2::runtime::{AnyClass, Bool};
use objc2_foundation::NSString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
  Allowed,
  Denied,
  /// macOS has not asked the user yet.
  NotAsked,
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

/// The `AVMediaType` of sound, and of pictures.
const SOUND: &str = "soun";
const VIDEO: &str = "vide";

fn status(kind: &str) -> Status {
  let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
    return Status::NotAsked;
  };
  let kind = NSString::from_str(kind);
  // SAFETY: a class method taking one NSString and returning an NSInteger enum.
  let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: &*kind] };
  match status {
    3 => Status::Allowed,
    0 => Status::NotAsked,
    _ => Status::Denied,
  }
}

/// Raises the macOS prompt for one kind of media; it only shows while the status is `NotAsked`.
fn request(kind: &str) {
  let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
    return;
  };
  let kind = NSString::from_str(kind);
  let ignore = RcBlock::new(|_granted: Bool| {});
  // SAFETY: a class method taking one NSString and a block of the declared shape.
  unsafe {
    let _: () = msg_send![class, requestAccessForMediaType: &*kind, completionHandler: &*ignore];
  }
}

/// Whether macOS lets the app hear the microphone.
pub fn microphone() -> Status {
  status(SOUND)
}

/// Raises the macOS prompt for the microphone; it only shows while the status is `NotAsked`.
pub fn request_microphone() {
  request(SOUND);
}

/// Whether macOS lets the app see the camera.
pub fn camera() -> Status {
  status(VIDEO)
}

/// Raises the macOS prompt for the camera; it only shows while the status is `NotAsked`.
pub fn request_camera() {
  request(VIDEO);
}
