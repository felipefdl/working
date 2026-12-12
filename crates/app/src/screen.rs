//! Screen sharing for a call.
#![allow(unsafe_code, reason = "ScreenCaptureKit FFI")]
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::cast_precision_loss,
  reason = "pixel sizes and color arithmetic, within their bounds"
)]
//!
//! [`Share::pick`] opens the macOS picker. What the user picks there is captured and comes out as pictures the
//! call sends (`gchat_meet::Screen`, planar YUV), at most [`MAX_WIDTH`] pixels wide. Content picked this way needs
//! no Screen Recording permission.
//!
//! The picker needs macOS 14: before that [`available`] is false and a call cannot share.

use std::sync::Mutex;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use gchat_meet::Screen;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
  CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
  CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
  kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString};
use objc2_screen_capture_kit::{
  SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration, SCContentSharingPickerMode,
  SCContentSharingPickerObserver, SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate,
  SCStreamFrameInfoContentRect, SCStreamFrameInfoContentScale, SCStreamFrameInfoScaleFactor, SCStreamFrameInfoStatus,
  SCStreamOutput, SCStreamOutputType,
};

/// Shared screens are mostly still; this is as often as a change is picked up.
const FRAMES_PER_SECOND: i32 = 5;
/// The widest picture sent: a Retina screen is scaled down to it, which keeps text sharp at what a call can carry.
const MAX_WIDTH: usize = 1920;

/// Whether this macOS has the system picker for shared content.
pub fn available() -> bool {
  AnyClass::get(c"SCContentSharingPicker").is_some()
}

/// Why a share is over without the call having stopped it.
pub enum End {
  /// The picker was closed without a choice, or the capture could not start.
  Cancelled,
  /// macOS stopped the capture: "Stop Sharing" in the menu bar, or the shared window closed.
  Stopped,
}

/// A size in pixels.
type Size = (usize, usize);

/// The running capture of what was picked.
struct Capture {
  stream: Retained<SCStream>,
  /// The frame size the stream is set to.
  size: Size,
}

/// What the picker and the stream report to. Their callbacks arrive on queues of their own.
struct Session {
  frames: flume::Sender<Screen>,
  end: flume::Sender<End>,
  /// Frames are converted here, off the main thread.
  queue: dispatch2::DispatchRetained<DispatchQueue>,
  capture: Mutex<Option<Capture>>,
}

define_class!(
  #[unsafe(super(NSObject))]
  #[name = "WorkingScreenShare"]
  #[ivars = Session]
  struct Listener;

  unsafe impl NSObjectProtocol for Listener {}

  unsafe impl SCContentSharingPickerObserver for Listener {
    /// Also sent when the picker was opened from the menu bar to change a running share and then closed; that
    /// share goes on.
    #[unsafe(method(contentSharingPicker:didCancelForStream:))]
    fn cancelled(&self, _picker: &SCContentSharingPicker, _stream: Option<&SCStream>) {
      if self.ivars().capture.lock().is_ok_and(|capture| capture.is_none()) {
        let _ = self.ivars().end.send(End::Cancelled);
      }
    }

    /// The first pick starts the capture. A later one, from the menu bar, changes what it shows.
    #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
    fn picked(&self, _picker: &SCContentSharingPicker, filter: &SCContentFilter, _stream: Option<&SCStream>) {
      self.show(filter);
    }

    #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
    fn failed(&self, error: &NSError) {
      tracing::warn!("the screen picker did not open: {}", error.localizedDescription());
      let _ = self.ivars().end.send(End::Cancelled);
    }
  }

  unsafe impl SCStreamDelegate for Listener {
    #[unsafe(method(stream:didStopWithError:))]
    fn stopped(&self, _stream: &SCStream, _error: &NSError) {
      if let Ok(mut capture) = self.ivars().capture.lock() {
        *capture = None;
      }
      let _ = self.ivars().end.send(End::Stopped);
    }
  }

  unsafe impl SCStreamOutput for Listener {
    #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
    fn output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
      if kind == SCStreamOutputType::Screen {
        self.frame(sample);
      }
    }
  }
);

