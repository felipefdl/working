//! One call: the connections to Meet, what goes over them, and the tasks that keep them going.
//!
//! A person is one device in a meeting, on one WebRTC connection (`Link`): it sends their voice, receives the
//! voices Meet mixes and the picture being watched, and carries the data channels. A shared screen is a second
//! device of the same person on a second connection, which only sends.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use bytes::BytesMut;
use gchat_core::meet::frames::{self, Change, Identity, Sent, Stream};
use gchat_core::meet::{Device, MediaSession, Offer, Room, ice_credentials};
use rtc::data_channel::RTCDataChannelInit;
use rtc::interceptor::Registry;
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::peer_connection::configuration::RTCConfigurationBuilder;
use rtc::peer_connection::configuration::interceptor_registry::register_default_interceptors;
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_OPUS, MIME_TYPE_VP8, MIME_TYPE_VP9, MediaEngine};
use rtc::peer_connection::configuration::setting_engine::SettingEngine;
use rtc::peer_connection::sdp::RTCSessionDescription;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtp::extension::audio_level_extension::AudioLevelExtension;
use rtc::rtp_transceiver::rtp_sender::{
  RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters,
  RTCRtpHeaderExtensionCapability, RtpCodecKind,
};
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use tokio::sync::{Notify, mpsc};
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{
  PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCPeerConnectionState,
};
use webrtc::runtime::default_runtime;

use crate::picture::{Assembler, Decoder, Encoder as ScreenEncoder, Part, Picture, Screen, VP8, VP9};
use crate::voice::{Encoder as VoiceEncoder, Frame, Level, Player};

/// The payload type of Opus.
const OPUS: u8 = 111;
/// How long a connection may take to come up.
const CONNECT: Duration = Duration::from_secs(15);
/// Meet's page reads the call's state again this often, which also keeps the meeting's token fresh.
const SYNC_EVERY: Duration = Duration::from_secs(20);
/// A shared screen that stays still is sent again this often, and a whole picture this often, for whoever joins.
const STILL: Duration = Duration::from_secs(1);
const WHOLE_EVERY: Duration = Duration::from_secs(3);
/// Someone speaks while a loud packet of theirs came within this long.
const SPEAKING: Duration = Duration::from_millis(600);
/// The size a shared screen is asked for at, and a camera.
const SCREEN_SIZE: (u32, u32) = (1920, 1080);
const CAMERA_SIZE: (u32, u32) = (640, 360);
/// How many pictures a call watches at once: so many receiving video sections its connection has.
const PICTURES: usize = 6;
/// How long a picture stream may be silent before its reader checks whether it is still watched.
const IDLE: Duration = Duration::from_secs(5);

/// What a call tells whoever shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
  /// This person is in the meeting, as this device.
  Joined(String),
  /// Something in the call changed: who is in it, a stream, a hand, a message.
  Changed(Change),
  /// The devices whose people speak right now.
  Speaking(Vec<String>),
  /// This person's screen is being shared, as this device of its own, or stopped being.
  Sharing(Option<String>),
  /// The call is over, with what went wrong when something did.
  Ended(Option<String>),
}

/// What the call is asked to do.
pub(crate) enum Order {
  Mute(bool),
  Hand(bool),
  Say(String),
  Share(Option<flume::Receiver<Screen>>),
  /// Admits the device that asks to be let in, or denies it.
  Admit(String, bool),
  /// Turns the camera on, with where its pictures come from, or off.
  Camera(Option<flume::Receiver<Screen>>),
  Leave,
}

/// A voice packet on its way to the player.
struct Heard {
  ssrc: u32,
  sequence: u16,
  kind: u8,
  payload: bytes::Bytes,
}

/// What every task of a call shares.
struct Shared {
  events: flume::Sender<Event>,
  heard: mpsc::UnboundedSender<Heard>,
  pictures: flume::Sender<Picture>,
  /// The number the loudness extension goes under in a packet, 0 until the offer said.
  level_id: AtomicU8,
  /// The streams of other devices, by SSRC.
  streams: Mutex<HashMap<u32, Stream>>,
  /// The names of this person's own devices, whose pictures are not watched.
  own: Mutex<Vec<String>>,
  /// The devices in the meeting that are shared screens, in the order they came.
  screens: Mutex<Vec<String>>,
  /// The SSRC each receiving video section of the connection is given, in the sections' order.
  slots: Mutex<[Option<u32>; PICTURES]>,
  /// When each voice stream was last loud.
  loud: Mutex<HashMap<u32, Instant>>,
  /// Woken when the streams changed.
  changed: Notify,
  /// The person's raised hand, by the name Meet gave it.
  hand: Mutex<Option<String>>,
  /// The person left, or the call's handle is gone.
  gone: Arc<AtomicBool>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
  fn tell(&self, changes: Vec<Change>) {
    for change in changes {
      match &change {
        Change::Stream(stream) => {
          locked(&self.streams).insert(stream.ssrc, stream.clone());
          self.changed.notify_one();
        },
        Change::StreamEnded(ssrc) => {
          locked(&self.streams).remove(ssrc);
          self.changed.notify_one();
        },
        // Someone else lowered the person's hand: the next raise is a new one.
        Change::HandLowered(name) => {
          let mut hand = locked(&self.hand);
          if hand.as_deref() == Some(name.as_str()) {
            *hand = None;
          }
        },
        Change::Device { name, here, presentation, .. } => {
          {
            let mut screens = locked(&self.screens);
            screens.retain(|screen| screen != name);
            if *here && *presentation {
              screens.push(name.clone());
            }
          }
          // Meet does not always end the streams of a device that left: a screen that is gone would stay the
          // one to watch.
          if !*here {
            locked(&self.streams).retain(|_, stream| stream.device != *name);
          }
          self.changed.notify_one();
        },
        _ => {},
      }
      let _ = self.events.send(Event::Changed(change));
    }
  }

