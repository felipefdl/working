//! A Google Meet call without Meet's page: the calls its page makes, as the session.
//!
//! None of this is a documented API. It is what the page sends, read from recorded calls: protobuf with no
//! schema (`wire`), to `https://meet.google.com/$rpc/google.rtc.meetings.v1.…`, signed with `SAPISIDHASH` as the
//! page signs it, under a token of the meeting that every answer may replace.
//!
//! A [`Room`] is one device of the person in one meeting. Joining takes a WebRTC connection, which lives outside
//! this crate: its offer's fingerprint and ICE credentials go into [`Room::media_session`], Meet's side comes back
//! as a [`MediaSession`], and [`MediaSession::answer`] writes the session description the connection is given
//! (Meet's servers never see one). The data channels of the connection then carry [`frames`].

pub mod frames;
pub mod live;
mod sdp;
pub mod wire;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::browser::{self, Kind};
use crate::calendar::{apisids, jar};
use crate::http::{Landing, open_page, read_cookies};
use frames::{Change, Identity};
use wire::{bytes, varint};

const ORIGIN: &str = "https://meet.google.com";
const RPC: &str = "/$rpc/google.rtc.meetings.v1.";
/// The browser key of Meet's page, as public as the page.
const API_KEY: &str = "AIzaSyCG_6Rm6c7ucLr2NwAq33-vluCp2VfSkf0";
/// `{1: 1, 2: 426, 3: 1, 4: 1, 5: 8, 7: 1}`: what the page says its client is.
const RTC_CLIENT: &str = "CAEQqgMYASABKAg4AQ==";

/// A `CreateMediaSession` request as the page sent one, for a person's device and for the second device a shared
/// screen is, each with the fingerprint and ICE credentials of the connection it was recorded from. Those three
/// values are replaced by the caller's, which must be as long.
const TEMPLATE: &[u8] = include_bytes!("media_session.bin");
const TEMPLATE_SHARE: &[u8] = include_bytes!("media_session_share.bin");
const TEMPLATE_ICE: (&[u8], &[u8]) = (b"2v0O", b"gEseqBkXJVUdheDGADARvdup");
const TEMPLATE_SHARE_ICE: (&[u8], &[u8]) = (b"CkPI", b"gn+oVLvJrQ61VlgwfldcL9Fi");

/// What a device can do, as the page lists it when it creates one.
const CAPABILITIES: [u8; 28] = [
  3, 17, 2, 12, 20, 18, 4, 10, 5, 21, 22, 15, 16, 1, 6, 9, 28, 27, 23, 24, 26, 29, 30, 31, 36, 34, 33, 35,
];

/// The connection's side of a media session: what its offer says of itself.
pub struct Offer {
  /// The certificate's SHA-256 fingerprint, as the offer writes it (`AB:CD:…`).
  pub fingerprint: String,
  /// The ICE user name fragment: [`ice_credentials`] makes one of the length Meet's request needs.
  pub ufrag: String,
  /// The ICE password, from [`ice_credentials`] too.
  pub pwd: String,
}

/// ICE credentials of the lengths the recorded request has: the connection must be given these.
pub fn ice_credentials() -> (String, String) {
  const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
  let random = |length: usize| -> String {
    (0..length)
      .filter_map(|_| LETTERS.get(rand::random_range(0..LETTERS.len())).copied().map(char::from))
      .collect()
  };
  (random(TEMPLATE_ICE.0.len()), random(TEMPLATE_ICE.1.len()))
}

/// A data channel Meet expects the connection to have, with the stream id both sides agreed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
  /// Its label, such as `dcrpc`.
  pub label: String,
  /// Its SCTP stream id.
  pub stream: u16,
  /// Whether messages arrive in order.
  pub ordered: bool,
}

/// Meet's side of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSession {
  /// The session's id, without its `mediasessions/` prefix.
  pub id: String,
  fingerprint: String,
  ufrag: String,
  pwd: String,
  /// `(address, port, priority)` of the UDP candidates.
  candidates: Vec<(String, u64, u64)>,
  /// The data channels to open.
  pub channels: Vec<Channel>,
}

