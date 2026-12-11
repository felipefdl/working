//! The user's camera in a call.
#![allow(unsafe_code, reason = "AVFoundation capture FFI")]
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "pixel sizes, within their bounds"
)]
//!
//! [`Camera::start`] opens the Mac's own camera at 1280 by 720 and hands every picture on twice: as the call
//! sends it (`gchat_meet::Screen`, planar YUV), and as the window shows it to the user themselves, mirrored the
//! way a mirror would. Fifteen pictures a second go out; the camera's others are skipped.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchRetained};
use gchat_meet::{Picture, Screen};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
  AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession,
  AVCaptureSessionPreset1280x720, AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
  AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
  CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
  CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
  kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};

/// The least time between two pictures sent: fifteen a second.
const BETWEEN: Duration = Duration::from_millis(66);

/// Where the camera's pictures go. Its callback runs on a queue of its own.
struct Taker {
  frames: flume::Sender<Screen>,
  preview: flume::Sender<Picture>,
  last: Mutex<Option<Instant>>,
}

define_class!(
  #[unsafe(super(NSObject))]
  #[name = "WorkingCallCamera"]
  #[ivars = Taker]
  struct Listener;

  unsafe impl NSObjectProtocol for Listener {}

  unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Listener {
    #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
    fn output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
      self.picture(sample);
    }
  }
);

impl Listener {
  /// Hands a picture on, unless the one before it went too recently or the call has not taken that one yet.
  fn picture(&self, sample: &CMSampleBuffer) {
    let taker = self.ivars();
    if let Ok(mut last) = taker.last.lock() {
      if last.is_some_and(|at| at.elapsed() < BETWEEN) {
        return;
      }
      *last = Some(Instant::now());
    }
    // SAFETY: a getter on a valid sample buffer.
    let Some(buffer) = (unsafe { sample.image_buffer() }) else {
      return;
    };
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: locked for reading here and unlocked below, with the same flags.
    if unsafe { CVPixelBufferLockBaseAddress(&buffer, read_only) } != 0 {
      return;
    }
    let (width, height) = (CVPixelBufferGetWidth(&buffer), CVPixelBufferGetHeight(&buffer));
    let stride = CVPixelBufferGetBytesPerRow(&buffer);
    let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
    if !base.is_null() && stride >= width * 4 {
      // SAFETY: a locked pixel buffer holds `stride` bytes for each of its rows.
      let bytes = unsafe { std::slice::from_raw_parts(base, stride * height) };
      if !taker.frames.is_full()
        && let Some(screen) = crate::screen::i420(bytes, stride, (width, height))
      {
        let _ = taker.frames.try_send(screen);
      }
      if !taker.preview.is_full() {
        let _ = taker.preview.try_send(mirrored(bytes, stride, (width, height)));
      }
    }
    // SAFETY: the lock taken above.
    unsafe { CVPixelBufferUnlockBaseAddress(&buffer, read_only) };
  }
}

/// BGRA rows of `stride` bytes as a picture with its left and right swapped: how people know themselves.
fn mirrored(bgra: &[u8], stride: usize, (width, height): (usize, usize)) -> Picture {
  let mut out = Vec::with_capacity(width * height * 4);
  for row in bgra.chunks(stride).take(height) {
    let pixels = row.get(..width * 4).unwrap_or_default().as_chunks::<4>().0;
    out.extend(pixels.iter().rev().flatten());
  }
  Picture {
    device: String::new(),
    width: width as u32,
    height: height as u32,
    bgra: out,
  }
}

/// A capture session that may be started and stopped off the main thread, as Apple asks: both wait for the
/// camera.
struct Session(Retained<AVCaptureSession>);

// SAFETY: `AVCaptureSession` is safe to start and stop from any one thread at a time, which is all that is done
// with it off the thread that made it.
#[expect(
  clippy::non_send_fields_in_send_ty,
  reason = "an Objective-C object Apple documents as usable from any thread"
)]
unsafe impl Send for Session {}

/// The camera, on until dropped.
pub struct Camera {
  session: Option<Session>,
  queue: DispatchRetained<DispatchQueue>,
  /// The session's output holds the listener weakly: it lives as long as the camera.
  _listener: Retained<Listener>,
}

impl Camera {
  /// Turns the Mac's camera on. Pictures to send go to `frames`, and the user's own view of them to `preview`;
  /// both skip pictures their reader has not taken.
  pub fn start(frames: flume::Sender<Screen>, preview: flume::Sender<Picture>) -> Result<Self, String> {
    // SAFETY: the framework's constant, and a class method taking it.
    let device = unsafe { AVMediaTypeVideo.and_then(|video| AVCaptureDevice::defaultDeviceWithMediaType(video)) }
      .ok_or("this Mac has no camera")?;
    // SAFETY: a valid device; the error comes back as a value.
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
      .map_err(|error| format!("the camera could not be opened: {}", error.localizedDescription()))?;
    let listener: Retained<Listener> = {
      let this = Listener::alloc().set_ivars(Taker { frames, preview, last: Mutex::new(None) });
      // SAFETY: plain NSObject initializer.
      unsafe { msg_send![super(this), init] }
    };
    let queue = DispatchQueue::new("dev.felipefdl.working.camera", None);
    // SAFETY: setters and calls of a new session and output with objects of the classes they declare; the key is
    // the framework's own string, and a CFString is an NSString.
    let session = unsafe {
      let session = AVCaptureSession::new();
      session.setSessionPreset(AVCaptureSessionPreset1280x720);
      if !session.canAddInput(&input) {
        return Err("the camera is in use in a way that leaves no room for the call".into());
      }
      session.addInput(&input);
      let output = AVCaptureVideoDataOutput::new();
      let key = &*std::ptr::from_ref(kCVPixelBufferPixelFormatTypeKey).cast::<NSString>();
      let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
      let settings: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[key], &[&*Retained::into_super(Retained::into_super(format))]);
      output.setVideoSettings(Some(&settings));
      output.setAlwaysDiscardsLateVideoFrames(true);
      output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*listener)), Some(&queue));
      session.addOutput(&output);
      session
    };
    let starting = Session(session.clone());
    // Starting waits for the camera, so it happens on the camera's own queue.
    queue.exec_async(move || {
      let starting = starting;
      // SAFETY: a configured session.
      unsafe { starting.0.startRunning() };
    });
    Ok(Self {
      session: Some(Session(session)),
      queue,
      _listener: listener,
    })
  }
}

impl Drop for Camera {
  fn drop(&mut self) {
    // Stopping waits for the camera too; the queue runs it after the start it may still be doing.
    if let Some(session) = self.session.take() {
      self.queue.exec_async(move || {
        let session = session;
        // SAFETY: the session made in `start`.
        unsafe { session.0.stopRunning() };
      });
    }
  }
}

#[cfg(test)]
mod tests {
  use super::mirrored;

  #[test]
  fn the_users_own_view_is_mirrored() {
    // Two pixels a row in rows of 12 bytes: the padding after them is left out.
    let bgra = [1, 1, 1, 255, 2, 2, 2, 255, 0, 0, 0, 0, 3, 3, 3, 255, 4, 4, 4, 255, 0, 0, 0, 0];
    let picture = mirrored(&bgra, 12, (2, 2));
    assert_eq!((picture.width, picture.height), (2, 2));
    assert_eq!(picture.bgra, [2, 2, 2, 255, 1, 1, 1, 255, 4, 4, 4, 255, 3, 3, 3, 255]);
  }
}
