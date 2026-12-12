//! Pictures: someone's shared screen in, as VP8 or VP9, and this person's screen out, as VP8.
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::cast_possible_wrap,
  clippy::indexing_slicing,
  reason = "pixel arithmetic over planes whose sizes were checked"
)]

use std::collections::BTreeMap;
use std::num::NonZero;

use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use rtc::rtp::codec::vp8::Vp8Packet;
use rtc::rtp::codec::vp9::Vp9Packet;
use rtc::rtp::packetizer::Depacketizer as _;
use vpx_rs::enc::ctrl::{EncoderControlSet, Vp8ScreenContentMode};

/// The payload type of VP8, in both directions.
pub const VP8: u8 = 104;
/// The payload type of VP9, which only comes in.
pub const VP9: u8 = 108;

/// A decoded picture, top row first, four bytes a pixel: blue, green, red, alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
  /// The device that sends it: `spaces/<id>/devices/<n>`, a person's camera or a shared screen.
  pub device: String,
  /// Pixels across.
  pub width: u32,
  /// Pixels down.
  pub height: u32,
  /// `width × height × 4` bytes.
  pub bgra: Vec<u8>,
}

/// A picture to send: planar YUV 4:2:0 (I420), the luma plane, then U, then V, with even sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
  /// Pixels across.
  pub width: u32,
  /// Pixels down.
  pub height: u32,
  /// `width × height × 3 / 2` bytes.
  pub i420: Vec<u8>,
}

/// One packet of a picture stream, as far as putting frames together needs it.
pub struct Part<'a> {
  /// Its sequence number.
  pub sequence: u16,
  /// Its timestamp: the packets of one frame share it.
  pub timestamp: u32,
  /// The last packet of its frame.
  pub marker: bool,
  /// [`VP8`] or [`VP9`].
  pub kind: u8,
  /// Its payload.
  pub payload: &'a Bytes,
}

/// A frame, whole and in order.
#[derive(Debug, PartialEq, Eq)]
pub struct Assembled {
  /// [`VP8`] or [`VP9`].
  pub kind: u8,
  /// A picture that needs no earlier one.
  pub key: bool,
  /// The frame's bytes.
  pub data: Vec<u8>,
}

/// The most packets one frame is put together from, about 2 MB of picture.
const PARTS: usize = 2048;
/// The longest side a decoded picture is taken at.
const SIDE: usize = 8192;

/// Puts a stream's packets back into frames: a frame is the packets of one timestamp, in order, from the one that
/// begins it to the one marked last. A frame with a packet missing when the next begins is lost.
#[derive(Default)]
pub struct Assembler {
  parts: BTreeMap<i32, Bytes>,
  timestamp: Option<u32>,
  first: u16,
  begun: bool,
  key: bool,
  ended: bool,
  /// Frames that were given up, since the last [`Assembler::take_lost`].
  lost: u64,
}

impl Assembler {
  /// Takes a packet: the frame it completes, if it does.
  pub fn push(&mut self, part: &Part<'_>) -> Option<Assembled> {
    if self.timestamp != Some(part.timestamp) {
      if !self.parts.is_empty() {
        self.lost += 1;
      }
      self.parts.clear();
      self.timestamp = Some(part.timestamp);
      self.first = part.sequence;
      (self.begun, self.key, self.ended) = (false, false, false);
    }
    let (begins, key, payload) = if part.kind == VP8 {
      let mut header = Vp8Packet::default();
      let payload = header.depacketize(part.payload).ok()?;
      (
        header.s == 1 && header.pid == 0,
        payload.first().is_some_and(|byte| byte & 1 == 0),
        payload,
      )
    } else {
      let mut header = Vp9Packet::default();
      let payload = header.depacketize(part.payload).ok()?;
      (header.b, !header.p, payload)
    };
    if begins && !self.begun {
      (self.begun, self.key) = (true, key);
    }
    self
      .parts
      .insert(i32::from(part.sequence.wrapping_sub(self.first) as i16), payload);
    // No picture takes this many packets: one that never ends is given up rather than kept.
    if self.parts.len() > PARTS {
      self.parts.clear();
      self.lost += 1;
      return None;
    }
    self.ended |= part.marker;
    let (low, high) = (*self.parts.first_key_value()?.0, *self.parts.last_key_value()?.0);
    if !self.begun || !self.ended || self.parts.len() as i32 != high - low + 1 {
      return None;
    }
    let data = self.parts.values().flat_map(|part| part.iter().copied()).collect();
    self.parts.clear();
    Some(Assembled { kind: part.kind, key: self.key, data })
  }