  /// The pictures to watch, at most `PICTURES`, each with whether it is a shared screen: the screens that are on
  /// and not this person's own, the one shared last first, then the cameras that are on.
  fn wanted(&self) -> Vec<(Stream, bool)> {
    let own = locked(&self.own).clone();
    let screens = locked(&self.screens).clone();
    let mut wanted: Vec<(Option<usize>, Stream)> = locked(&self.streams)
      .values()
      .filter(|stream| stream.video && !stream.off && !own.contains(&stream.device))
      .map(|stream| (screens.iter().position(|screen| *screen == stream.device), stream.clone()))
      .collect();
    // A screen's place counts from the newest; a camera has none and comes after every screen.
    wanted.sort_by_key(|(place, stream)| (place.map_or(usize::MAX, |place| screens.len() - place), stream.ssrc));
    wanted.truncate(PICTURES);
    wanted.into_iter().map(|(place, stream)| (stream, place.is_some())).collect()
  }

  /// The device that sends the picture stream `ssrc`.
  fn sender(&self, ssrc: u32) -> Option<String> {
    locked(&self.streams).get(&ssrc).map(|stream| stream.device.clone())
  }

  /// The devices that speak now.
  fn speaking(&self) -> Vec<String> {
    let recent: Vec<u32> = locked(&self.loud)
      .iter()
      .filter(|(_, at)| at.elapsed() < SPEAKING)
      .map(|(ssrc, _)| *ssrc)
      .collect();
    let mut devices: Vec<String> = {
      let streams = locked(&self.streams);
      recent
        .iter()
        .filter_map(|ssrc| streams.get(ssrc).map(|stream| stream.device.clone()))
        .collect()
    };
    devices.sort();
    devices.dedup();
    devices
  }
}

struct Handler {
  shared: Arc<Shared>,
  states: mpsc::UnboundedSender<RTCPeerConnectionState>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
  async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
    tracing::debug!("meet: connection {state}");
    let _ = self.states.send(state);
  }

  async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
    let label = channel.label().await.unwrap_or_default();
    tokio::spawn(read_channel(self.shared.clone(), channel, label, Vec::new()));
  }

  async fn on_track(&self, track: Arc<dyn TrackRemote>) {
    if track.kind().await == RtpCodecKind::Video {
      tokio::spawn(view(self.shared.clone(), track));
    } else {
      tokio::spawn(hear(self.shared.clone(), track));
    }
  }
}

/// Reads a data channel: sends `first` once it opens, acknowledges `media-session` updates, and tells of what the
/// other channels say about the call.
async fn read_channel(shared: Arc<Shared>, channel: Arc<dyn DataChannel>, label: String, first: Vec<Vec<u8>>) {
  while let Some(event) = channel.poll().await {
    match event {
      DataChannelEvent::OnOpen => {
        for frame in &first {
          if channel.send(BytesMut::from(frame.as_slice())).await.is_err() {
            tracing::warn!("meet: {label} did not take its first frame");
          }
        }
      },
      DataChannelEvent::OnMessage(frame) => {
        let message = frames::unwrap(&frame.data);
        if label == "media-session" {
          if let Some(version) = frames::update_version(&message) {
            let _ = channel.send(BytesMut::from(frames::acknowledge(version).as_slice())).await;
          }
        } else if ["dcrpc", "collections", "meet_messages"].contains(&label.as_str()) {
          shared.tell(frames::changes(&message));
        }
      },
      DataChannelEvent::OnClose => break,
      _ => {},
    }
  }
}

