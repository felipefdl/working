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

/// The `AVMediaType` of sound.
const SOUND: &str = "soun";

/// Whether macOS lets the app hear the microphone.
pub fn microphone() -> Status {
  let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
    return Status::NotAsked;
  };
  let kind = NSString::from_str(SOUND);
  // SAFETY: a class method taking one NSString and returning an NSInteger enum.
  let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: &*kind] };
  match status {
    3 => Status::Allowed,
    0 => Status::NotAsked,
    _ => Status::Denied,
  }
}

/// Raises the macOS prompt for the microphone; it only shows while the status is `NotAsked`.
pub fn request_microphone() {
  let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
    return;
  };
  let kind = NSString::from_str(SOUND);
  let ignore = RcBlock::new(|_granted: Bool| {});
  // SAFETY: a class method taking one NSString and a block of the declared shape.
  unsafe {
    let _: () = msg_send![class, requestAccessForMediaType: &*kind, completionHandler: &*ignore];
  }
}