  /// How many frames were given up since this was last asked.
  pub const fn take_lost(&mut self) -> u64 {
    let lost = self.lost;
    self.lost = 0;
    lost
  }
}

/// Decodes frames of whichever codec they come in.
#[derive(Default)]
pub struct Decoder {
  inner: Option<(u8, vpx_rs::Decoder)>,
}

impl Decoder {
  /// The picture a frame holds, when it shows one.
  pub fn decode(&mut self, frame: &Assembled) -> Result<Option<Picture>> {
    if self.inner.as_ref().is_none_or(|(kind, _)| *kind != frame.kind) {
      let codec = if frame.kind == VP8 {
        vpx_rs::dec::CodecId::VP8
      } else {
        vpx_rs::dec::CodecId::VP9
      };
      self.inner = Some((frame.kind, vpx_rs::Decoder::new(vpx_rs::DecoderConfig::new(codec, 1280, 720))?));
    }
    let (_, decoder) = self.inner.as_mut().context("no decoder")?;
    let mut last = None;
    for image in decoder.decode(&frame.data)? {
      last = Some(bgra(&image)?);
    }
    Ok(last)
  }
}

/// A decoded image as BGRA, by the BT.601 limited-range matrix video is sent in.
fn bgra(image: &vpx_rs::DecodedImage) -> Result<Picture> {
  let vpx_rs::DecodedImageData::Data8b(data) = image.data() else {
    bail!("not an 8-bit picture");
  };
  let (width, height) = (data.width(), data.height());
  if width == 0 || height == 0 || width > SIDE || height > SIDE {
    bail!("a picture of no size the call draws");
  }
  let planes = data.planes();
  let vpx_rs::image::UVImagePlanes::Separate(chroma) = &planes.uv else {
    bail!("not a planar picture");
  };
  let (y_stride, u_stride, v_stride) = (planes.y_stride(), chroma.u_stride(), chroma.v_stride());
  let half = height.div_ceil(2);
  if planes.y.len() < y_stride * height || chroma.u.len() < u_stride * half || chroma.v.len() < v_stride * half {
    bail!("a picture shorter than its size");
  }
  let mut out = vec![255_u8; width * height * 4];
  for (row, line) in out.chunks_exact_mut(width * 4).enumerate() {
    let luma = &planes.y[row * y_stride..];
    let (us, vs) = (&chroma.u[row / 2 * u_stride..], &chroma.v[row / 2 * v_stride..]);
    for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
      let y = 298 * (i32::from(luma[column]) - 16);
      let (u, v) = (i32::from(us[column / 2]) - 128, i32::from(vs[column / 2]) - 128);
      pixel[0] = ((y + 516 * u + 128) >> 8).clamp(0, 255) as u8;
      pixel[1] = ((y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
      pixel[2] = ((y + 409 * v + 128) >> 8).clamp(0, 255) as u8;
    }
  }
  Ok(Picture {
    device: String::new(),
    width: width as u32,
    height: height as u32,
    bgra: out,
  })
}

/// Encodes a screen as VP8, tuned for screen content, in real time.
pub struct Encoder {
  inner: vpx_rs::Encoder<u8>,
  size: (u32, u32),
}

impl Encoder {
  /// An encoder for pictures of one size: a screen at 2.5 Mbit/s, tuned for text and flat color, or a camera at
  /// 1.2 Mbit/s.
  pub fn new(width: u32, height: u32, screen: bool) -> Result<Self> {
    let (one, thousand) = (NonZero::new(1_u32).context("one")?, NonZero::new(1000_u32).context("thousand")?);
    let mut config = vpx_rs::EncoderConfig::<u8>::new(
      vpx_rs::enc::CodecId::VP8,
      width,
      height,
      // Times are in milliseconds.
      vpx_rs::Timebase { num: one, den: thousand },
      vpx_rs::RateControl::ConstantBitRate(if screen { 2500 } else { 1200 }),
    )?;
    config.lag_in_frames = 0;
    config.threads = 4;
    let mut inner = vpx_rs::Encoder::new(config)?;
    inner.codec_control_set(EncoderControlSet::CpuUsed(8))?;
    if screen {
      inner.codec_control_set(EncoderControlSet::Vp8ScreenContentMode(Vp8ScreenContentMode::On))?;
    }
    Ok(Self { inner, size: (width, height) })
  }

  /// The size this encoder was made for.
  pub const fn size(&self) -> (u32, u32) {
    self.size
  }

  /// One screen as frames to send. `at` and `lasting` are in milliseconds; `key` asks for a picture that needs
  /// no earlier one.
  pub fn encode(&mut self, screen: &Screen, at: i64, lasting: u64, key: bool) -> Result<Vec<Vec<u8>>> {
    let image = vpx_rs::YUVImageData::<u8>::from_raw_data(
      vpx_rs::ImageFormat::I420,
      screen.width as usize,
      screen.height as usize,
      &screen.i420,
    )?;
    let flags = if key {
      vpx_rs::EncoderFrameFlags::FORCE_KF
    } else {
      vpx_rs::EncoderFrameFlags::empty()
    };
    let packets = self
      .inner
      .encode(at, lasting.max(1), image, vpx_rs::EncodingDeadline::Realtime, flags)?;
    Ok(
      packets
        .filter_map(|packet| match packet {
          vpx_rs::Packet::CompressedFrame(frame) => Some(frame.data),
          _ => None,
        })
        .collect(),
    )
  }
}

#[cfg(test)]
mod tests {
  use bytes::Bytes;
  use rtc::rtp::codec::vp8::Vp8Payloader;
  use rtc::rtp::packetizer::Payloader as _;

  use super::{Assembler, Decoder, Encoder, Part, Screen, VP8};

  fn screen(width: u32, height: u32, shade: u8) -> Screen {
    let size = (width * height) as usize;
    let mut i420 = vec![shade; size];
    i420.extend(vec![128_u8; size / 2]);
    Screen { width, height, i420 }
  }

  /// A frame cut into small packets, as it is sent.
  fn packets(frame: &[u8]) -> Vec<Bytes> {
    Vp8Payloader::default().payload(16, &Bytes::copy_from_slice(frame)).unwrap()
  }

  #[test]
  fn a_screen_survives_the_trip() {
    let mut encoder = Encoder::new(320, 240, true).unwrap();
    let mut assembler = Assembler::default();
    let mut decoder = Decoder::default();
    let frames = encoder.encode(&screen(320, 240, 200), 0, 100, true).unwrap();
    let frame = frames.first().unwrap();
    let parts = packets(frame);
    assert!(parts.len() > 1);
    let mut whole = None;
    // The packets come in swapped pairs.
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.as_chunks_mut::<2>().0.iter_mut().for_each(|pair| pair.swap(0, 1));
    for index in order {
      let part = Part {
        sequence: 65530_u16.wrapping_add(u16::try_from(index).unwrap()),
        timestamp: 9000,
        marker: index == parts.len() - 1,
        kind: VP8,
        payload: &parts[index],
      };
      if let Some(frame) = assembler.push(&part) {
        whole = Some(frame);
      }
    }
    let whole = whole.unwrap();
    assert!(whole.key);
    assert_eq!(&whole.data, frame);
    let picture = decoder.decode(&whole).unwrap().unwrap();
    assert_eq!((picture.width, picture.height), (320, 240));
    // A flat grey of luma 200 comes back as that grey: (200 − 16) × 298 / 256 = 214.
    let pixel = &picture.bgra[..4];
    assert!(pixel[..3].iter().all(|value| value.abs_diff(214) <= 3) && pixel[3] == 255);
  }

  #[test]
  fn a_frame_with_a_packet_missing_is_lost() {
    let mut encoder = Encoder::new(320, 240, true).unwrap();
    let mut assembler = Assembler::default();
    let first = packets(encoder.encode(&screen(320, 240, 90), 0, 100, true).unwrap().first().unwrap());
    for (index, payload) in first.iter().enumerate().skip(1) {
      let part = Part {
        sequence: u16::try_from(index).unwrap(),
        timestamp: 1,
        marker: index == first.len() - 1,
        kind: VP8,
        payload,
      };
      assert!(assembler.push(&part).is_none());
    }
    let second = packets(encoder.encode(&screen(320, 240, 91), 100, 100, false).unwrap().first().unwrap());
    let mut got = None;
    for (index, payload) in second.iter().enumerate() {
      let part = Part {
        sequence: 100 + u16::try_from(index).unwrap(),
        timestamp: 2,
        marker: index == second.len() - 1,
        kind: VP8,
        payload,
      };
      got = assembler.push(&part).or(got);
    }
    assert_eq!(assembler.take_lost(), 1);
    assert!(got.is_some_and(|frame| !frame.key));
  }
}