/// Hands a voice stream's packets to the player, and notes whose voice is loud: a packet names the streams mixed
/// into it and how loud it is.
async fn hear(shared: Arc<Shared>, track: Arc<dyn TrackRemote>) {
  while let Some(event) = track.poll().await {
    let TrackRemoteEvent::OnRtpPacket(packet) = event else {
      continue;
    };
    let id = shared.level_id.load(Ordering::Relaxed);
    let level = (id != 0)
      .then(|| packet.header.get_extension(id))
      .flatten()
      .and_then(|level| level.first().map(|byte| Level(byte & 0x7f)));
    if level.is_some_and(Level::speech) {
      let now = Instant::now();
      let mut loud = locked(&shared.loud);
      for source in &packet.header.csrc {
        loud.insert(*source, now);
      }
    }
    let _ = shared.heard.send(Heard {
      ssrc: packet.header.ssrc,
      sequence: packet.header.sequence_number,
      kind: packet.header.payload_type,
      payload: packet.payload,
    });
  }
}

/// Decodes a picture stream and hands on what it shows. After a lost frame nothing is shown until a whole
/// picture comes, which is asked for once a second.
async fn view(shared: Arc<Shared>, track: Arc<dyn TrackRemote>) {
  let ssrc = track.ssrcs().await.first().copied().unwrap_or(0);
  let (mut assembler, mut decoder) = (Assembler::default(), Decoder::default());
  let mut need_whole = true;
  let mut asked: Option<Instant> = None;
  let mut size = (0, 0);
  tracing::info!("meet: a picture stream opened");
  loop {
    let event = match tokio::time::timeout(IDLE, track.poll()).await {
      Ok(Some(event)) => event,
      Ok(None) => break,
      // A section given to another picture gets a new track: this one's reader goes.
      Err(_) if !locked(&shared.slots).contains(&Some(ssrc)) => break,
      Err(_) => continue,
    };
    let TrackRemoteEvent::OnRtpPacket(packet) = event else {
      continue;
    };
    let kind = packet.header.payload_type;
    if kind != VP8 && kind != VP9 {
      continue;
    }
    let frame = assembler.push(&Part {
      sequence: packet.header.sequence_number,
      timestamp: packet.header.timestamp,
      marker: packet.header.marker,
      kind,
      payload: &packet.payload,
    });
    need_whole |= assembler.take_lost() > 0;
    if let Some(frame) = frame.filter(|frame| !need_whole || frame.key) {
      match tokio::task::block_in_place(|| decoder.decode(&frame)) {
        Ok(Some(mut picture)) => {
          need_whole = false;
          let Some(device) = shared.sender(ssrc) else {
            continue;
          };
          picture.device = device;
          if size != (picture.width, picture.height) {
            size = (picture.width, picture.height);
            let codec = if kind == VP9 { "VP9" } else { "VP8" };
            tracing::info!("meet: the watched picture is {codec}, {} by {}", size.0, size.1);
          }
          // A window that is not keeping up misses pictures rather than falling behind.
          let _ = shared.pictures.try_send(picture);
        },
        Ok(None) => {},
        Err(error) => {
          tracing::debug!("meet: a picture did not decode: {error}");
          need_whole = true;
        },
      }
    }
    if need_whole && asked.is_none_or(|at| at.elapsed() > Duration::from_secs(1)) {
      asked = Some(Instant::now());
      let _ = track
        .write_rtcp(vec![Box::new(PictureLossIndication { sender_ssrc: 0, media_ssrc: ssrc })])
        .await;
    }
  }
}

/// One connection to the meeting as one device.
struct Link {
  pc: Arc<dyn PeerConnection>,
  room: Room,
  device: Device,
  session: MediaSession,
  who: Identity,
  dcrpc: Arc<dyn DataChannel>,
  /// The call's chat, where Meet has one.
  messages: Option<Arc<dyn DataChannel>>,
  /// What this link sends, and its SSRC: a person's voice, or a share's screen.
  track: Arc<TrackLocalStaticSample>,
  ssrc: u32,
  /// A person's camera, which sends only while it is on: its track and SSRC. A share has none.
  camera: Option<(Arc<TrackLocalStaticSample>, u32)>,
  /// The next sequence number of a `dcrpc` frame: the two opening ones were 1 and 2.
  sequence: AtomicU64,
  /// The next sequence number of a chat request.
  said: AtomicU64,
}

impl Link {
  fn sent(&self, video: bool) -> Sent<'_> {
    Sent {
      session: &self.session.id,
      key: &self.device.key,
      video,
    }
  }

  async fn send(&self, frame: Vec<u8>) -> Result<()> {
    self.dcrpc.send(BytesMut::from(frame.as_slice())).await?;
    Ok(())
  }

  fn next(&self) -> u64 {
    self.sequence.fetch_add(1, Ordering::Relaxed)
  }

  /// Announces the stream this link sends, and turns it on unless `off`.
  async fn announce(&self, video: bool, off: bool) -> Result<()> {
    self
      .send(frames::announce(self.next(), &self.who, self.sent(video), self.ssrc))
      .await?;
    if !off {
      self
        .send(frames::set_off(self.next(), &self.who, self.sent(video), false))
        .await?;
    }
    Ok(())
  }

  async fn leave(&self) {
    if let Err(error) = self.room.leave(&self.device).await {
      tracing::warn!("meet: leaving: {error}");
    }
    let _ = self.pc.close().await;
  }
}