impl MediaSession {
  fn parse(answer: &[u8]) -> Result<Self> {
    let top = wire::parse(answer).context("the answer is not protobuf")?;
    let name = wire::text(&top, 1).context("no session name")?;
    let params = wire::message(&top, 2).context("no answer parameters")?;
    let dtls = wire::message(&params, 1)
      .and_then(|dtls| wire::message(&dtls, 1))
      .context("no fingerprint")?;
    let ice = wire::message(&params, 2).context("no ICE credentials")?;
    let candidates = wire::messages(&params, 3)
      .iter()
      .filter(|candidate| wire::number(candidate, 1) == 1)
      .filter_map(|candidate| {
        Some((
          wire::text(candidate, 2)?,
          wire::number(candidate, 3),
          wire::number(candidate, 4),
        ))
      })
      .collect();
    let channels = wire::messages(&params, 12)
      .iter()
      .filter_map(|channel| {
        Some(Channel {
          label: wire::text(channel, 1)?,
          stream: u16::try_from(wire::number(channel, 3)).ok()?,
          ordered: wire::number(channel, 2) == 1,
        })
      })
      .collect();
    Ok(Self {
      id: name.trim_start_matches("mediasessions/").to_string(),
      fingerprint: wire::text(&dtls, 2).context("no fingerprint value")?,
      ufrag: wire::text(&ice, 3).context("no ufrag")?,
      pwd: wire::text(&ice, 4).context("no pwd")?,
      candidates,
      channels,
    })
  }

  /// The session description to answer `offer` with: Meet's side of each of its sections, in its order.
  /// `watching` is the SSRCs of the pictures the offer's receiving video sections take, in their order: a
  /// section with none is inactive.
  pub fn answer(&self, offer: &str, watching: &[Option<u32>]) -> String {
    sdp::answer(self, offer, watching)
  }
}

/// The device a [`Room`] became in the meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
  /// `spaces/<id>/devices/<n>`.
  pub name: String,
  /// The key its streams are announced under on `dcrpc`.
  pub key: String,
}

struct Session {
  http: wreq::Client,
  apisids: Vec<(&'static str, String)>,
  debug_id: String,
}

/// One device of the signed-in person in one meeting.
pub struct Room {
  session: Arc<Session>,
  /// `spaces/<id>`.
  space: String,
  /// `<epoch ms>;<opaque>`, replaced by each answer that carries a new one. Never logged.
  token: Mutex<String>,
}

fn meeting_page(code: &str, locale: &str) -> String {
  format!("{ORIGIN}/{code}?hl={locale}")
}

impl Room {
  /// Opens the meeting `code` (`abc-defg-hij`) with the saved session: loads its page, which holds the meeting's
  /// name and the first token.
  pub async fn open(code: &str) -> Result<Self> {
    let cookies = read_cookies(&crate::config_dir().join("cookies.json"))?;
    let apisids = apisids(&cookies);
    if apisids.is_empty() {
      bail!(tr!("google.session_missing"));
    }
    let http = browser::client()
      .cookie_provider(Arc::new(jar(&cookies)))
      .connect_timeout(Duration::from_secs(15))
      .timeout(Duration::from_secs(45))
      .build()?;
    let page = meeting_page(code, crate::language::tag());
    let Landing::Page { text, .. } = open_page(&http, &page, "meet.google.com").await? else {
      bail!(tr!("google.meet_open"));
    };
    let start = bootstrap(&text).context(tr!("google.meet_missing"))?;
    Ok(Self {
      session: Arc::new(Session { http, apisids, debug_id: start.debug_id }),
      space: start.space,
      token: Mutex::new(start.token),
    })
  }

  /// `spaces/<id>`.
  pub fn space(&self) -> &str {
    &self.space
  }

  /// Who this room's device is on `dcrpc`.
  pub fn identity(&self) -> Identity {
    Identity::new(&self.session.debug_id)
  }

