//! Animated pictures: every composited frame of a GIF or an animated WebP, within bounds on memory and work.

use std::time::Duration;

use gpui_kit::RenderImage;
use image::{AnimationDecoder, Delay, Frame, ImageDecoder, Limits, imageops};

/// How many bytes an animation's canvas takes at most, whatever the budget for its frames.
const MAX_CANVAS: u64 = 64 * 1024 * 1024;
/// The most frames an animation plays; a longer one is a still.
const MAX_FRAMES: u64 = 1000;
/// The most canvas pixels one animation composites over all its frames; a larger one is a still.
const MAX_PIXELS: u64 = 1 << 29;

/// Decodes an animation's frames, none larger than `max_dim`, and all smaller when they would not fit `budget` bytes.
/// One that breaks off plays the frames before the break. One that exceeds the limits, or has more frames than the
/// budget has pixels, is its first frame alone. `None` when there is no first frame, or no room for a pixel of it.
pub(super) fn frames<'a>(
  mut decoder: impl AnimationDecoder<'a> + ImageDecoder,
  max_dim: u32,
  budget: usize,
) -> Option<RenderImage> {
  let (width, height) = decoder.dimensions();
  let canvas = u64::from(width) * u64::from(height);
  if canvas == 0 || canvas > MAX_CANVAS / 4 {
    return None;
  }
  // From here on in pixels, of which every frame takes at least one.
  let budget = budget as u64 / 4;
  let max_frames = MAX_FRAMES.min(MAX_PIXELS / canvas).min(budget);
  if max_frames == 0 {
    return None;
  }
  // The canvas, a frame's own pixels, and the two composited: no frame is larger than the canvas.
  let mut limits = Limits::no_limits();
  limits.max_alloc = Some(canvas * 4 * 3);
  decoder.set_limits(limits).ok()?;

  let full = within_side((width, height), max_dim);
  let mut size = within_area(full, budget);
  let mut kept: Vec<Frame> = Vec::new();
  // The first frame as it was before the frames shrank.
  let mut still: Option<Frame> = None;
  for frame in decoder.into_frames().map_while(Result::ok) {
    let count = kept.len() as u64 + 1;
    if count > max_frames {
      let first = still.or_else(|| kept.into_iter().next())?;
      return Some(RenderImage::new(vec![first]));
    }
    if u64::from(size.0) * u64::from(size.1) * count > budget {
      // Room for as many frames again, so that a long animation shrinks only a few times.
      size = within_area(full, budget / (count * 2).min(max_frames));
      for frame in &mut kept {
        let smaller = imageops::thumbnail(frame.buffer(), size.0, size.1);
        let smaller = Frame::from_parts(smaller, 0, 0, frame.delay());
        still.get_or_insert(std::mem::replace(frame, smaller));
      }
    }
    let delay = playback_delay(frame.delay());
    let mut pixels = frame.into_buffer();
    if pixels.dimensions() != size {
      pixels = imageops::thumbnail(&pixels, size.0, size.1);
    }
    kept.push(Frame::from_parts(super::bgra(pixels), 0, 0, delay));
  }
  (!kept.is_empty()).then(|| RenderImage::new(kept))
}

/// The size scaled down until neither side is longer than `max_dim`.
fn within_side((width, height): (u32, u32), max_dim: u32) -> (u32, u32) {
  let longest = u64::from(width.max(height));
  let max_dim = u64::from(max_dim);
  if longest <= max_dim {
    return (width, height);
  }
  let scaled = |side: u32| ((u64::from(side) * max_dim + longest / 2) / longest).max(1) as u32;
  (scaled(width), scaled(height))
}

/// The size scaled down until it covers at most `pixels`, which is one or more. The shape gives way only when a side
/// would be shorter than a pixel.
fn within_area((width, height): (u32, u32), pixels: u64) -> (u32, u32) {
  let (wide, high) = (u64::from(width), u64::from(height));
  if wide * high <= pixels {
    return (width, height);
  }
  let scaled = |side: u64, other: u64| (pixels * side / other).isqrt().clamp(1, pixels) as u32;
  (scaled(wide, high), scaled(high, wide))
}

/// A frame's delay as browsers play it: 10 ms or less, which files use for "unset", is 100 ms.
fn playback_delay(delay: Delay) -> Delay {
  if Duration::from(delay) > Duration::from_millis(10) {
    delay
  } else {
    Delay::from_numer_denom_ms(100, 1)
  }
}

#[cfg(test)]
mod tests {
  use super::super::{Cursor, GifDecoder, decode, decoded_bytes, still};
  use super::*;
  use gif::DisposalMethod::{Background, Keep, Previous};

