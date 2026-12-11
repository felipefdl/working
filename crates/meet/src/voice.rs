//! Voices: the microphone out as Opus, and the call in through a small jitter buffer.
//!
//! Everything is 48 kHz mono in 20 ms frames of [`FRAME`] samples. Meet sends each speaker on one of a few
//! streams, as Opus or as RED (RFC 2198: older frames before the new one).
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::cast_precision_loss,
  reason = "sample and level arithmetic"
)]

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use anyhow::Result;
use bytes::Bytes;

/// Samples in a frame: 20 ms at 48 kHz.
pub const FRAME: usize = 960;
/// One frame of sound.
pub type Frame = Vec<f32>;

/// The payload type Meet sends RED under.
const RED: u8 = 63;
/// A stream starts once it holds this many packets, or its first has waited [`START_WAIT`].
const START_DEPTH: usize = 3;
const START_WAIT: Duration = Duration::from_millis(60);
/// A stream that holds more than this many packets skips ahead, keeping [`KEPT`].
const BEHIND: usize = 12;
const KEPT: usize = 4;
/// After this many turns with no packet and none waiting, a stream is quiet until its next one.
const QUIET_AFTER: u32 = 3;
/// After this many turns with no packet while later ones wait, the stream goes on from the oldest it holds.
const LOST_AFTER: u32 = 5;

/// The microphone's encoder: full-band Opus for speech, with error correction for a lossy path.
pub struct Encoder {
  opus: opus::Encoder,
  packet: Vec<u8>,
}

impl Encoder {
  /// An encoder at 64 kbit/s.
  pub fn new() -> Result<Self> {
    let mut opus = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip)?;
    opus.set_bitrate(opus::Bitrate::Bits(64_000))?;
    opus.set_inband_fec(true)?;
    opus.set_packet_loss_perc(10)?;
    Ok(Self { opus, packet: vec![0; 1500] })
  }

  /// One frame as a packet's payload, and its loudness.
  pub fn encode(&mut self, frame: &[f32]) -> Result<(Bytes, Level)> {
    let size = self.opus.encode_float(frame, &mut self.packet)?;
    Ok((
      Bytes::copy_from_slice(self.packet.get(..size).unwrap_or_default()),
      Level::of(frame),
    ))
  }
}

/// How loud a frame is, as the RTP extension says it: decibels below full scale, 0 (loudest) to 127.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level(pub u8);

impl Level {
  /// The loudness of `frame`.
  pub fn of(frame: &[f32]) -> Self {
    let power = frame.iter().map(|sample| sample * sample).sum::<f32>() / frame.len().max(1) as f32;
    Self((-10.0 * power.max(1e-13).log10()).round().clamp(0.0, 127.0) as u8)
  }

  /// Loud enough to be someone speaking.
  pub const fn speech(self) -> bool {
    self.0 < 50
  }
}

/// The newest frame of a RED payload: what comes after the block headers and the older blocks.
pub fn red_primary(payload: &Bytes) -> Option<Bytes> {
  let (mut at, mut skip) = (0, 0);
  while *payload.get(at)? & 0x80 != 0 {
    skip += (usize::from(*payload.get(at + 2)? & 0x03) << 8) | usize::from(*payload.get(at + 3)?);
    at += 4;
  }
  let start = at + 1 + skip;
  (start <= payload.len()).then(|| payload.slice(start..))
}

/// One stream being played: its packets by sequence number, waiting for their turn.
struct Stream {
  decoder: opus::Decoder,
  waiting: HashMap<u16, Bytes>,
  /// The sequence number whose turn is next.
  next: u16,
  started: bool,
  since: Instant,
  /// Turns in a row with no packet.
  missed: u32,
}

/// What a player has done, for the log.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
  /// Packets decoded in their turn.
  pub played: u64,
  /// Missing packets rebuilt from the next one's error correction.
  pub rebuilt: u64,
  /// Missing packets the decoder guessed.
  pub guessed: u64,
  /// Packets dropped to catch up.
  pub skipped: u64,
  /// Packets that came after their turn.
  pub late: u64,
}

/// Plays the call: every 20 ms [`Player::turn`] decodes the next packet of each stream and mixes them. A stream
/// starts once it holds 60 ms; a packet that misses its turn is rebuilt from the next one's error correction or
/// guessed by the decoder; a stream that falls a quarter second behind skips ahead.
#[derive(Default)]
pub struct Player {
  streams: BTreeMap<u32, Stream>,
  /// What was done so far.
  pub counts: Counts,
}

impl Player {
  /// Takes a voice packet: its stream, sequence number, payload type, and payload.
  pub fn push(&mut self, ssrc: u32, sequence: u16, kind: u8, payload: &Bytes) -> Result<()> {
    let payload = if kind == RED {
      red_primary(payload)
    } else {
      Some(payload.clone())
    };
    let Some(payload) = payload.filter(|payload| !payload.is_empty()) else {
      return Ok(());
    };
    let stream = match self.streams.entry(ssrc) {
      std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
      std::collections::btree_map::Entry::Vacant(entry) => entry.insert(Stream {
        decoder: opus::Decoder::new(48000, opus::Channels::Mono)?,
        waiting: HashMap::new(),
        next: sequence,
        started: false,
        since: Instant::now(),
        missed: 0,
      }),
    };
    let behind = sequence.wrapping_sub(stream.next).cast_signed() < 0;
    if stream.started {
      if behind {
        self.counts.late += 1;
        return Ok(());
      }
    } else if stream.waiting.is_empty() {
      stream.next = sequence;
      stream.since = Instant::now();
    } else if behind {
      stream.next = sequence;
    }
    stream.waiting.insert(sequence, payload);
    Ok(())
  }

