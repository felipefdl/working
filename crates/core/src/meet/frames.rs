//! What a call's data channels carry, as Meet's page writes and reads it.
//!
//! - `media-director`: the client says once what picture sizes it takes.
//! - `media-session`: Meet sends numbered updates and the client acknowledges each.
//! - `dcrpc`: the client opens it twice, announces the streams it sends, changes them (muting), and asks for the
//!   pictures of others. Meet answers each frame under its sequence number.
//! - `meet_messages`: the call's chat, one request a message.
//! - `collections`: Meet tells of everything that changes in the call. Its frames are gzip with nothing around
//!   them; a frame of the other channels is `{1: message}` or `{2: gzip(message)}`.

use std::io::{Read as _, Write as _};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use super::wire::{self, Fields, Value, bytes, float, varint};

const GZIP: [u8; 2] = [0x1f, 0x8b];

/// Who speaks on `dcrpc`: the client as the page describes itself, in every frame.
pub struct Identity(Vec<u8>);

impl Identity {
  /// The identity of one device of the page whose id is `debug_id`.
  pub fn new(debug_id: &str) -> Self {
    let instance = format!("boq_hlane{:08X}", rand::random::<u32>());
    Self::for_device(debug_id, &instance, crate::language::tag())
  }

  fn for_device(debug_id: &str, instance: &str, locale: &str) -> Self {
    Self(
      [
        bytes(1, &varint(1, 53)),
        bytes(2, &[bytes(1, instance.as_bytes()), bytes(4, debug_id.as_bytes())].concat()),
        bytes(4, locale.as_bytes()),
        // The same client the `x-goog-meeting-rtcclient` header names.
        bytes(
          7,
          &[
            varint(1, 1),
            varint(2, 426),
            varint(3, 1),
            varint(4, 1),
            varint(5, 8),
            varint(7, 1),
          ]
          .concat(),
        ),
      ]
      .concat(),
    )
  }
}

/// `media-director`'s first frame: the picture sizes the client takes, 1280×720 and 1920×1080, as the page sends.
pub fn director_config() -> Vec<u8> {
  let size = |width, height| [varint(1, width), varint(2, height)].concat();
  let sizes = [bytes(1, &size(1280, 720)), bytes(3, &size(1920, 1080))].concat();
  bytes(1, &bytes(1, &[varint(1, 1), bytes(2, &sizes)].concat()))
}

/// The acknowledgement of `media-session`'s update `version`.
pub fn acknowledge(version: u64) -> Vec<u8> {
  bytes(1, &bytes(1, &[varint(2, version), varint(3, 1)].concat()))
}

/// A `dcrpc` opening frame. The page opens the channel twice, as `kind` 2 and then 1; the answer to kind 1 lists
/// the streams of the other devices.
pub fn open(sequence: u64, kind: u64, session: &str, who: &Identity) -> Vec<u8> {
  let open = [bytes(1, &who.0), varint(2, kind), bytes(3, session.as_bytes()), bytes(5, &[])].concat();
  bytes(1, &[varint(1, sequence), bytes(3, &open)].concat())
}

fn zipped(message: &[u8]) -> Vec<u8> {
  let mut zip = GzEncoder::new(Vec::new(), Compression::default());
  let written = zip.write_all(message);
  match (written, zip.finish()) {
    (Ok(()), Ok(zipped)) => bytes(2, &zipped),
    _ => bytes(1, message),
  }
}

/// One stream this device sends, as `dcrpc` names it.
#[derive(Clone, Copy)]
pub struct Sent<'a> {
  /// The media session's id.
  pub session: &'a str,
  /// What `CreateMeetingDevice` answered in its `x-goog-meeting-debugid` header.
  pub key: &'a str,
  /// A picture, not a voice.
  pub video: bool,
}

impl Sent<'_> {
  fn head(&self) -> Vec<u8> {
    [
      varint(1, 2),
      varint(2, if self.video { 2 } else { 1 }),
      bytes(3, self.session.as_bytes()),
      bytes(4, if self.video { b"video" } else { b"audio" }),
      bytes(5, self.key.as_bytes()),
    ]
    .concat()
  }
}