  const CLEAR: [u8; 4] = [0, 0, 0, 0];
  // As GPUI takes them: blue, green, red, alpha.
  const RED: [u8; 4] = [0, 0, 255, 255];
  const GREEN: [u8; 4] = [0, 255, 0, 255];
  const BLUE: [u8; 4] = [255, 0, 0, 255];

  fn part(at: (u16, u16), size: (u16, u16), pixels: &[u8], dispose: gif::DisposalMethod) -> gif::Frame<'static> {
    gif::Frame {
      left: at.0,
      top: at.1,
      width: size.0,
      height: size.1,
      buffer: pixels.to_vec().into(),
      delay: 5,
      transparent: Some(0),
      dispose,
      ..Default::default()
    }
  }

  /// A frame of one color over a whole square canvas.
  fn solid(side: u16, color: u8) -> gif::Frame<'static> {
    part((0, 0), (side, side), &vec![color; usize::from(side).pow(2)], Keep)
  }

  fn gif(canvas: (u16, u16), parts: &[gif::Frame<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
      // Clear, red, green, blue.
      let palette = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255]];
      let mut encoder = gif::Encoder::new(&mut bytes, canvas.0, canvas.1, palette.as_flattened()).unwrap();
      for frame in parts {
        encoder.write_frame(frame).unwrap();
      }
    }
    bytes
  }

  fn within(bytes: &[u8], max_dim: u32, budget: usize) -> Option<RenderImage> {
    frames(GifDecoder::new(Cursor::new(bytes)).unwrap(), max_dim, budget)
  }

  fn size(image: &RenderImage, frame: usize) -> (i32, i32) {
    let size = image.size(frame);
    (size.width.0, size.height.0)
  }

  /// Every frame is a square of its one color, for as long as `part` shows it.
  fn assert_plays(image: &RenderImage, side: u16, colors: &[[u8; 4]]) {
    assert_eq!(image.frame_count(), colors.len());
    for (frame, color) in colors.iter().enumerate() {
      assert_eq!(size(image, frame), (i32::from(side), i32::from(side)));
      assert_eq!(image.as_bytes(frame).unwrap(), color.repeat(usize::from(side).pow(2)));
      assert_eq!(Duration::from(image.delay(frame)), Duration::from_millis(50));
    }
  }

  #[test]
  fn frames_keep_their_own_delays_and_unset_ones_play_at_ten_a_second() {
    let parts = [0, 1, 2, 7, 150].map(|delay| gif::Frame { delay, ..solid(1, 1) });
    let bytes = gif((1, 1), &parts);
    let image = decode(&bytes, 512).unwrap();
    assert_eq!(decoded_bytes(&image), 5 * 4);
    assert_eq!(still(&bytes, 128).unwrap().frame_count(), 1);
    let delays: Vec<_> = (0..image.frame_count())
      .map(|frame| Duration::from(image.delay(frame)).as_millis())
      .collect();
    assert_eq!(delays, [100, 100, 20, 70, 1500]);
  }

  #[test]
  fn partial_frames_are_composited_by_their_disposal() {
    let parts = [
      part((0, 0), (2, 1), &[1, 1], Keep),
      part((1, 0), (1, 1), &[2], Previous),
      part((1, 0), (1, 1), &[0], Keep),
      part((1, 0), (1, 1), &[3], Background),
      part((0, 0), (1, 1), &[0], Keep),
    ];
    let image = decode(&gif((2, 1), &parts), 512).unwrap();
    let frames: Vec<_> = (0..image.frame_count())
      .map(|frame| image.as_bytes(frame).unwrap().to_vec())
      .collect();
    assert_eq!(
      frames,
      [
        [RED, RED].concat(),
        [RED, GREEN].concat(),
        [RED, RED].concat(),
        [RED, BLUE].concat(),
        [RED, CLEAR].concat(),
      ]
    );
  }

  #[test]
  fn every_frame_is_scaled_to_the_requested_size() {
    let parts = [1, 3].map(|color| part((0, 0), (8, 4), &[color; 32], Keep));
    let image = decode(&gif((8, 4), &parts), 4).unwrap();
    assert_eq!(image.frame_count(), 2);
    for (frame, color) in [RED, BLUE].into_iter().enumerate() {
      assert_eq!(size(&image, frame), (4, 2));
      assert_eq!(image.as_bytes(frame).unwrap(), color.repeat(8));
    }
  }

  #[test]
  fn an_animation_keeps_its_size_within_the_budget_and_shrinks_over_it() {
    let bytes = gif((4, 4), &[1, 2, 3, 1].map(|color| solid(4, color)));
    // Four frames of 4 x 4 take 256 bytes.
    for (budget, side) in [(usize::MAX, 4), (256, 4), (255, 2), (128, 2)] {
      assert_plays(&within(&bytes, 512, budget).unwrap(), side, &[RED, GREEN, BLUE, RED]);
    }
  }

  #[test]
  fn frames_shrink_to_a_pixel_and_more_than_the_budget_holds_are_a_full_size_still() {
    // Room for 32 pixels.
    let budget = 128;
    let mut parts = vec![solid(4, 1); 32];
    assert_plays(&within(&gif((4, 4), &parts), 512, budget).unwrap(), 1, &[RED; 32]);
    parts.push(solid(4, 2));
    let mut bytes = gif((4, 4), &parts);
    assert_plays(&within(&bytes, 512, budget).unwrap(), 4, &[RED]);
    // Without a whole 33rd frame, the others still fit.
    bytes.truncate(bytes.len() - 10);
    assert_plays(&within(&bytes, 512, budget).unwrap(), 1, &[RED; 32]);
  }

  #[test]
  fn a_first_frame_over_the_budget_shrinks_in_its_own_shape() {
    for (canvas, budget, expected) in [
      ((8, 4), 32, (4, 2)),
      ((4, 8), 32, (2, 4)),
      ((16, 1), 16, (4, 1)),
      ((1, 16), 16, (1, 4)),
      ((8, 4), 4, (1, 1)),
    ] {
      let pixels = vec![1; usize::from(canvas.0) * usize::from(canvas.1)];
      let bytes = gif(canvas, &[part((0, 0), canvas, &pixels, Keep)]);
      let image = within(&bytes, 512, budget).unwrap();
      assert_eq!(image.frame_count(), 1);
      assert_eq!(size(&image, 0), expected, "{canvas:?} in {budget} bytes");
      assert!(within(&bytes, 512, 3).is_none(), "no room for a pixel");
    }
  }

  #[test]
  fn a_file_that_breaks_off_plays_its_whole_frames() {
    let mut bytes = gif((4, 4), &[1, 2, 3, 1].map(|color| solid(4, color)));
    bytes.truncate(bytes.len() - 10);
    for (budget, side) in [(256, 4), (128, 2)] {
      assert_plays(&within(&bytes, 512, budget).unwrap(), side, &[RED, GREEN, BLUE]);
    }
    let mut bytes = gif((4, 4), &[1, 2].map(|color| solid(4, color)));
    bytes.truncate(bytes.len() - 10);
    assert_plays(&within(&bytes, 512, 128).unwrap(), 4, &[RED]);
  }

  #[test]
  fn a_file_without_its_trailer_plays_every_frame() {
    let mut bytes = gif((4, 4), &[1, 2, 3, 1].map(|color| solid(4, color)));
    assert_eq!(bytes.pop(), Some(0x3B));
    let garbage = [bytes.as_slice(), &[0xFF]].concat();
    for bytes in [bytes, garbage] {
      for (budget, side) in [(256, 4), (128, 2)] {
        assert_plays(&within(&bytes, 512, budget).unwrap(), side, &[RED, GREEN, BLUE, RED]);
      }
    }
  }

  #[test]
  fn a_file_without_a_whole_first_frame_is_rejected() {
    let mut bytes = gif((4, 4), &[solid(4, 1)]);
    bytes.truncate(bytes.len() - 10);
    assert!(decode(&bytes, 512).is_none());
    assert!(decode(&gif((4, 4), &[]), 512).is_none());
  }

  #[test]
  fn too_many_frames_are_a_still() {
    let mut parts: Vec<_> = (0..MAX_FRAMES).map(|_| solid(1, 1)).collect();
    assert_eq!(decode(&gif((1, 1), &parts), 512).unwrap().frame_count(), parts.len());
    parts.push(solid(1, 1));
    assert_eq!(decode(&gif((1, 1), &parts), 512).unwrap().frame_count(), 1);
  }

  #[test]
  fn oversized_canvases_and_frames_are_rejected() {
    assert!(within(&gif((4096, 4097), &[solid(1, 1)]), 512, usize::MAX).is_none());
    assert!(decode(&gif((u16::MAX, u16::MAX), &[solid(1, 1)]), 512).is_none());
    assert!(decode(&gif((0, 0), &[solid(1, 1)]), 512).is_none());
    assert!(decode(&gif((1, 1), &[solid(8, 1)]), 512).is_none());
    let late = gif((1, 1), &[solid(1, 1), solid(8, 1)]);
    assert_eq!(decode(&late, 512).unwrap().frame_count(), 1);
  }
}