  /// The next 20 ms of the call, or `None` while nobody is heard.
  pub fn turn(&mut self) -> Option<Frame> {
    let mut mix = vec![0.0_f32; FRAME];
    let mut any = false;
    for stream in self.streams.values_mut() {
      if let Some(decoded) = stream.turn(&mut self.counts) {
        for (out, sample) in mix.iter_mut().zip(decoded) {
          *out += sample;
        }
        any = true;
      }
    }
    any.then(|| {
      for sample in &mut mix {
        *sample = sample.clamp(-1.0, 1.0);
      }
      mix
    })
  }
}

impl Stream {
  /// This stream's next frame, when it has one.
  fn turn(&mut self, counts: &mut Counts) -> Option<Frame> {
    if !self.started {
      if self.waiting.len() < START_DEPTH && (self.waiting.is_empty() || self.since.elapsed() < START_WAIT) {
        return None;
      }
      self.started = true;
      self.missed = 0;
    }
    if self.waiting.len() > BEHIND || (self.missed >= LOST_AFTER && !self.waiting.is_empty()) {
      while self.waiting.len() > KEPT || !self.waiting.contains_key(&self.next) {
        if self.waiting.remove(&self.next).is_some() {
          counts.skipped += 1;
        }
        self.next = self.next.wrapping_add(1);
      }
    }
    // A packet may hold up to 120 ms; a rebuilt or guessed frame is asked for as 20 ms.
    let mut pcm = vec![0.0_f32; FRAME * 6];
    let decoded = if let Some(data) = self.waiting.remove(&self.next) {
      self.missed = 0;
      counts.played += 1;
      self.decoder.decode_float(&data, &mut pcm, false)
    } else if self.waiting.is_empty() && self.missed >= QUIET_AFTER {
      self.started = false;
      return None;
    } else {
      self.missed += 1;
      let one = pcm.get_mut(..FRAME)?;
      if let Some(after) = self.waiting.get(&self.next.wrapping_add(1)) {
        counts.rebuilt += 1;
        self.decoder.decode_float(after, one, true)
      } else {
        counts.guessed += 1;
        self.decoder.decode_float(&[], one, false)
      }
    };
    self.next = self.next.wrapping_add(1);
    let size = decoded.ok()?.min(FRAME);
    pcm.truncate(size);
    Some(pcm)
  }
}

#[cfg(test)]
mod tests {
  use bytes::Bytes;

  use super::{Encoder, FRAME, Level, Player, red_primary};

  fn tone(frames: usize) -> Vec<Vec<f32>> {
    (0..frames)
      .map(|frame| {
        (0..FRAME)
          .map(|at| (((frame * FRAME + at) as f32) * 0.06).sin() * 0.5)
          .collect()
      })
      .collect()
  }

  #[test]
  fn loudness_is_decibels_below_full_scale() {
    assert_eq!(Level::of(&[1.0; FRAME]), Level(0));
    assert_eq!(Level::of(&[0.0; FRAME]), Level(127));
    assert_eq!(Level::of(&[0.1; FRAME]), Level(20));
    assert!(Level(20).speech() && !Level(70).speech());
  }

  #[test]
  fn red_gives_its_newest_frame() {
    // One older block of 2 bytes (payload type 111, 14-bit offset, 10-bit length), then the primary's header.
    let payload = Bytes::from_static(&[0x80 | 0x6f, 0x00, 0x00, 0x02, 111, 0xaa, 0xbb, 0x01, 0x02, 0x03]);
    assert_eq!(red_primary(&payload).as_deref(), Some(&[0x01, 0x02, 0x03][..]));
    // No older block: only the primary's header.
    assert_eq!(red_primary(&Bytes::from_static(&[111, 0x09])).as_deref(), Some(&[0x09][..]));
    assert!(red_primary(&Bytes::from_static(&[0x80 | 0x6f, 0x00])).is_none());
  }

  #[test]
  fn packets_play_in_order_and_a_gap_is_filled() {
    let mut encoder = Encoder::new().unwrap();
    let mut player = Player::default();
    let frames = tone(12);
    for (index, frame) in frames.iter().enumerate() {
      // The fifth packet is lost; the seventh and eighth come swapped.
      let sequence = match index {
        4 => continue,
        6 => 7,
        7 => 6,
        other => other,
      };
      let (payload, _) = encoder.encode(frames.get(sequence).unwrap_or(frame)).unwrap();
      player.push(1, 1000 + u16::try_from(sequence).unwrap(), 111, &payload).unwrap();
    }
    let mut heard = 0;
    while let Some(frame) = player.turn() {
      assert_eq!(frame.len(), FRAME);
      heard += 1;
    }
    // Every turn from the first packet to the last gave a frame, then three more guessed before the quiet.
    assert_eq!(heard, 15);
    assert_eq!(player.counts.played, 11);
    assert_eq!(player.counts.rebuilt + player.counts.guessed, 4);
    assert_eq!(player.counts.late, 0);
  }

  #[test]
  fn a_packet_after_its_turn_is_late() {
    let mut encoder = Encoder::new().unwrap();
    let mut player = Player::default();
    let frames = tone(5);
    for (index, frame) in frames.iter().enumerate().skip(1) {
      let (payload, _) = encoder.encode(frame).unwrap();
      player.push(9, u16::try_from(index).unwrap(), 111, &payload).unwrap();
    }
    assert!(player.turn().is_some());
    let (payload, _) = encoder.encode(frames.first().unwrap()).unwrap();
    player.push(9, 0, 111, &payload).unwrap();
    assert_eq!(player.counts.late, 1);
  }
}