  /// A second device of the same person in the meeting, with a token of its own: what a shared screen joins as.
  pub async fn second(&self) -> Result<Self> {
    let answer = self
      .call("MeetingDeviceService/CreateTokenForSecondary", &bytes(1, self.space.as_bytes()))
      .await?;
    let token = wire::parse(&answer.0)
      .and_then(|fields| wire::text(&fields, 1))
      .context("no token for the second device")?;
    Ok(Self {
      session: self.session.clone(),
      space: self.space.clone(),
      token: Mutex::new(token),
    })
  }

  /// Asks Meet for its side of a connection whose offer is `offer`. `share` is for the second device a shared
  /// screen is.
  pub async fn media_session(&self, offer: &Offer, share: bool) -> Result<MediaSession> {
    let (template, ice) = if share {
      (TEMPLATE_SHARE, TEMPLATE_SHARE_ICE)
    } else {
      (TEMPLATE, TEMPLATE_ICE)
    };
    let fingerprint = regex::bytes::Regex::new(r"[0-9A-F]{2}(:[0-9A-F]{2}){31}")?
      .find(template)
      .context("the request has no fingerprint")?
      .as_bytes()
      .to_vec();
    let mut request = template.to_vec();
    replace(&mut request, &fingerprint, offer.fingerprint.to_uppercase().as_bytes())?;
    replace(&mut request, ice.0, offer.ufrag.as_bytes())?;
    replace(&mut request, ice.1, offer.pwd.as_bytes())?;
    let answer = self.call("MediaSessionService/CreateMediaSession", &request).await?;
    MediaSession::parse(&answer.0)
  }

  /// Makes this room's device, tied to a media session. It is in the meeting once [`Room::join`] says so.
  pub async fn create_device(&self, session: &MediaSession) -> Result<Device> {
    let device = [
      varint(4, 2),
      bytes(18, &[4]),
      bytes(22, session.id.as_bytes()),
      varint(25, 1),
      varint(38, 1),
      bytes(39, &CAPABILITIES),
    ]
    .concat();
    let request = [bytes(1, self.space.as_bytes()), bytes(2, &device)].concat();
    let (answer, headers) = self.call("MeetingDeviceService/CreateMeetingDevice", &request).await?;
    Ok(Device {
      name: wire::parse(&answer)
        .and_then(|fields| wire::text(&fields, 1))
        .context("no device name")?,
      key: headers
        .into_iter()
        .find(|(name, _)| name == "x-goog-meeting-debugid")
        .map_or_default(|(_, value)| value),
    })
  }

  /// What the call holds now: who is in it, their streams, hands, and messages. `collections` tells of what
  /// changes afterwards.
  pub async fn sync(&self) -> Result<Vec<Change>> {
    let request = [bytes(1, self.space.as_bytes()), bytes(2, &[]), bytes(3, &[]), bytes(9, &[])].concat();
    let (answer, _) = self.call("MeetingSpaceService/SyncMeetingSpaceCollections", &request).await?;
    Ok(frames::changes(&answer))
  }

  /// Puts the device in the meeting. `share` is for the second device a shared screen is.
  pub async fn join(&self, device: &Device, session: &MediaSession, share: bool) -> Result<()> {
    let state = [
      bytes(1, device.name.as_bytes()),
      varint(4, 1),
      bytes(22, session.id.as_bytes()),
      varint(25, if share { 2 } else { 1 }),
      varint(38, 1),
    ]
    .concat();
    let mut paths = vec!["cloud_session_id", "join_state", "media_capture_type", "participation_mode"];
    if share {
      paths.push("transfer");
    }
    let mask: Vec<u8> = paths.iter().flat_map(|path| bytes(1, path.as_bytes())).collect();
    self
      .call(
        "MeetingDeviceService/UpdateMeetingDevice",
        &[bytes(1, &state), bytes(2, &mask)].concat(),
      )
      .await?;
    Ok(())
  }