/// The frame that announces a stream this device sends, off until `set_off` turns it on. A picture names a
/// second stream for its retransmissions, `ssrc + 1`, which Meet refuses the announcement without.
pub fn announce(sequence: u64, who: &Identity, stream: Sent<'_>, ssrc: u32) -> Vec<u8> {
  let mut streams = varint(1, u64::from(ssrc));
  if stream.video {
    let again = u64::from(ssrc.wrapping_add(1));
    streams.extend(varint(1, again));
    streams.extend(bytes(
      2,
      &[bytes(1, b"FID"), varint(2, u64::from(ssrc)), varint(2, again)].concat(),
    ));
  }
  streams.extend(bytes(4, if stream.video { b"1" } else { b"0" }));
  let mut source = stream.head();
  source.extend(bytes(8, &streams));
  source.extend(bytes(10, &varint(1, 1)));
  if stream.video {
    source.extend(varint(11, 0));
  }
  source.extend(
    [
      bytes(14, &varint(1, 0)),
      bytes(15, &varint(1, 0)),
      varint(18, 0),
      bytes(20, &[]),
    ]
    .concat(),
  );
  if stream.video {
    source.extend(varint(22, 0));
  }
  let body = [bytes(1, &who.0), bytes(3, &[]), bytes(4, &source)].concat();
  zipped(&[varint(1, sequence), bytes(4, &body)].concat())
}

/// The frame that turns a stream this device sends off (muted) or on.
pub fn set_off(sequence: u64, who: &Identity, stream: Sent<'_>, off: bool) -> Vec<u8> {
  let mut source = stream.head();
  source.extend(bytes(10, &varint(1, u64::from(off))));
  let body = [bytes(1, &who.0), bytes(3, &[]), bytes(4, &source)].concat();
  zipped(&[varint(1, sequence), bytes(2, &body)].concat())
}

/// The frame that asks for someone's picture, at a size in pixels.
pub fn watch(sequence: u64, who: &Identity, stream: Sent<'_>, picture: &Stream, size: (u32, u32)) -> Vec<u8> {
  let mut streams = varint(1, u64::from(picture.ssrc));
  if picture.again != 0 {
    streams.extend(varint(1, u64::from(picture.again)));
    streams.extend(bytes(
      2,
      &[
        bytes(1, b"FID"),
        varint(2, u64::from(picture.ssrc)),
        varint(2, u64::from(picture.again)),
      ]
      .concat(),
    ));
  }
  let wanted = [
    varint(1, u64::from(size.0)),
    varint(2, u64::from(size.1)),
    bytes(3, &float(1, 1.0)),
  ]
  .concat();
  let source = [
    varint(1, 1),
    varint(2, 2),
    bytes(3, stream.session.as_bytes()),
    bytes(4, picture.ssrc.to_string().as_bytes()),
    bytes(5, stream.key.as_bytes()),
    bytes(6, picture.device.as_bytes()),
    bytes(8, &streams),
    bytes(9, &[varint(2, 1), bytes(8, &wanted)].concat()),
  ]
  .concat();
  let body = [bytes(1, &who.0), bytes(3, &[]), bytes(4, &source)].concat();
  bytes(1, &[varint(1, sequence), bytes(2, &body)].concat())
}

/// A chat message for `meet_messages`. `id` is the client's own number for it, which Meet hands back.
pub fn chat(sequence: u64, id: u64, text: &str) -> Vec<u8> {
  let message = [varint(3, id), bytes(5, &bytes(1, text.as_bytes())), varint(6, 1)].concat();
  let request = [varint(1, sequence), bytes(3, &bytes(1, &bytes(2, &message)))].concat();
  bytes(1, &bytes(1, &request))
}

/// The largest message a frame is unpacked to: far above what a meeting's whole state takes.
const UNZIPPED: u64 = 16 << 20;