fn codec(mime: &str, clock_rate: u32, channels: u16, fmtp: &str, payload_type: u8) -> RTCRtpCodecParameters {
  RTCRtpCodecParameters {
    rtp_codec: RTCRtpCodec {
      mime_type: mime.to_owned(),
      clock_rate,
      channels,
      sdp_fmtp_line: fmtp.to_owned(),
      rtcp_feedback: vec![],
    },
    payload_type,
  }
}

/// The header extensions a voice and a picture are offered with.
const LEVEL: &str = "urn:ietf:params:rtp-hdrext:ssrc-audio-level";
const COMMON: [&str; 3] = [
  "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time",
  "http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01",
  "urn:ietf:params:rtp-hdrext:sdes:mid",
];

/// A connection with its sections in the page's order, since a stream is announced by its section's number: the
/// voice it sends first, then for a share the screen, then three voices to receive and, for a person, a picture.
/// A track this client sends on, and its SSRC.
type Sending = (Arc<TrackLocalStaticSample>, u32);

async fn connection(
  (ufrag, pwd): (&str, &str),
  shared: &Arc<Shared>,
) -> Result<(
  Arc<dyn PeerConnection>,
  Sending,
  Sending,
  mpsc::UnboundedReceiver<RTCPeerConnectionState>,
)> {
  let mut media = MediaEngine::default();
  let opus = codec(MIME_TYPE_OPUS, 48000, 2, "minptime=10;useinbandfec=1", OPUS);
  let vp8 = codec(MIME_TYPE_VP8, 90000, 0, "", VP8);
  media.register_codec(opus.clone(), RtpCodecKind::Audio)?;
  media.register_codec(codec("audio/red", 48000, 2, "111/111", 63), RtpCodecKind::Audio)?;
  media.register_codec(vp8.clone(), RtpCodecKind::Video)?;
  media.register_codec(codec(MIME_TYPE_VP9, 90000, 0, "profile-id=0", VP9), RtpCodecKind::Video)?;
  for uri in std::iter::once(LEVEL).chain(COMMON) {
    media.register_header_extension(
      RTCRtpHeaderExtensionCapability { uri: uri.to_owned() },
      RtpCodecKind::Audio,
      None,
    )?;
  }
  for uri in COMMON {
    media.register_header_extension(
      RTCRtpHeaderExtensionCapability { uri: uri.to_owned() },
      RtpCodecKind::Video,
      None,
    )?;
  }
  let registry = register_default_interceptors(Registry::new(), &mut media)?;
  let mut settings = SettingEngine::default();
  settings.set_ice_credentials(ufrag.to_owned(), pwd.to_owned());

  let (states, state_changes) = mpsc::unbounded_channel();
  // The address this machine reaches the internet from: nothing is sent to learn it.
  let local = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|socket| {
    socket.connect("8.8.8.8:80")?;
    socket.local_addr()
  })?;
  let handler: Arc<dyn PeerConnectionEventHandler> = Arc::new(Handler { shared: shared.clone(), states });
  let built = PeerConnectionBuilder::new()
    .with_configuration(RTCConfigurationBuilder::new().build())
    .with_media_engine(media)
    .with_setting_engine(settings)
    .with_interceptor_registry(registry)
    .with_handler(handler)
    .with_runtime(default_runtime().context("no runtime")?)
    .with_udp_addrs(vec![format!("{}:0", local.ip())])
    .build();
  let pc: Arc<dyn PeerConnection> = Arc::new(Box::pin(built).await?);

  // The page's own order: the voice it sends, then the picture it sends, a camera or a screen.
  let wanted = [
    ("voice", RtpCodecKind::Audio, opus.rtp_codec),
    ("picture", RtpCodecKind::Video, vp8.rtp_codec),
  ];
  let mut sending = Vec::new();
  for (name, kind, codec) in wanted {
    let ssrc: u32 = rand_ssrc();
    let track = Arc::new(TrackLocalStaticSample::new(
      Instant::now(),
      MediaStreamTrack::new(
        name.into(),
        name.into(),
        name.into(),
        kind,
        vec![RTCRtpEncodingParameters {
          rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() },
          codec,
          ..Default::default()
        }],
      ),
    )?);
    let local: Arc<dyn TrackLocal> = track.clone();
    pc.add_track(local).await?;
    sending.push((track, ssrc));
  }
  let receive = |kind| {
    pc.add_transceiver_from_kind(
      kind,
      Some(RTCRtpTransceiverInit {
        direction: RTCRtpTransceiverDirection::Recvonly,
        ..Default::default()
      }),
    )
  };
  for _ in 0..3 {
    receive(RtpCodecKind::Audio).await?;
  }
  for _ in 0..PICTURES {
    receive(RtpCodecKind::Video).await?;
  }
  // The page makes one channel of its own before the ones Meet names.
  pc.create_data_channel("ignored", None).await?;
  let mut sending = sending.into_iter();
  let (voice, picture) = (
    sending.next().context("a connection sends a voice")?,
    sending.next().context("a connection sends a picture")?,
  );
  Ok((pc, voice, picture, state_changes))
}