  /// Takes the device out of the meeting, which everyone else sees at once.
  pub async fn leave(&self, device: &Device) -> Result<()> {
    self.set_state(&device.name, frames::LEFT).await?;
    Ok(())
  }

  /// Answers the device `name` (`spaces/<id>/devices/<n>`) that asks to be let in: admits it, or denies it. What
  /// comes back is how the device is now: Meet tells the others of it, and the one who answered only here.
  pub async fn admit(&self, name: &str, admit: bool) -> Result<Vec<Change>> {
    let state = if admit {
      frames::JOINED
    } else {
      frames::DENIED
    };
    self.set_state(name, state).await
  }

  /// Sets the state of a device in the meeting, as Meet numbers them, and gives what Meet answers of the device.
  async fn set_state(&self, name: &str, state: u64) -> Result<Vec<Change>> {
    let device = [bytes(1, name.as_bytes()), varint(4, state)].concat();
    let (answer, _) = self
      .call(
        "MeetingDeviceService/UpdateMeetingDevice",
        &[bytes(1, &device), bytes(2, &bytes(1, b"join_state"))].concat(),
      )
      .await?;
    Ok(frames::changes(&answer))
  }

  /// Tells the meeting that `device`, a second device, is presenting.
  pub async fn present(&self, device: &Device) -> Result<()> {
    let presenter = bytes(6, &bytes(1, &bytes(1, device.name.as_bytes())));
    let request = [
      bytes(1, &[bytes(1, self.space.as_bytes()), presenter].concat()),
      bytes(2, &bytes(1, b"call_info.presenter.presenter_device_id")),
    ]
    .concat();
    self.call("MeetingSpaceService/UpdateMeetingSpace", &request).await?;
    Ok(())
  }

  /// Raises this device's hand: the name of the raised hand, which [`Room::lower_hand`] takes.
  pub async fn raise_hand(&self) -> Result<String> {
    let request = [bytes(1, self.space.as_bytes()), bytes(2, &[])].concat();
    let (answer, _) = self.call("MeetingHandRaiseService/CreateHandRaise", &request).await?;
    wire::parse(&answer)
      .and_then(|fields| wire::text(&fields, 1))
      .context("no hand raise name")
  }

  /// Lowers a hand [`Room::raise_hand`] raised.
  pub async fn lower_hand(&self, hand: &str) -> Result<()> {
    self
      .call("MeetingHandRaiseService/DeleteHandRaise", &bytes(1, hand.as_bytes()))
      .await?;
    Ok(())
  }

  /// Asks Gemini to take notes of the meeting, which everyone in it is told. What comes back is the session of
  /// notes Meet made, which [`Room::stop_notes`] takes by its name. Meet refuses an account that may not.
  pub async fn start_notes(&self) -> Result<Vec<Change>> {
    self.record(&record_start(&self.space, NOTES, &request_id())).await
  }

  /// Ends the session of notes `name` (`spaces/<id>/smartNotes/<uuid>`): Gemini writes the notes up and sends
  /// them to the meeting's hosts.
  pub async fn stop_notes(&self, name: &str) -> Result<Vec<Change>> {
    self.record(&record_stop(&self.space, NOTES, name)).await
  }

  /// Has the meeting transcribed, which everyone in it is told: the session Meet made, which
  /// [`Room::stop_transcript`] takes by its name.
  pub async fn start_transcript(&self) -> Result<Vec<Change>> {
    self.record(&record_start(&self.space, TRANSCRIPT, &request_id())).await
  }

  /// Ends the transcript `name` (`spaces/<id>/transcriptions/<uuid>`).
  pub async fn stop_transcript(&self, name: &str) -> Result<Vec<Change>> {
    self.record(&record_stop(&self.space, TRANSCRIPT, name)).await
  }

  /// Sends a change of one of the meeting's sessions, and gives what Meet answers of them.
  async fn record(&self, request: &[u8]) -> Result<Vec<Change>> {
    let (answer, _) = self.call("MeetingSpaceService/UpdateMeetingSpace", request).await?;
    Ok(frames::changes(&answer))
  }