fn unzip(zipped: &[u8]) -> Option<Vec<u8>> {
  let mut out = Vec::new();
  let read = GzDecoder::new(zipped).take(UNZIPPED).read_to_end(&mut out).ok()?;
  // A frame that reaches the limit is not read in part.
  (u64::try_from(read).ok()? < UNZIPPED).then_some(out)
}

/// The message a frame carries: `collections` frames are gzip as they come, the other channels wrap theirs in
/// `{2: gzip}` when it is large.
pub fn unwrap(frame: &[u8]) -> Vec<u8> {
  if frame.starts_with(&GZIP) {
    return unzip(frame).unwrap_or_default();
  }
  if let Some([(2, Value::Bytes(inner))]) = wire::parse(frame).as_deref()
    && inner.starts_with(&GZIP)
    && let Some(message) = unzip(inner)
  {
    return message;
  }
  frame.to_vec()
}

/// The version of a `media-session` update, `{2: {2: version, …}}`, to acknowledge.
pub fn update_version(message: &[u8]) -> Option<u64> {
  let update = wire::message(&wire::parse(message)?, 2)?;
  update.iter().find_map(|(number, value)| match value {
    Value::Varint(version) if *number == 2 => Some(*version),
    _ => None,
  })
}

/// A stream another device sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
  /// A picture (a camera or a shared screen), not a voice.
  pub video: bool,
  /// The stream's SSRC, which its packets carry.
  pub ssrc: u32,
  /// The SSRC of a picture's retransmissions, 0 when it has none.
  pub again: u32,
  /// `spaces/<id>/devices/<n>`.
  pub device: String,
  /// Turned off: a muted microphone, a camera that is off.
  pub off: bool,
}

/// A device's states in a meeting, as Meet numbers them: in it, asking to be let in, refused, and gone.
pub(super) const JOINED: u64 = 1;
const WAITING: u64 = 3;
pub(super) const DENIED: u64 = 4;
pub(super) const LEFT: u64 = 6;

/// The states of a session of Gemini's notes or of the transcript, as Meet numbers them: asked for, under way,
/// and over.
pub(super) const NOTES_STARTING: u64 = 1;
const NOTES_ON: u64 = 2;
pub(super) const NOTES_OVER: u64 = 3;

/// One thing a call told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
  /// A device joined, left, or changed.
  Device {
    /// `spaces/<id>/devices/<n>`.
    name: String,
    /// The person's name.
    person: String,
    /// The address of the person's picture.
    picture: String,
    /// In the call, rather than gone.
    here: bool,
    /// Asking to be let in: someone in the call admits or denies them.
    waiting: bool,
    /// The second device a person's shared screen is.
    presentation: bool,
  },
  /// A stream started or changed.
  Stream(Stream),
  /// The stream with this SSRC ended.
  StreamEnded(u32),
  /// A hand went up.
  HandRaised {
    /// `spaces/<id>/handRaises/<n>`.
    name: String,
    /// The device whose hand it is.
    device: String,
  },
  /// The hand with this name went down.
  HandLowered(String),
  /// A chat message.
  Message {
    /// `spaces/<id>/messages/<n>`.
    name: String,
    /// The device that wrote it.
    device: String,
    /// The writer's name.
    person: String,
    /// What it says.
    text: String,
    /// When it was written, in seconds since 1970.
    seconds: u64,
  },
  /// Gemini began to take notes of the meeting, or stopped.
  Notes {
    /// `spaces/<id>/smartNotes/<uuid>`.
    name: String,
    /// Notes are asked for or being taken, rather than over.
    on: bool,
  },
  /// The meeting began to be transcribed, or stopped.
  Transcript {
    /// `spaces/<id>/transcriptions/<uuid>`.
    name: String,
    /// The transcript is asked for or being written, rather than over.
    on: bool,
  },
}