impl Listener {
  fn show(&self, filter: &SCContentFilter) {
    let Ok(mut capture) = self.ivars().capture.lock() else {
      return;
    };
    // SAFETY: plain getters on the filter the picker just handed over.
    let (rect, scale) = unsafe { (filter.contentRect(), f64::from(filter.pointPixelScale())) };
    let size = (pixels(rect.size.width * scale), pixels(rect.size.height * scale));
    let configuration = configuration(size);
    if let Some(running) = capture.as_mut() {
      // SAFETY: both take an object of the declared class; no completion handler is wanted.
      unsafe {
        running.stream.updateContentFilter_completionHandler(filter, None);
        running.stream.updateConfiguration_completionHandler(&configuration, None);
      }
      running.size = size;
      return;
    }
    // SAFETY: the designated initializer, with this object as the delegate it declares it is.
    let stream = unsafe {
      SCStream::initWithFilter_configuration_delegate(
        SCStream::alloc(),
        filter,
        &configuration,
        Some(ProtocolObject::from_ref(self)),
      )
    };
    // SAFETY: this object implements the output protocol, and the queue outlives the stream.
    let added = unsafe {
      stream.addStreamOutput_type_sampleHandlerQueue_error(
        ProtocolObject::from_ref(self),
        SCStreamOutputType::Screen,
        Some(&self.ivars().queue),
      )
    };
    if let Err(error) = added {
      tracing::warn!("the screen capture has no output: {}", error.localizedDescription());
      let _ = self.ivars().end.send(End::Cancelled);
      return;
    }
    let end = self.ivars().end.clone();
    let started = RcBlock::new(move |error: *mut NSError| {
      // SAFETY: the handler gets a valid error or null.
      if let Some(error) = unsafe { error.as_ref() } {
        tracing::warn!("the screen capture did not start: {}", error.localizedDescription());
        let _ = end.send(End::Cancelled);
      }
    });
    // SAFETY: a block of the declared shape.
    unsafe { stream.startCaptureWithCompletionHandler(Some(&started)) };
    *capture = Some(Capture { stream, size });
  }

  /// Sends the frame on when it holds a new picture. Called on the capture queue; a picture the call has not
  /// taken yet is replaced by none, so they never pile up.
  fn frame(&self, sample: &CMSampleBuffer) {
    let Some(content) = Content::of(sample) else {
      return;
    };
    // SAFETY: a getter on a valid sample buffer.
    let Some(buffer) = (unsafe { sample.image_buffer() }) else {
      return;
    };
    // A shared window was resized: the following frames come at its new size.
    if let Ok(mut capture) = self.ivars().capture.lock()
      && let Some(running) = capture.as_mut()
      && running.size != content.full
    {
      running.size = content.full;
      // SAFETY: takes an object of the declared class; no completion handler is wanted.
      unsafe {
        running
          .stream
          .updateConfiguration_completionHandler(&configuration(content.full), None);
      }
    }
    if !self.ivars().frames.is_full()
      && let Some(screen) = screen(&buffer, content.shown)
    {
      let _ = self.ivars().frames.try_send(screen);
    }
  }
}

/// Where the shared content is in a frame.
struct Content {
  /// The part of the frame that holds the content, from its top left.
  shown: Size,
  /// The content's size at its real pixels, which the stream should be set to.
  full: Size,
}