  /// One of the page's calls: the answer's message and its headers. A new token in the answer replaces the room's.
  async fn call(&self, method: &str, body: &[u8]) -> Result<(Vec<u8>, Vec<(String, String)>)> {
    let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |elapsed| elapsed.as_secs());
    let authorization = self
      .session
      .apisids
      .iter()
      .map(|(label, value)| {
        let digest = sha1_smol::Sha1::from(format!("{now} {value} {ORIGIN}")).digest().to_string();
        format!("{label} {now}_{digest}")
      })
      .collect::<Vec<_>>()
      .join(" ");
    let token = self.token.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let response = browser::post(&self.session.http, Kind::Fetch(ORIGIN), &format!("{ORIGIN}{RPC}{method}"))
      .header("authorization", authorization)
      .header("content-type", "application/x-protobuf")
      .header("origin", ORIGIN)
      .header("referer", "https://meet.google.com/")
      .header("x-goog-api-key", API_KEY)
      .header("x-goog-authuser", "0")
      .header("x-goog-encode-response-if-executable", "base64")
      .header("x-goog-meeting-debugid", &self.session.debug_id)
      .header("x-goog-meeting-rtcclient", RTC_CLIENT)
      .header("x-goog-meeting-token", token)
      .body(body.to_vec())
      .send()
      .await?;
    let status = response.status();
    let headers: Vec<(String, String)> = response
      .headers()
      .iter()
      .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or_default().to_string()))
      .collect();
    let body = response.bytes().await?;
    let name = method.rsplit('/').next().unwrap_or(method);
    if !status.is_success() {
      // Never the body: a refusal can quote what was sent.
      bail!("Meet refused {name}: {status}");
    }
    if let Some((_, value)) = headers.iter().find(|(name, _)| name == "x-goog-meeting-token") {
      value.clone_into(&mut self.token.lock().unwrap_or_else(PoisonError::into_inner));
    }
    tracing::debug!("meet: {name} answered {} bytes", body.len());
    Ok((STANDARD.decode(&body).unwrap_or_else(|_| body.to_vec()), headers))
  }
}