/// Everything a message tells of the call, wherever in it: Meet nests the same shapes in the answer to the first
/// sync, in `dcrpc` answers, and in `collections` frames.
pub fn changes(message: &[u8]) -> Vec<Change> {
  let mut found = Vec::new();
  let Some(fields) = wire::parse(message) else {
    return found;
  };
  // `{1: {2: {3: {3: {3: ssrc}}, 13: {12: {3: hand}}}}}`: what ended, which has no shape of its own.
  if let Some(lists) = wire::message(&fields, 1).and_then(|push| wire::message(&push, 2)) {
    for ended in wire::message(&lists, 3).map_or_default(|streams| wire::messages(&streams, 3)) {
      if let Ok(ssrc) = u32::try_from(wire::number(&ended, 3)) {
        found.push(Change::StreamEnded(ssrc));
      }
    }
    for hand in wire::message(&lists, 13).map_or_default(|call| wire::messages(&call, 12)) {
      if let Some(name) = wire::text(&hand, 3).filter(|name| name.contains("/handRaises/")) {
        found.push(Change::HandLowered(name));
      }
    }
  }
  scan(&fields, 0, &mut found);
  found
}

/// How deep `scan` looks: the shapes sit at most seven messages down.
const DEPTH: usize = 10;

fn scan(fields: &Fields, depth: usize, found: &mut Vec<Change>) {
  if let Some(change) = shape(fields) {
    found.push(change);
    return;
  }
  if depth >= DEPTH {
    return;
  }
  for (_, value) in fields {
    if let Value::Bytes(inner) = value
      && let Some(inner) = wire::parse(inner)
    {
      scan(&inner, depth + 1, found);
    }
  }
}

/// The change a message is, told by the resource name in its first field or, for a stream, by its fields.
fn shape(fields: &Fields) -> Option<Change> {
  let name = wire::text(fields, 1).filter(|name| name.starts_with("spaces/"));
  if let Some(name) = name {
    if name.contains("/devices/") && wire::number(fields, 4) != 0 {
      return Some(Change::Device {
        person: wire::text(fields, 2).unwrap_or_default(),
        picture: wire::text(fields, 3).unwrap_or_default(),
        here: wire::number(fields, 4) == JOINED,
        waiting: wire::number(fields, 4) == WAITING,
        presentation: wire::number(fields, 25) == 2,
        name,
      });
    }
    if name.contains("/handRaises/") {
      return Some(Change::HandRaised { device: wire::text(fields, 4)?, name });
    }
    if name.contains("/messages/") {
      let sender = wire::message(fields, 8).unwrap_or_default();
      return Some(Change::Message {
        device: wire::text(fields, 2)?,
        person: wire::text(&sender, 1).unwrap_or_default(),
        text: wire::text(&wire::message(fields, 5)?, 1)?,
        seconds: wire::message(fields, 4).map_or(0, |time| wire::number(&time, 1)),
        name,
      });
    }
    if name.contains("/smartNotes/") {
      let state = wire::number(&wire::message(fields, 2)?, 1);
      return Some(Change::Notes {
        on: matches!(state, NOTES_STARTING | NOTES_ON),
        name,
      });
    }
    if name.contains("/transcriptions/") {
      let state = wire::number(&wire::message(fields, 2)?, 1);
      return Some(Change::Transcript {
        on: matches!(state, NOTES_STARTING | NOTES_ON),
        name,
      });
    }
    return None;
  }
  // A stream of another device: `1: 1`, its kind in `2`, its device in `6`, its SSRCs in `8`.
  let device = wire::text(fields, 6).filter(|device| device.starts_with("spaces/"))?;
  let kind = wire::number(fields, 2);
  if wire::number(fields, 1) != 1 || !(1..=2).contains(&kind) {
    return None;
  }
  let streams = wire::message(fields, 8)?;
  let mut ssrcs = streams.iter().filter_map(|(number, value)| match value {
    Value::Varint(ssrc) if *number == 1 => u32::try_from(*ssrc).ok(),
    _ => None,
  });
  Some(Change::Stream(Stream {
    video: kind == 2,
    ssrc: ssrcs.next()?,
    again: ssrcs.next().unwrap_or(0),
    device,
    off: wire::message(fields, 10).is_some_and(|state| wire::number(&state, 1) == 1),
  }))
}

