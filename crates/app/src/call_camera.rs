//! The user's camera in a call.
#![allow(unsafe_code, reason = "AVFoundation capture FFI")]
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "pixel sizes, within their bounds"
)]
//!
//! [`Camera::start`] opens a camera, the chosen one or the system's own, and hands every picture on twice, 1280
//! by 720 whatever the camera's own size: as the call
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
  AVMediaTypeVideo, AVVideoScalingModeKey, AVVideoScalingModeResizeAspectFill,
};
use objc2_core_foundation::CFString;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
  CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
  CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
  kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// The size of the pictures sent, which a camera of another size or shape is scaled and cropped to.
const SIZE: (u32, u32) = (1280, 720);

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

/// The cameras of this Mac, by the names the system gives them.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Cameras {
  pub names: Vec<String>,
  /// The system's own camera, which a call uses unless one is chosen.
  pub default: String,
}

/// Every camera there is now.
fn all() -> Option<Retained<NSArray<AVCaptureDevice>>> {
  // SAFETY: the framework's constant, and a class method taking it. The discovery session that replaces this
  // call names its camera kinds with constants macOS 13 does not have.
  #[expect(
    deprecated,
    reason = "its replacement needs constants newer than the oldest macOS the app runs on"
  )]
  unsafe {
    AVMediaTypeVideo.map(|video| AVCaptureDevice::devicesWithMediaType(video))
  }
}

/// The system's own camera.
fn system() -> Option<Retained<AVCaptureDevice>> {
  // SAFETY: the framework's constant, and a class method taking it.
  unsafe { AVMediaTypeVideo.and_then(|video| AVCaptureDevice::defaultDeviceWithMediaType(video)) }
}

/// The cameras there are now.
pub fn cameras() -> Cameras {
  // SAFETY: getters of valid devices.
  let name = |device: &AVCaptureDevice| unsafe { device.localizedName() }.to_string();
  Cameras {
    names: all().map_or_default(|devices| devices.iter().map(|device| name(&device)).collect()),
    default: system().map_or_default(|device| name(&device)),
  }
}

/// A `CoreVideo` key as the settings dictionary takes it.
const fn key(key: &'static CFString) -> &'static NSString {
  // SAFETY: a CFString is an NSString.
  unsafe { &*std::ptr::from_ref(key).cast::<NSString>() }
}

/// Why the camera could not be opened for the call.
#[derive(Debug)]
pub enum CameraError {
  Missing,
  Open(String),
  Busy,
  NoVideo,
}

/// The camera, on until dropped.
pub struct Camera {
  session: Option<Session>,
  queue: DispatchRetained<DispatchQueue>,
  /// The session's output holds the listener weakly: it lives as long as the camera.
  _listener: Retained<Listener>,
}

impl Camera {
  /// Turns on the camera named `chosen`, or the system's own when none is chosen or the chosen one is not
  /// connected. Pictures to send go to `frames`, and the user's own view of them to `preview`; both skip pictures
  /// their reader has not taken.
  pub fn start(
    chosen: Option<&str>,
    frames: flume::Sender<Screen>,
    preview: flume::Sender<Picture>,
  ) -> Result<Self, CameraError> {
    let named = chosen.and_then(|chosen| {
      // SAFETY: a getter of a valid device.
      all()?
        .iter()
        .find(|device| unsafe { device.localizedName() }.to_string() == chosen)
    });
    let device = named.or_else(system).ok_or(CameraError::Missing)?;
    // SAFETY: a valid device; the error comes back as a value.
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
      .map_err(|error| CameraError::Open(error.localizedDescription().to_string()))?;
    let listener: Retained<Listener> = {
      let this = Listener::alloc().set_ivars(Taker { frames, preview, last: Mutex::new(None) });
      // SAFETY: plain NSObject initializer.
      unsafe { msg_send![super(this), init] }
    };
    let queue = DispatchQueue::new("dev.felipefdl.working.camera", None);
    // The output scales to the size sent: the session's preset alone leaves a camera at its own size.
    let number = |value: u32| Retained::into_super(Retained::into_super(NSNumber::new_u32(value)));
    let (format, width, height) = (number(kCVPixelFormatType_32BGRA), number(SIZE.0), number(SIZE.1));
    // SAFETY: the frameworks' own constants.
    let (format_key, width_key, height_key, scaling) = unsafe {
      (
        key(kCVPixelBufferPixelFormatTypeKey),
        key(kCVPixelBufferWidthKey),
        key(kCVPixelBufferHeightKey),
        AVVideoScalingModeKey.zip(AVVideoScalingModeResizeAspectFill),
      )
    };
    let mut keys = vec![format_key, width_key, height_key];
    let mut values: Vec<&AnyObject> = vec![&format, &width, &height];
    // A camera of another shape is cropped to this one rather than squeezed into it.
    if let Some((key, fill)) = scaling {
      keys.push(key);
      values.push(fill);
    }
    // SAFETY: setters and calls of a new session and output with objects of the classes they declare.
    let session = unsafe {
      let session = AVCaptureSession::new();
      // A camera that cannot give this size keeps its own; the output scales to the size sent either way.
      if session.canSetSessionPreset(AVCaptureSessionPreset1280x720) {
        session.setSessionPreset(AVCaptureSessionPreset1280x720);
      }
      if !session.canAddInput(&input) {
        return Err(CameraError::Busy);
      }
      session.addInput(&input);
      let output = AVCaptureVideoDataOutput::new();
      let settings: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(&keys, &values);
      output.setVideoSettings(Some(&settings));
      output.setAlwaysDiscardsLateVideoFrames(true);
      output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*listener)), Some(&queue));
      if !session.canAddOutput(&output) {
        return Err(CameraError::NoVideo);
      }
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