/// A session a meeting keeps of itself: its field in the meeting's call, and its name in a mask.
type Record = (u32, &'static str);
/// Gemini's notes.
const NOTES: Record = (29, "call_info.smart_notes_session_info");
/// The transcript.
const TRANSCRIPT: Record = (17, "call_info.transcription_session_info");

/// The twelve letters the page names a request that starts a session by.
fn request_id() -> Vec<u8> {
  const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
  (0..12)
    .filter_map(|_| LETTERS.get(rand::random_range(0..LETTERS.len())).copied())
    .collect()
}

/// The request that starts a session of `record` in the meeting `space`, as the page sends it, named `id`.
fn record_start(space: &str, record: Record, id: &[u8]) -> Vec<u8> {
  let mut session = bytes(2, &varint(1, frames::NOTES_STARTING));
  // Only the notes carry it.
  if record == NOTES {
    session.extend(varint(3, 1));
  }
  [record_change(space, record.0, &session, record.1), bytes(3, id)].concat()
}

/// The request that ends the session `name` of `record`.
fn record_stop(space: &str, record: Record, name: &str) -> Vec<u8> {
  let session = [bytes(1, name.as_bytes()), bytes(2, &varint(1, frames::NOTES_OVER))].concat();
  let mask = format!("{}.session_state_info.session_state", record.1);
  record_change(space, record.0, &session, &mask)
}

/// The meeting with one of its sessions, and the mask that names the part of it to write.
fn record_change(space: &str, field: u32, session: &[u8], mask: &str) -> Vec<u8> {
  let space = [bytes(1, space.as_bytes()), bytes(6, &bytes(field, session))].concat();
  [bytes(1, &space), bytes(2, &bytes(1, mask.as_bytes()))].concat()
}

/// Writes `to` over the first `from` in `bytes`, which must be as long.
fn replace(bytes: &mut [u8], from: &[u8], to: &[u8]) -> Result<()> {
  if from.len() != to.len() {
    bail!(
      "a value of the media session request changed length: {} to {}",
      from.len(),
      to.len()
    );
  }
  let at = bytes
    .windows(from.len())
    .position(|window| window == from)
    .context("the media session request lacks a value it should have")?;
  bytes
    .get_mut(at..at + to.len())
    .context("the media session request is shorter than its value")?
    .copy_from_slice(to);
  Ok(())
}

/// What a meeting's page hands its own code to start with.
struct Bootstrap {
  space: String,
  token: String,
  debug_id: String,
}

/// Reads [`Bootstrap`] out of the page's text. The token and the meeting's name sit inside base64 protobuf in the
/// page's data, so every long base64 run is decoded, at each of its four alignments, and searched.
fn bootstrap(html: &str) -> Option<Bootstrap> {
  let run = regex::Regex::new(r"[A-Za-z0-9+/_\-]{200,}").ok()?;
  let token = regex::bytes::Regex::new(r"1[0-9]{12};[A-Za-z0-9_\-]{60,}").ok()?;
  let space = regex::bytes::Regex::new(r"spaces/[A-Za-z0-9_\-]{6,20}").ok()?;
  let debug_id = regex::Regex::new(r"boq_hlane_[A-Za-z0-9]+")
    .ok()?
    .find(html)?
    .as_str()
    .to_string();
  let (mut found_token, mut found_space) = (None, None);
  for text in run.find_iter(html) {
    let text = text.as_str().replace('-', "+").replace('_', "/");
    for shift in 0..4 {
      let Some(part) = text.get(shift..).and_then(|part| part.get(..part.len() / 4 * 4)) else {
        continue;
      };
      let Ok(bytes) = STANDARD.decode(part) else {
        continue;
      };
      let text_of = |found: regex::bytes::Match<'_>| String::from_utf8_lossy(found.as_bytes()).into_owned();
      found_token = found_token.or_else(|| token.find(&bytes).map(text_of));
      found_space = found_space.or_else(|| space.find(&bytes).map(text_of));
    }
  }
  Some(Bootstrap {
    space: found_space?,
    token: found_token?,
    debug_id,
  })
}

#[cfg(test)]
mod tests {
  use base64::Engine as _;
  use base64::engine::general_purpose::STANDARD;

  use super::wire::{bytes, varint};
  use super::{
    MediaSession, NOTES, TEMPLATE, TEMPLATE_ICE, TEMPLATE_SHARE, TEMPLATE_SHARE_ICE, TRANSCRIPT, bootstrap,
    ice_credentials, record_start, record_stop, replace,
  };

  #[test]
  fn meeting_page_keeps_the_code_and_the_full_language_tag() {
    assert_eq!(
      super::meeting_page("abc-defg-hij", "pt-BR"),
      "https://meet.google.com/abc-defg-hij?hl=pt-BR"
    );
    assert_eq!(
      super::meeting_page("abc-defg-hij", "en"),
      "https://meet.google.com/abc-defg-hij?hl=en"
    );
  }

  #[test]
  fn the_requests_of_notes_and_the_transcript_are_the_pages() {
    assert_eq!(
      record_start("spaces/abcdefghijkl", NOTES, b"abcdefghijkl"),
      b"\n \n\x13spaces/abcdefghijkl2\t\xea\x01\x06\x12\x02\x08\x01\x18\x01\x12$\n\"call_info.smart_notes_session_info\x1a\x0cabcdefghijkl"
    );
    assert_eq!(
      record_stop(
        "spaces/abcdefghijkl",
        NOTES,
        "spaces/abcdefghijkl/smartNotes/01234567-89ab-cdef-0123-456789abcdef"
      ),
      b"\nc\n\x13spaces/abcdefghijkl2L\xea\x01I\nCspaces/abcdefghijkl/smartNotes/01234567-89ab-cdef-0123-456789abcdef\x12\x02\x08\x03\x12E\nCcall_info.smart_notes_session_info.session_state_info.session_state"
    );
    assert_eq!(
      record_start("spaces/abcdefghijkl", TRANSCRIPT, b"abcdefghijkl"),
      b"\n\x1e\n\x13spaces/abcdefghijkl2\x07\x8a\x01\x04\x12\x02\x08\x01\x12&\n$call_info.transcription_session_info\x1a\x0cabcdefghijkl"
    );
    assert_eq!(
      record_stop(
        "spaces/abcdefghijkl",
        TRANSCRIPT,
        "spaces/abcdefghijkl/transcriptions/01234567-89ab-cdef-0123-456789abcdef"
      ),
      b"\ng\n\x13spaces/abcdefghijkl2P\x8a\x01M\nGspaces/abcdefghijkl/transcriptions/01234567-89ab-cdef-0123-456789abcdef\x12\x02\x08\x03\x12G\nEcall_info.transcription_session_info.session_state_info.session_state"
    );
  }

  #[test]
  fn the_requests_hold_the_values_that_are_replaced() {
    for (template, ice) in [(TEMPLATE, TEMPLATE_ICE), (TEMPLATE_SHARE, TEMPLATE_SHARE_ICE)] {
      let mut request = template.to_vec();
      let (ufrag, pwd) = ice_credentials();
      assert!(replace(&mut request, ice.0, ufrag.as_bytes()).is_ok());
      assert!(replace(&mut request, ice.1, pwd.as_bytes()).is_ok());
      assert_eq!(request.len(), template.len());
      assert!(replace(&mut request, ice.1, b"short").is_err());
    }
  }

  #[test]
  fn a_page_gives_the_meeting_and_its_token() {
    let token = format!("1700000000000;{}", "t".repeat(80));
    let data = [
      bytes(1, b"spaces/abcdefghijkl"),
      bytes(2, token.as_bytes()),
      bytes(3, &[0; 200]),
    ]
    .concat();
    let html = format!("<script>x('boq_hlane_AbC123'); y('{}')</script>", STANDARD.encode(data));
    let start = bootstrap(&html);
    assert_eq!(start.as_ref().map(|start| start.space.as_str()), Some("spaces/abcdefghijkl"));
    assert_eq!(start.as_ref().map(|start| start.token.as_str()), Some(token.as_str()));
    assert_eq!(start.map(|start| start.debug_id), Some("boq_hlane_AbC123".into()));
    assert!(bootstrap("<html>sign in</html>").is_none());
  }

  #[test]
  fn meets_side_of_a_connection() {
    let dtls = bytes(1, &bytes(1, &[bytes(1, b"sha-256"), bytes(2, b"AB:CD")].concat()));
    let ice = bytes(2, &[bytes(3, b"ufrag"), bytes(4, b"pwd")].concat());
    let udp = bytes(
      3,
      &[varint(1, 1), bytes(2, b"192.0.2.7"), varint(3, 19305), varint(4, 100)].concat(),
    );
    let tcp = bytes(
      3,
      &[varint(1, 2), bytes(2, b"192.0.2.7"), varint(3, 443), varint(4, 90)].concat(),
    );
    let channel = bytes(12, &[bytes(1, b"dcrpc"), varint(3, 113)].concat());
    let answer = [
      bytes(1, b"mediasessions/xyz"),
      bytes(2, &[dtls, ice, udp, tcp, channel].concat()),
    ]
    .concat();
    let session = MediaSession::parse(&answer).ok();
    assert_eq!(session.as_ref().map(|session| session.id.as_str()), Some("xyz"));
    assert_eq!(session.as_ref().map(|session| session.candidates.len()), Some(1));
    let channels = session.map_or_default(|session| session.channels);
    assert_eq!(
      channels
        .first()
        .map(|channel| (channel.label.as_str(), channel.stream, channel.ordered)),
      Some(("dcrpc", 113, false))
    );
  }
}