impl Content {
  /// Reads what the stream attached to a frame. `None` when the frame has no new picture.
  fn of(sample: &CMSampleBuffer) -> Option<Self> {
    // SAFETY: a getter on a valid sample buffer.
    let attachments = unsafe { sample.sample_attachments_array(false) }?;
    if attachments.count() < 1 {
      return None;
    }
    // SAFETY: the index is in bounds, and a frame's attachments are dictionaries.
    let info = unsafe { attachments.value_at_index(0).cast::<NSDictionary>().as_ref() }?;
    // SAFETY: the keys are constants of the framework.
    let (status, rect, content_scale, scale) = unsafe {
      (
        SCStreamFrameInfoStatus,
        SCStreamFrameInfoContentRect,
        SCStreamFrameInfoContentScale,
        SCStreamFrameInfoScaleFactor,
      )
    };
    let value =
      |dictionary: &NSDictionary, key: &NSString| dictionary.objectForKey(key.as_ref())?.downcast::<NSNumber>().ok();
    let number = |dictionary: &NSDictionary, key: &NSString| Some(value(dictionary, key)?.doubleValue());
    if value(info, status)?.integerValue() != SCFrameStatus::Complete.0 {
      return None;
    }
    // The rectangle comes as a dictionary of its numbers, in points of the frame.
    let rect = info.objectForKey(rect.as_ref())?.downcast::<NSDictionary>().ok()?;
    let width = number(&rect, &NSString::from_str("Width"))?;
    let height = number(&rect, &NSString::from_str("Height"))?;
    let scale = number(info, scale)?;
    // How much the content was shrunk to fit a frame that was set for a smaller window.
    let content_scale = number(info, content_scale).filter(|scale| *scale > 0.).unwrap_or(1.);
    Some(Self {
      shown: (pixels(width * scale), pixels(height * scale)),
      full: (pixels(width / content_scale * scale), pixels(height / content_scale * scale)),
    })
  }
}

const fn pixels(length: f64) -> usize {
  length.round().max(0.) as usize
}

fn configuration(size: Size) -> Retained<SCStreamConfiguration> {
  let size = fitted(size);
  // SAFETY: plain setters on a new configuration.
  unsafe {
    let configuration = SCStreamConfiguration::new();
    configuration.setWidth(size.0);
    configuration.setHeight(size.1);
    configuration.setPixelFormat(kCVPixelFormatType_32BGRA);
    configuration.setMinimumFrameInterval(CMTime::new(1, FRAMES_PER_SECOND));
    configuration.setShowsCursor(true);
    configuration
  }
}

/// `size` scaled down to [`MAX_WIDTH`] when it is wider, keeping its shape.
fn fitted(size: Size) -> Size {
  if size.0 <= MAX_WIDTH {
    return size;
  }
  (MAX_WIDTH, pixels(size.1 as f64 * MAX_WIDTH as f64 / size.0 as f64))
}

/// The top left `shown` pixels of a BGRA frame as a picture to send.
fn screen(buffer: &CVPixelBuffer, shown: Size) -> Option<Screen> {
  let read_only = CVPixelBufferLockFlags::ReadOnly;
  // SAFETY: locked for reading here and unlocked below, with the same flags.
  if unsafe { CVPixelBufferLockBaseAddress(buffer, read_only) } != 0 {
    return None;
  }
  let width = shown.0.min(CVPixelBufferGetWidth(buffer));
  let height = shown.1.min(CVPixelBufferGetHeight(buffer));
  let stride = CVPixelBufferGetBytesPerRow(buffer);
  let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>();
  let screen = if base.is_null() || stride < width * 4 {
    None
  } else {
    // SAFETY: a locked pixel buffer holds `stride` bytes for each of its rows, and `height` is within them.
    let bytes = unsafe { std::slice::from_raw_parts(base, stride * height) };
    i420(bytes, stride, (width, height))
  };
  // SAFETY: the lock taken above.
  unsafe { CVPixelBufferUnlockBaseAddress(buffer, read_only) };
  screen
}