/// An SSRC for a stream this client sends: any number that leaves room for the retransmission stream after it.
fn rand_ssrc() -> u32 {
  (rand::random::<u32>() & 0x7fff_fffe) | 0x1000
}

fn offer_line(offer: &str, prefix: &str) -> Result<String> {
  offer
    .lines()
    .find_map(|line| line.trim_end().strip_prefix(prefix))
    .map(str::to_owned)
    .with_context(|| format!("the offer has no {prefix}"))
}

/// Opens the channels Meet named that this client speaks on, each with its first frames.
async fn open_channels(
  pc: &Arc<dyn PeerConnection>,
  session: &MediaSession,
  who: &Identity,
  share: bool,
  shared: &Arc<Shared>,
) -> Result<(Arc<dyn DataChannel>, Option<Arc<dyn DataChannel>>)> {
  let (mut dcrpc, mut messages) = (None, None);
  for channel in &session.channels {
    let first = match channel.label.as_str() {
      "media-director" if !share => vec![frames::director_config()],
      // The page opens `dcrpc` twice, as kind 2 and then kind 1.
      "dcrpc" => vec![frames::open(1, 2, &session.id, who), frames::open(2, 1, &session.id, who)],
      "media-session" => Vec::new(),
      "meet_messages" if !share => Vec::new(),
      _ => continue,
    };
    let opened = pc
      .create_data_channel(
        &channel.label,
        Some(RTCDataChannelInit {
          ordered: channel.ordered,
          negotiated: Some(channel.stream),
          ..Default::default()
        }),
      )
      .await?;
    match channel.label.as_str() {
      "dcrpc" => dcrpc = Some(opened.clone()),
      "meet_messages" => messages = Some(opened.clone()),
      _ => {},
    }
    tokio::spawn(read_channel(shared.clone(), opened, channel.label.clone(), first));
  }
  Ok((dcrpc.context("Meet named no dcrpc channel")?, messages))
}

/// Joins the meeting as one device: a connection, Meet's side of it, the device, and the channels.
async fn link(
  room: Room,
  share: bool,
  shared: &Arc<Shared>,
) -> Result<(Link, mpsc::UnboundedReceiver<RTCPeerConnectionState>)> {
  let (ufrag, pwd) = ice_credentials();
  let (pc, voice, picture, mut states) = Box::pin(connection((&ufrag, &pwd), shared)).await?;
  // A person speaks on the voice section and may turn the camera on; a share sends its screen on the picture
  // section, and its voice section stays silent.
  let ((track, ssrc), camera) = if share {
    (picture, None)
  } else {
    (voice, Some(picture))
  };
  let offer = pc.create_offer(None).await?;
  let offer_sdp = offer.sdp.clone();
  pc.set_local_description(offer).await?;
  if offer_line(&offer_sdp, "a=ice-ufrag:")? != ufrag {
    bail!("the offer does not use the ICE credentials it was given");
  }
  if !share
    && let Some(id) = offer_sdp
      .lines()
      .find(|line| line.contains("ssrc-audio-level"))
      .and_then(|line| {
        line
          .trim_start_matches("a=extmap:")
          .split([' ', '/'])
          .next()?
          .parse::<u8>()
          .ok()
      })
  {
    shared.level_id.store(id, Ordering::Relaxed);
  }
  let offered = Offer {
    fingerprint: offer_line(&offer_sdp, "a=fingerprint:sha-256 ")?,
    ufrag,
    pwd,
  };
  let session = room.media_session(&offered, share).await?;
  let device = room.create_device(&session).await?;
  locked(&shared.own).push(device.name.clone());
  pc.set_remote_description(RTCSessionDescription::answer(session.answer(&offer_sdp, &[]))?)
    .await?;
  let who = room.identity();
  let (dcrpc, messages) = open_channels(&pc, &session, &who, share, shared).await?;

  let connected = tokio::time::timeout(CONNECT, async {
    while let Some(state) = states.recv().await {
      match state {
        RTCPeerConnectionState::Connected => return true,
        RTCPeerConnectionState::Failed => return false,
        _ => {},
      }
    }
    false
  })
  .await
  .unwrap_or(false);
  if !connected {
    let _ = pc.close().await;
    bail!("the connection to Meet did not come up");
  }
  shared.tell(room.sync().await?);
  // The window closed while this was connecting: the person never shows in the meeting.
  if shared.gone.load(Ordering::Relaxed) {
    let _ = pc.close().await;
    bail!("left before joining");
  }
  room.join(&device, &session, share).await?;
  Ok((
    Link {
      pc,
      room,
      device,
      session,
      who,
      dcrpc,
      messages,
      track,
      ssrc,
      camera,
      sequence: AtomicU64::new(3),
      said: AtomicU64::new(1),
    },
    states,
  ))
}