#[cfg(test)]
mod tests {
  use super::super::wire::{bytes, varint};
  use super::{
    Change, Identity, Sent, Stream, announce, changes, chat, director_config, set_off, unwrap, update_version, watch,
  };

  const DEVICE: &str = "spaces/abcdefghijkl/devices/7";

  fn pushed(list: u32, kind: u32, item: &[u8]) -> Vec<u8> {
    bytes(1, &bytes(2, &bytes(list, &bytes(kind, item))))
  }

  #[test]
  fn the_director_frame_is_the_pages() {
    let page = [
      0x0a, 0x16, 0x0a, 0x14, 0x08, 0x01, 0x12, 0x10, 0x0a, 0x06, 0x08, 0x80, 0x0a, 0x10, 0xd0, 0x05, 0x1a, 0x06, 0x08,
      0x80, 0x0f, 0x10, 0xb8, 0x08,
    ];
    assert_eq!(director_config(), page);
  }

  #[test]
  fn a_stream_another_device_sends() {
    let stream = [
      varint(1, 1),
      varint(2, 2),
      bytes(4, b"1755113953"),
      bytes(6, DEVICE.as_bytes()),
      bytes(8, &[varint(1, 1_755_113_953), varint(1, 1_755_113_954)].concat()),
      bytes(10, &varint(1, 0)),
    ]
    .concat();
    let frame = pushed(3, 2, &stream);
    assert_eq!(
      changes(&frame),
      [Change::Stream(Stream {
        video: true,
        ssrc: 1_755_113_953,
        again: 1_755_113_954,
        device: DEVICE.into(),
        off: false,
      })]
    );
    let ended = pushed(3, 3, &[varint(3, 1_755_113_953), varint(4, 1)].concat());
    assert_eq!(changes(&ended), [Change::StreamEnded(1_755_113_953)]);
  }

  #[test]
  fn this_devices_own_streams_are_not_anothers() {
    let own = [varint(1, 2), varint(2, 1), bytes(6, DEVICE.as_bytes()), bytes(8, &varint(1, 5))].concat();
    assert_eq!(changes(&pushed(3, 2, &own)), []);
  }

  #[test]
  fn people_hands_and_messages() {
    let device = [
      bytes(1, DEVICE.as_bytes()),
      bytes(2, b"Jordan Park"),
      bytes(3, b"https://example.com/p"),
      varint(4, 1),
      varint(25, 2),
    ]
    .concat();
    assert_eq!(
      changes(&pushed(13, 1, &bytes(2, &device))),
      [Change::Device {
        name: DEVICE.into(),
        person: "Jordan Park".into(),
        picture: "https://example.com/p".into(),
        here: true,
        waiting: false,
        presentation: true,
      }]
    );
    let hand = [bytes(1, b"spaces/abcdefghijkl/handRaises/7"), bytes(4, DEVICE.as_bytes())].concat();
    assert_eq!(
      changes(&pushed(13, 12, &bytes(2, &hand))),
      [Change::HandRaised {
        name: "spaces/abcdefghijkl/handRaises/7".into(),
        device: DEVICE.into(),
      }]
    );
    let lowered = pushed(13, 12, &bytes(3, b"spaces/abcdefghijkl/handRaises/7"));
    assert_eq!(
      changes(&lowered),
      [Change::HandLowered("spaces/abcdefghijkl/handRaises/7".into())]
    );
    let message = [
      bytes(1, b"spaces/abcdefghijkl/messages/9"),
      bytes(2, DEVICE.as_bytes()),
      bytes(4, &varint(1, 1_700_000_000)),
      bytes(5, &bytes(1, b"see you at ten")),
      bytes(8, &bytes(1, b"Riley Brooks")),
    ]
    .concat();
    assert_eq!(
      changes(&pushed(13, 4, &bytes(2, &message))),
      [Change::Message {
        name: "spaces/abcdefghijkl/messages/9".into(),
        device: DEVICE.into(),
        person: "Riley Brooks".into(),
        text: "see you at ten".into(),
        seconds: 1_700_000_000,
      }]
    );
    let notes = |state: u64| {
      let session = [
        bytes(1, b"spaces/abcdefghijkl/smartNotes/0a1b"),
        bytes(2, &[varint(1, state), bytes(3, DEVICE.as_bytes())].concat()),
        varint(3, 1),
      ]
      .concat();
      // As the answer to `UpdateMeetingSpace` holds it: the meeting, its call, the session.
      let space = [bytes(1, b"spaces/abcdefghijkl"), bytes(6, &bytes(29, &session))].concat();
      changes(&space)
    };
    for (state, on) in [(1, true), (2, true), (3, false)] {
      assert_eq!(
        notes(state),
        [Change::Notes {
          name: "spaces/abcdefghijkl/smartNotes/0a1b".into(),
          on,
        }]
      );
    }
    let transcript = [bytes(1, b"spaces/abcdefghijkl/transcriptions/0a1b"), bytes(2, &varint(1, 3))].concat();
    assert_eq!(
      changes(&bytes(6, &bytes(17, &transcript))),
      [Change::Transcript {
        name: "spaces/abcdefghijkl/transcriptions/0a1b".into(),
        on: false,
      }]
    );
  }