/// BGRA rows of `stride` bytes as planar YUV 4:2:0 in video range (BT.601), cut to even sides. `None` for a
/// picture with no pixels.
pub fn i420(bgra: &[u8], stride: usize, size: (usize, usize)) -> Option<Screen> {
  let (width, height) = (size.0 & !1, size.1 & !1);
  if width == 0 || height == 0 || bgra.len() < stride * (height - 1) + width * 4 {
    return None;
  }
  let mut out = vec![0u8; width * height * 3 / 2];
  let (luma, chroma) = out.split_at_mut(width * height);
  let (u_plane, v_plane) = chroma.split_at_mut(width * height / 4);
  for (row, line) in bgra.chunks(stride).take(height).enumerate() {
    let pixels = line[..width * 4].as_chunks::<4>().0;
    for (out, &[blue, green, red, _]) in luma[row * width..(row + 1) * width].iter_mut().zip(pixels) {
      let (red, green, blue) = (i32::from(red), i32::from(green), i32::from(blue));
      *out = (((66 * red + 129 * green + 25 * blue + 128) >> 8) + 16) as u8;
    }
    // One color sample for every two by two pixels, from the top left one's row pair averaged across.
    if row % 2 == 0 {
      let start = row / 2 * (width / 2);
      for (index, pair) in pixels.as_chunks::<2>().0.iter().enumerate() {
        let [[blue_a, green_a, red_a, _], [blue_b, green_b, red_b, _]] = *pair;
        let red = i32::midpoint(i32::from(red_a), i32::from(red_b));
        let green = i32::midpoint(i32::from(green_a), i32::from(green_b));
        let blue = i32::midpoint(i32::from(blue_a), i32::from(blue_b));
        u_plane[start + index] = (((-38 * red - 74 * green + 112 * blue + 128) >> 8) + 128) as u8;
        v_plane[start + index] = (((112 * red - 94 * green - 18 * blue + 128) >> 8) + 128) as u8;
      }
    }
  }
  Some(Screen {
    width: width as u32,
    height: height as u32,
    i420: out,
  })
}

/// A screen share from the picker to its end. Dropping it closes the picker and stops the capture.
pub struct Share {
  listener: Retained<Listener>,
}

impl Share {
  /// Opens the macOS picker for a window or a display. Frames of what is picked go to `frames`, one each time
  /// the picture changes; `end` hears when the share is over without having been dropped.
  pub fn pick(frames: flume::Sender<Screen>, end: flume::Sender<End>) -> Self {
    let session = Session {
      frames,
      end,
      queue: DispatchQueue::new("dev.felipefdl.working.screen", None),
      capture: Mutex::new(None),
    };
    let listener: Retained<Listener> = {
      let this = Listener::alloc().set_ivars(session);
      // SAFETY: plain NSObject initializer.
      unsafe { msg_send![super(this), init] }
    };
    // SAFETY: setters and calls of the picker with objects of the classes they declare.
    unsafe {
      let picker = SCContentSharingPicker::sharedPicker();
      let configuration = SCContentSharingPickerConfiguration::new();
      configuration
        .setAllowedPickerModes(SCContentSharingPickerMode::SingleWindow | SCContentSharingPickerMode::SingleDisplay);
      picker.setDefaultConfiguration(&configuration);
      picker.setMaximumStreamCount(Some(&NSNumber::new_isize(1)));
      picker.addObserver(ProtocolObject::from_ref(&*listener));
      picker.setActive(true);
      picker.present();
    }
    Self { listener }
  }
}

impl Drop for Share {
  fn drop(&mut self) {
    // SAFETY: calls of the picker and the stream with objects of the classes they declare.
    unsafe {
      let picker = SCContentSharingPicker::sharedPicker();
      picker.removeObserver(ProtocolObject::from_ref(&*self.listener));
      picker.setActive(false);
      // The stream holds the listener as its output: taking it out here lets both go.
      if let Ok(mut capture) = self.listener.ivars().capture.lock()
        && let Some(running) = capture.take()
      {
        running.stream.stopCaptureWithCompletionHandler(None);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{fitted, i420};

  #[test]
  fn wide_screens_are_scaled_down() {
    assert_eq!(fitted((1440, 900)), (1440, 900));
    assert_eq!(fitted((3456, 2234)), (1920, 1241));
  }

  #[test]
  fn colors_become_video_range_yuv() {
    // Three by three pixels in rows of 16 bytes: white, with the last row and column cut off for even sides.
    let mut bgra = vec![255u8; 16 * 3];
    // The top left pixel is pure red.
    bgra[..4].copy_from_slice(&[0, 0, 255, 255]);
    let screen = i420(&bgra, 16, (3, 3)).expect("a picture");
    assert_eq!((screen.width, screen.height), (2, 2));
    // Luma: red is 82, white 235. Chroma of the red and white pair averaged: pink.
    assert_eq!(screen.i420, [82, 235, 235, 235, 109, 184]);
    assert!(i420(&bgra, 16, (1, 3)).is_none());
  }
}