/// Sends the microphone: each frame as an Opus packet with its loudness, while not muted.
async fn speak(link: Arc<Link>, microphone: flume::Receiver<Frame>, muted: Arc<AtomicBool>) -> Result<()> {
  let mut encoder = VoiceEncoder::new()?;
  // What the microphone heard before the person was in the meeting is not the meeting's to hear.
  while microphone.try_recv().is_ok() {}
  while let Ok(frame) = microphone.recv_async().await {
    if muted.load(Ordering::Relaxed) {
      continue;
    }
    let (data, level) = encoder.encode(&frame)?;
    link
      .track
      .sample_writer(link.ssrc, OPUS)
      .with_audio_level(AudioLevelExtension { level: level.0, voice: level.speech() })
      .write_sample(&Sample {
        data,
        duration: Duration::from_millis(20),
        ..Sample::new(Instant::now())
      })
      .await?;
  }
  Ok(())
}

/// Plays the call: voice packets in, a frame out every 20 ms while anyone is heard.
async fn play(mut heard: mpsc::UnboundedReceiver<Heard>, speaker: flume::Sender<Frame>) {
  let mut player = Player::default();
  let mut ticker = tokio::time::interval(Duration::from_millis(20));
  loop {
    tokio::select! {
      packet = heard.recv() => {
        let Some(packet) = packet else { break };
        if let Err(error) = player.push(packet.ssrc, packet.sequence, packet.kind, &packet.payload) {
          tracing::debug!("meet: a voice packet was not taken: {error}");
        }
      },
      _ = ticker.tick() => {
        if let Some(frame) = player.turn() {
          // Whoever plays the call misses frames rather than falling behind.
          let _ = speaker.try_send(frame);
        }
      },
    }
  }
}

/// Watches the pictures of the call: whenever the streams change, each new one to watch is asked for and given a
/// receiving video section of the connection, by its own SSRC. A picture keeps its section while it is watched:
/// moving one would make its stream start over.
async fn watch(link: Arc<Link>, shared: Arc<Shared>) {
  let mut watching = [None; PICTURES];
  loop {
    let wanted = shared.wanted();
    let mut slots = watching;
    for slot in &mut slots {
      if slot.is_some_and(|ssrc| !wanted.iter().any(|(stream, _)| stream.ssrc == ssrc)) {
        *slot = None;
      }
    }
    let mut asked = Vec::new();
    for (stream, screen) in &wanted {
      if !slots.contains(&Some(stream.ssrc))
        && let Some(free) = slots.iter_mut().find(|slot| slot.is_none())
      {
        *free = Some(stream.ssrc);
        asked.push((stream, *screen));
      }
    }
    if slots != watching {
      let changed: Result<()> = async {
        for (stream, screen) in asked {
          let size = if screen { SCREEN_SIZE } else { CAMERA_SIZE };
          link
            .send(frames::watch(link.next(), &link.who, link.sent(true), stream, size))
            .await?;
        }
        let offer = link.pc.create_offer(None).await?;
        let answer = link.session.answer(&offer.sdp, &slots);
        link.pc.set_local_description(offer).await?;
        link.pc.set_remote_description(RTCSessionDescription::answer(answer)?).await?;
        Ok(())
      }
      .await;
      match changed {
        Ok(()) => {
          let screens = wanted.iter().filter(|(_, screen)| *screen).count();
          tracing::info!(
            "meet: watching {screens} shared screens and {} cameras",
            slots.iter().flatten().count().saturating_sub(screens)
          );
          watching = slots;
          *locked(&shared.slots) = slots;
        },
        Err(error) => tracing::warn!("meet: the pictures could not be watched: {error}"),
      }
    }
    // Woken by a change, or after a while to try again what failed.
    let _ = tokio::time::timeout(Duration::from_secs(2), shared.changed.notified()).await;
  }
}