  #[test]
  fn opening_frame_carries_the_pages_language_in_its_identity() {
    for locale in ["en", "pt-BR"] {
      let who = Identity::for_device("boq_hlane_test", "boq_hlane00000000", locale);
      let frame = super::open(1, 2, "session", &who);
      let fields = super::wire::parse(&frame).expect("frame");
      let request = super::wire::message(&fields, 1).expect("request");
      let open = super::wire::message(&request, 3).expect("open");
      let identity = super::wire::message(&open, 1).expect("identity");
      assert_eq!(super::wire::text(&identity, 4).as_deref(), Some(locale));
    }
  }

  #[test]
  fn a_zipped_frame_unwraps_to_its_message() {
    let who = Identity::new("boq_hlane_test");
    let stream = Sent {
      session: "session",
      key: "key",
      video: false,
    };
    let frame = announce(3, &who, stream, 77);
    let message = unwrap(&frame);
    let fields = super::wire::parse(&message).unwrap_or_default();
    assert_eq!(super::wire::number(&fields, 1), 3);
    assert!(super::wire::message(&fields, 4).is_some());
    let muted = unwrap(&set_off(4, &who, stream, true));
    assert!(super::wire::message(&super::wire::parse(&muted).unwrap_or_default(), 2).is_some());
  }

  #[test]
  fn requests_have_the_pages_shape() {
    let who = Identity::new("boq_hlane_test");
    let stream = Sent {
      session: "session",
      key: "key",
      video: true,
    };
    let picture = Stream {
      video: true,
      ssrc: 10,
      again: 11,
      device: DEVICE.into(),
      off: false,
    };
    let asked = super::wire::parse(&watch(5, &who, stream, &picture, (1920, 1080))).unwrap_or_default();
    let request = super::wire::message(&asked, 1).unwrap_or_default();
    assert_eq!(super::wire::number(&request, 1), 5);
    let source = super::wire::message(&super::wire::message(&request, 2).unwrap_or_default(), 4).unwrap_or_default();
    assert_eq!(super::wire::text(&source, 4).as_deref(), Some("10"));
    assert_eq!(super::wire::text(&source, 6).as_deref(), Some(DEVICE));

    let said = super::wire::parse(&chat(1, 42, "hello")).unwrap_or_default();
    let request = super::wire::message(&super::wire::message(&said, 1).unwrap_or_default(), 1).unwrap_or_default();
    assert_eq!(super::wire::number(&request, 1), 1);
  }

  #[test]
  fn an_update_names_its_version() {
    let update = bytes(2, &[varint(2, 9), bytes(3, b"params")].concat());
    assert_eq!(update_version(&update), Some(9));
    assert_eq!(update_version(&bytes(1, b"x")), None);
  }
}