/// Sends this person's screen: each picture as VP8, a still one again once a second, and a whole one every three.
async fn present((track, ssrc): Sending, screens: flume::Receiver<Screen>, screen: bool) -> Result<()> {
  let started = Instant::now();
  let mut encoder: Option<ScreenEncoder> = None;
  let (mut last, mut last_whole, mut last_sent) = (None::<Screen>, None::<Instant>, started);
  loop {
    match tokio::time::timeout(STILL, screens.recv_async()).await {
      Ok(Ok(picture)) => last = Some(picture),
      Ok(Err(_)) => break,
      Err(_) => {},
    }
    let Some(picture) = &last else { continue };
    let now = Instant::now();
    let resized = encoder
      .as_ref()
      .is_none_or(|encoder| encoder.size() != (picture.width, picture.height));
    if resized {
      encoder = Some(ScreenEncoder::new(picture.width, picture.height, screen)?);
    }
    let Some(encoder) = encoder.as_mut() else {
      continue;
    };
    let whole = resized || last_whole.is_none_or(|at| now.duration_since(at) >= WHOLE_EVERY);
    let since = now.duration_since(last_sent).max(Duration::from_millis(1));
    let at = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let lasting = u64::try_from(since.as_millis()).unwrap_or(1);
    for data in tokio::task::block_in_place(|| encoder.encode(picture, at, lasting, whole))? {
      track
        .sample_writer(ssrc, VP8)
        .write_sample(&Sample {
          data: bytes::Bytes::from(data),
          duration: since,
          ..Sample::new(now)
        })
        .await?;
    }
    if whole {
      last_whole = Some(now);
    }
    last_sent = now;
  }
  Ok(())
}

/// A shared screen under way: its device's link and the task that sends it.
struct Share {
  link: Arc<Link>,
  sending: tokio::task::JoinHandle<()>,
}

/// Starts sharing: a second device joins, announces its picture, and the meeting is told it presents.
async fn start_share(main: &Link, screens: flume::Receiver<Screen>, shared: &Arc<Shared>) -> Result<Share> {
  let (link, _states) = Box::pin(link(main.room.second().await?, true, shared)).await?;
  let link = Arc::new(link);
  let told = async {
    link.announce(true, false).await?;
    main.room.present(&link.device).await
  };
  // A second device that is in the meeting and shows nothing would stay there.
  if let Err(error) = told.await {
    link.leave().await;
    locked(&shared.own).retain(|name| *name != link.device.name);
    return Err(error);
  }
  let picture = (link.track.clone(), link.ssrc);
  let sending = tokio::spawn(async move {
    if let Err(error) = present(picture, screens, true).await {
      tracing::warn!("meet: the screen stopped: {error}");
    }
  });
  Ok(Share { link, sending })
}

/// What a running call holds between orders.
struct Running {
  main: Arc<Link>,
  shared: Arc<Shared>,
  share: Option<Share>,
  /// The task that sends the camera, while it is on, and whether the meeting was told of the camera's stream.
  camera: Option<tokio::task::JoinHandle<()>>,
  camera_told: bool,
}

impl Running {
  /// Carries out one order. `false` once the call should end.
  async fn obey(&mut self, order: Order) -> Result<bool> {
    match order {
      // The flag itself was set when the mute was asked (`Call::mute`): what is left is telling the meeting.
      Order::Mute(muted) => {
        self
          .main
          .send(frames::set_off(self.main.next(), &self.main.who, self.main.sent(false), muted))
          .await?;
      },
      Order::Hand(true) => {
        if locked(&self.shared.hand).is_none() {
          let hand = self.main.room.raise_hand().await?;
          *locked(&self.shared.hand) = Some(hand);
        }
      },
      Order::Hand(false) => {
        let hand = locked(&self.shared.hand).take();
        if let Some(hand) = hand {
          self.main.room.lower_hand(&hand).await?;
        }
      },
      Order::Say(text) => {
        let chat = self.main.messages.as_ref().context("this meeting has no chat")?;
        let id =
          u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis()).unwrap_or(0);
        let frame = frames::chat(self.main.said.fetch_add(1, Ordering::Relaxed), id, &text);
        chat.send(BytesMut::from(frame.as_slice())).await?;
      },
      Order::Share(screens) => {
        self.stop_share().await;
        if let Some(screens) = screens {
          match Box::pin(start_share(&self.main, screens, &self.shared)).await {
            Ok(share) => {
              let _ = self.shared.events.send(Event::Sharing(Some(share.link.device.name.clone())));
              self.share = Some(share);
            },
            // Whoever captures the screen hears that nothing is shared, and stops.
            Err(error) => {
              let _ = self.shared.events.send(Event::Sharing(None));
              return Err(error);
            },
          }
        }
      },
      Order::Admit(device, admit) => {
        let told = self.main.room.admit(&device, admit).await?;
        tracing::debug!("meet: answered someone at the door, {} changes back", told.len());
        self.shared.tell(told);
      },
      Order::Camera(pictures) => self.camera(pictures).await?,
      Order::Leave => return Ok(false),
    }
    Ok(true)
  }

  /// Turns the camera on or off. The meeting hears of the camera's stream the first time it goes on, and from
  /// then only that it is on or off.
  async fn camera(&mut self, pictures: Option<flume::Receiver<Screen>>) -> Result<()> {
    if let Some(sending) = self.camera.take() {
      sending.abort();
    }
    let camera = self.main.camera.clone().context("this connection has no camera")?;
    let main = &self.main;
    let Some(pictures) = pictures else {
      if self.camera_told {
        main
          .send(frames::set_off(main.next(), &main.who, main.sent(true), true))
          .await?;
      }
      return Ok(());
    };
    if !self.camera_told {
      main
        .send(frames::announce(main.next(), &main.who, main.sent(true), camera.1))
        .await?;
      self.camera_told = true;
    }
    main
      .send(frames::set_off(main.next(), &main.who, main.sent(true), false))
      .await?;
    self.camera = Some(tokio::spawn(async move {
      if let Err(error) = present(camera, pictures, false).await {
        tracing::warn!("meet: the camera stopped: {error}");
      }
    }));
    Ok(())
  }

  async fn stop_share(&mut self) {
    if let Some(share) = self.share.take() {
      share.sending.abort();
      share.link.leave().await;
      locked(&self.shared.own).retain(|name| *name != share.link.device.name);
      let _ = self.shared.events.send(Event::Sharing(None));
    }
  }
}

/// What a call is started with.
pub(crate) struct Start {
  pub(crate) code: String,
  pub(crate) muted: Arc<AtomicBool>,
  pub(crate) gone: Arc<AtomicBool>,
  pub(crate) orders: mpsc::UnboundedReceiver<Order>,
  pub(crate) events: flume::Sender<Event>,
  pub(crate) microphone: flume::Receiver<Frame>,
  pub(crate) speaker: flume::Sender<Frame>,
  pub(crate) pictures: flume::Sender<Picture>,
}

/// Runs a call from joining to leaving, and says how it ended.
pub(crate) async fn run(start: Start) {
  let (events, gone) = (start.events.clone(), start.gone.clone());
  let ended = Box::pin(call(start)).await;
  if let Err(error) = &ended {
    tracing::warn!("meet: the call ended: {error}");
  }
  // Nothing went wrong for a person who left.
  let error = ended.err().filter(|_| !gone.load(Ordering::Relaxed));
  let _ = events.send(Event::Ended(error.map(|error| error.to_string())));
}

async fn call(mut start: Start) -> Result<()> {
  let (heard, heard_rx) = mpsc::unbounded_channel();
  let shared = Arc::new(Shared {
    events: start.events,
    heard,
    pictures: start.pictures,
    level_id: AtomicU8::new(0),
    streams: Mutex::default(),
    own: Mutex::default(),
    screens: Mutex::default(),
    slots: Mutex::default(),
    loud: Mutex::default(),
    changed: Notify::new(),
    hand: Mutex::default(),
    gone: start.gone,
  });
  let room = Room::open(&start.code).await?;
  let (main, mut states) = Box::pin(link(room, false, &shared)).await?;
  let main = Arc::new(main);
  let muted = start.muted;
  if let Err(error) = main.announce(false, muted.load(Ordering::Relaxed)).await {
    main.leave().await;
    return Err(error);
  }
  let _ = shared.events.send(Event::Joined(main.device.name.clone()));

  let tasks = [
    tokio::spawn({
      let (link, muted) = (main.clone(), muted.clone());
      async move {
        if let Err(error) = speak(link, start.microphone, muted).await {
          tracing::warn!("meet: the microphone stopped: {error}");
        }
      }
    }),
    tokio::spawn(play(heard_rx, start.speaker)),
    tokio::spawn(watch(main.clone(), shared.clone())),
  ];
  let mut running = Running {
    main: main.clone(),
    shared: shared.clone(),
    share: None,
    camera: None,
    camera_told: false,
  };
  let mut sync = tokio::time::interval_at(tokio::time::Instant::now() + SYNC_EVERY, SYNC_EVERY);
  let mut speaking_tick = tokio::time::interval(Duration::from_millis(200));
  let mut speaking = Vec::new();
  let result = loop {
    tokio::select! {
      order = start.orders.recv() => {
        // The call's handle was dropped: the same as leaving.
        let Some(order) = order else { break Ok(()) };
        match Box::pin(running.obey(order)).await {
          Ok(true) => {},
          Ok(false) => break Ok(()),
          Err(error) => tracing::warn!("meet: an order failed: {error}"),
        }
      },
      state = states.recv() => {
        if matches!(state, Some(RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) | None) {
          break Err(anyhow::anyhow!("the connection to Meet was lost"));
        }
      },
      _ = sync.tick() => {
        if let Err(error) = main.room.sync().await {
          tracing::debug!("meet: sync: {error}");
        }
      },
      _ = speaking_tick.tick() => {
        let now = shared.speaking();
        if now != speaking {
          speaking.clone_from(&now);
          let _ = shared.events.send(Event::Speaking(now));
        }
      },
    }
  };
  for task in tasks {
    task.abort();
  }
  running.stop_share().await;
  let hand = locked(&shared.hand).take();
  if let Some(hand) = hand {
    let _ = main.room.lower_hand(&hand).await;
  }
  main.leave().await;
  result
}
