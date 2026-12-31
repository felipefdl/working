//! A Google Meet call in a window of its own, without Meet's page.
//!
//! The call is `gchat_meet::Call`: it joins the meeting with the chat session and carries the voices, the shared
//! screen, and the chat on a connection of its own. This window owns everything a person meets: the microphone
//! and the speaker (`call_audio.rs`), the screen picker (`screen.rs`), and what is drawn, from what the call
//! tells: the people and who speaks, the screen someone shares, the chat, and the controls.
//!
//! A button in the top bar moves the meeting to the default browser, for whatever this window does not do, and a meeting that cannot be joined here goes there by itself.
//!
//! While the window is open its call is the live one of `gchat_core::meet::live`, so the MCP tools see it and
//! press the same controls.
//!
//! Closing the window, by any way, leaves the meeting first (`CallView::close`), so the others see the user go
//! at once; the window goes when the call says it is over.

use std::sync::Arc;
use std::time::Duration;

use gchat_core::meet::live::{self, Ask, Mark};
use gchat_meet::{Call, Change, Event, Picture};
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::call_audio::{self, Audio, AudioError, Devices, Route};
use crate::call_camera::{self, Camera, CameraError, Cameras};
use crate::call_chat::{Chat, ChatMessage};
use crate::call_people::{self, Guest, Person, Roster};
use crate::chrome;
use crate::images::Images;
use crate::keys;
use crate::permissions;
use crate::root::ShowMain;
use crate::screen::{self, End, Share};
use crate::settings::{CallAudio, CallCamera, Settings};
use crate::theme::{
  self, ACCENT, ACCENT_BG, BG, BORDER, FIELD, FONT_LG, FONT_MD, FONT_SM, FONT_XS, GREEN, HANGUP, MUTED, OFF_BG,
  RADIUS_MD, RADIUS_SM, RADIUS_XL, ROW_GAP, TEXT, Tone, WHITE, rgb,
};
use crate::ui::{Icon, avatar, icon, steady_label, switch};
use crate::util;

/// How long a closing call window waits for the call to say it is over before it goes anyway.
const LEAVE: Duration = Duration::from_secs(3);
/// How long a chat message may take to come back from Meet before it counts as not sent.
const SEND: Duration = Duration::from_secs(8);
/// How often the microphone's meter is read.
const METER: Duration = Duration::from_millis(100);
/// A person's picture on the stage, where nobody shares a screen.
const TILE_SIZE: f32 = 72.0;
/// A person's camera on the stage, in their picture's place.
const CAMERA_TILE: (f32, f32) = (256.0, 144.0);

const TOP_BAR_HEIGHT: f32 = 44.0;
const CONTROLS_HEIGHT: f32 = 68.0;
/// The chat panel takes this share of the window's width, within these limits.
const CHAT_SHARE: f32 = 0.3;
const CHAT_WIDTH: std::ops::RangeInclusive<f32> = 240.0..=360.0;
/// A person's picture in the top bar, and the room it takes with the glow around it while they speak.
const PERSON_SIZE: f32 = 24.0;
const PERSON_SLOT: f32 = 38.0;
/// What the rest of the top bar takes of the window's width: the pictures get what is left.
const PEOPLE_RESERVED: f32 = 600.0;
/// The widest the control buttons get, side by side: what is left of the bar beside them can show a message.
const CONTROLS_WIDTH: f32 = 460.0;
/// A message's preview beside the controls needs at least this much room.
const PREVIEW_MIN_WIDTH: f32 = 140.0;
/// The name of a control beside the buttons needs at least this much room; with less, only its key shows.
const HINT_MIN_WIDTH: f32 = 168.0;
/// The key context of a call window while the app draws the call's controls: their keys (`keys::call`) are live
/// in it.
pub const KEY_CONTEXT: &str = "Call";

actions!(
  call,
  [
    ToggleMic,
    ToggleAudio,
    ToggleCamera,
    ShareScreen,
    ToggleHand,
    ToggleNotes,
    ToggleChat,
    LeaveCall
  ]
);

/// A button of the call's controls.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
  Mic,
  /// The Audio panel: which microphone and speaker, and how the voice is processed.
  Audio,
  Camera,
  Share,
  Hand,
  /// Gemini takes notes of the meeting.
  Notes,
  Chat,
  Leave,
}

impl Control {
  pub const ALL: [Self; 8] = [
    Self::Mic,
    Self::Audio,
    Self::Camera,
    Self::Share,
    Self::Hand,
    Self::Notes,
    Self::Chat,
    Self::Leave,
  ];

  /// The key that presses it.
  pub const fn keys(self) -> &'static str {
    match self {
      Self::Mic => keys::call::MIC,
      Self::Audio => keys::call::AUDIO,
      Self::Camera => keys::call::CAMERA,
      Self::Share => keys::call::SHARE,
      Self::Hand => keys::call::HAND,
      Self::Notes => keys::call::NOTES,
      Self::Chat => keys::call::CHAT,
      Self::Leave => keys::call::LEAVE,
    }
  }

  /// The action its key sends.
  pub fn action(self) -> Box<dyn Action> {
    match self {
      Self::Mic => Box::new(ToggleMic),
      Self::Audio => Box::new(ToggleAudio),
      Self::Camera => Box::new(ToggleCamera),
      Self::Share => Box::new(ShareScreen),
      Self::Hand => Box::new(ToggleHand),
      Self::Notes => Box::new(ToggleNotes),
      Self::Chat => Box::new(ToggleChat),
      Self::Leave => Box::new(LeaveCall),
    }
  }

  /// What a press does now.
  fn label(self, state: CallState, chat_shown: bool, audio_shown: bool) -> &'static str {
    match self {
      Self::Mic if state.mic => tr!("call.mic_off"),
      Self::Mic => tr!("call.mic_on"),
      Self::Audio if audio_shown => tr!("call.hide_audio"),
      Self::Audio => tr!("call.show_audio"),
      Self::Camera if state.camera => tr!("call.camera_off"),
      Self::Camera => tr!("call.camera_on"),
      Self::Share if state.presenting => tr!("call.stop_presenting"),
      Self::Share => tr!("call.share_screen"),
      Self::Hand if state.hand => tr!("call.lower_hand"),
      Self::Hand => tr!("call.raise_hand"),
      Self::Notes if state.notes => tr!("call.notes.active"),
      Self::Notes => tr!("call.notes.take"),
      Self::Chat if chat_shown => tr!("call.hide_chat"),
      Self::Chat => tr!("call.show_chat"),
      Self::Leave => tr!("call.leave"),
    }
  }
}

impl AudioError {
  fn message(self) -> SharedString {
    match self {
      Self::Permission => tr!("call.audio.permission").into(),
      Self::NoUnit => tr!("call.audio.no_unit").into(),
      Self::CreateUnit(status) => tr!("call.audio.create_unit", status = status).into(),
      Self::StartUnit(status) => tr!("call.audio.start_unit", status = status).into(),
      Self::StartMic(status) => tr!("call.audio.start_mic", status = status).into(),
      Self::ChooseMic(status) => tr!("call.audio.choose_mic", status = status).into(),
      Self::ChooseSpeaker(status) => tr!("call.audio.choose_speaker", status = status).into(),
      Self::MicFormat(status) => tr!("call.audio.mic_format", status = status).into(),
      Self::SpeakerFormat(status) => tr!("call.audio.speaker_format", status = status).into(),
      Self::Capture(status) => tr!("call.audio.capture", status = status).into(),
      Self::Playback(status) => tr!("call.audio.playback", status = status).into(),
    }
  }
}

impl CameraError {
  fn message(&self) -> SharedString {
    match self {
      Self::Missing => tr!("call.camera.missing").into(),
      Self::Open(error) => tr!("call.camera.open", error = error).into(),
      Self::Busy => tr!("call.camera.busy").into(),
      Self::NoVideo => tr!("call.camera.video").into(),
    }
  }
}

/// What the notification of a chat message is filed under, before the meeting's code: a click on it comes back
/// with this key (`show_chat`).
const CHAT_KEY: &str = "meet-chat/";
/// What the notification of someone asking to be let in is filed under: a click on it brings the call forward.
const DOOR_KEY: &str = "meet-door/";
/// The height of the line that says someone asks to be let in.
const GUEST_HEIGHT: f32 = 48.0;

/// The open call windows, where a clicked chat notification finds its call.
#[derive(Default)]
struct Calls(Vec<(AnyWindowHandle, WeakEntity<CallView>)>);

impl Global for Calls {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
  /// Before the call says the user is in.
  Joining,
  Call,
}

/// How the user's side of the call is.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CallState {
  phase: Phase,
  /// The microphone is on.
  mic: bool,
  /// The camera is on.
  camera: bool,
  hand: bool,
  /// Gemini is taking notes of the meeting, whoever asked it to.
  notes: bool,
  /// The meeting is being transcribed.
  transcript: bool,
  /// The user is sharing their screen.
  presenting: bool,
  /// How loud the microphone is right now, 0 (silent or muted) to 4.
  voice: u8,
}

struct CallView {
  call: Call,
  /// The microphone and the speaker. `None` in the demo, which is silent, and when they could not be opened.
  audio: Option<Audio>,
  /// Compare retries by the failing operation, not its message in the Audio panel.
  audio_error: Option<(AudioError, SharedString)>,
  /// The audio settings `audio` was opened with.
  audio_choice: CallAudio,
  /// The devices `audio` was opened on, or none after it could not be opened: when the call's route is another
  /// (headphones connected or gone, the system's output changed), the devices are opened again.
  route: Route,
  /// macOS was asked to let the app hear the microphone and has not answered: the devices open again once it
  /// says yes.
  mic_asked: bool,
  /// The meeting link as shared in the chat.
  url: String,
  code: SharedString,
  /// The link was just copied: the copy button says so for a moment.
  copied: bool,
  _copied_reset: Option<Task<()>>,
  state: CallState,
  /// The window's own focus, so the keys of the controls work with no field in focus.
  focus: FocusHandle,
  /// The control the pointer is on: the bar names it and its key beside the buttons.
  hint: Option<Control>,
  chat: Chat,
  /// The chat panel is showing beside the stage.
  chat_shown: bool,
  /// The Audio panel is showing beside the stage, in the chat panel's place.
  audio_shown: bool,
  /// The Notes panel is shown beside the stage.
  notes_shown: bool,
  /// The Notes panel's switch: the transcript starts, or stops, with the notes.
  notes_transcript: bool,
  /// The Notes panel asks whether the notes should really stop.
  notes_stopping: bool,
  /// The microphones and speakers this Mac has, read while the Audio panel shows.
  devices: Devices,
  /// The Audio panel's open select box, by its stable catalog key.
  device_list: Option<&'static str>,
  /// How many of the chat's messages the panel has shown: the ones after them count on the chat button.
  chat_seen: usize,
  roster: Roster,
  /// Who is in the call and what they are doing, from `roster`.
  people: Vec<Person>,
  /// The microphone hears the user speak.
  speaking: bool,
  /// The pictures of the call, each under the device that sends it and as last decoded: the screens people
  /// share and their cameras.
  pictures: Vec<(String, Arc<RenderImage>)>,
  /// The room the stage has, in device pixels, and how many of those a point is, as last drawn.
  stage: (u32, u32),
  scale: f32,
  /// Redraws when a person's picture arrives.
  _images: Subscription,
  chat_scroll: ScrollHandle,
  draft: Entity<TextareaState>,
  /// The text on its way to Meet: the field keeps it until the call tells of the message.
  sending: Option<String>,
  _send_timeout: Option<Task<()>>,
  /// The last message did not go: the panel says so until the draft changes.
  send_failed: bool,
  /// A message that came while the panel was closed, shown beside the controls for a moment.
  preview: Option<usize>,
  _preview_reset: Option<Task<()>>,
  /// The notifications posted for messages that came while the window was in the background.
  notified: Vec<String>,
  /// The screen share, from the macOS picker to its end, with the tasks that pass its pictures to the call and
  /// hear its end.
  share: Option<(Share, Task<()>, Task<()>)>,
  /// The cameras there are, for the panel.
  cameras: Cameras,
  /// The camera `camera` was asked for: the chosen one, or none for the system's own.
  camera_choice: Option<String>,
  /// The camera, while it is on, with the task that shows the user their own picture.
  camera: Option<(Camera, Task<()>)>,
  /// The user's own camera as they see it, mirrored.
  mirror: Option<Arc<RenderImage>>,
  /// macOS was asked to let the app see the camera and has not answered: the camera goes on once it says yes.
  camera_asked: bool,
  /// Why the camera is not on, said on the stage until the next press of its button.
  camera_error: Option<SharedString>,
  /// Meet refused to have Gemini take notes, until the next try.
  notes_refused: bool,
  /// This call's place as the live one, which the MCP tools read and act on.
  live: live::Registration,
  _events: Task<()>,
  _pictures: Task<()>,
  _asks: Task<()>,
  _meter: Task<()>,
  /// Opens the devices again when the audio settings change.
  _settings: Subscription,
  _draft: Subscription,
  /// Redraws the bar when the main window closes or opens again, for the button that opens it.
  _main: Subscription,
  /// The call is being left and the window goes when this ends: see `close`.
  closing: Option<Task<()>>,
}

/// The size a picture of `size` is drawn at in `room`, both in device pixels: `None` when it fits as it is, or
/// nearly. A bigger one is made smaller here, with a filter that keeps text readable: drawn as it comes, GPUI
/// would skip pixels, and a shared Retina screen reads jagged.
fn fitted(size: (u32, u32), room: (u32, u32)) -> Option<(u32, u32)> {
  if size.0 == 0 || size.1 == 0 || room.0 == 0 || room.1 == 0 {
    return None;
  }
  let scale = (f64::from(room.0) / f64::from(size.0)).min(f64::from(room.1) / f64::from(size.1));
  // Close to its own size the picture stays as it came: a filter would only soften it.
  if scale > 0.9 {
    return None;
  }
  let side = |length: u32| (f64::from(length) * scale).round().max(1.) as u32;
  Some((side(size.0), side(size.1)))
}

/// A decoded picture as GPUI draws one, made to fit `room` (device pixels) when it is bigger. Its bytes are
/// already in the order GPUI keeps them.
fn render_image(picture: Picture, room: (u32, u32)) -> Option<Arc<RenderImage>> {
  let mut pixels = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)?;
  if let Some((width, height)) = fitted((picture.width, picture.height), room) {
    pixels = image::imageops::resize(&pixels, width, height, image::imageops::FilterType::CatmullRom);
  }
  Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// The meeting's code, the last part of its link's path.
fn code_of(url: &str) -> String {
  url
    .split(['?', '#'])
    .next()
    .unwrap_or_default()
    .trim_end_matches('/')
    .rsplit('/')
    .next()
    .unwrap_or_default()
    .to_string()
}

impl CallView {
  fn new(url: &str, call: Call, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let events = call.events().clone();
    let events = cx.spawn_in(window, async move |this, cx| {
      while let Ok(event) = events.recv_async().await {
        cx.update(|window, cx| this.update(cx, |this, cx| this.on_event(event, window, cx)))
          .ok();
      }
    });
    let pictures = call.pictures().clone();
    let pictures = cx.spawn_in(window, async move |this, cx| {
      while let Ok(picture) = pictures.recv_async().await {
        let device = picture.device.clone();
        let Ok(room) = this.update(cx, |this, _| this.room(&device)) else {
          break;
        };
        // Off the main thread: a Retina screen is millions of pixels to filter.
        let image = cx.background_executor().spawn(async move { render_image(picture, room) }).await;
        let Some(image) = image else {
          continue;
        };
        cx.update(|window, cx| this.update(cx, |this, cx| this.show(device, image, window, cx)))
          .ok();
      }
    });
    let (live, asked) = live::register();
    let asks = cx.spawn_in(window, async move |this, cx| {
      while let Ok(ask) = asked.recv_async().await {
        cx.update(|window, cx| this.update(cx, |this, cx| this.on_ask(ask, window, cx)))
          .ok();
      }
    });
    let meter = cx.spawn(async move |this, cx| {
      let mut tick = 0u32;
      loop {
        cx.background_executor().timer(METER).await;
        tick = tick.wrapping_add(1);
        if this.update(cx, |this, cx| this.on_meter(tick, cx)).is_err() {
          break;
        }
      }
    });

    let state = CallState {
      phase: Phase::Joining,
      mic: true,
      camera: false,
      hand: false,
      notes: false,
      transcript: false,
      presenting: false,
      voice: 0,
    };
    let draft = cx.new(|cx| {
      TextareaState::new(window, cx)
        .auto_grow(1, 5)
        .submit_on_enter(true)
        .placeholder(tr!("call.chat.placeholder"))
    });
    let draft_events = cx.subscribe_in(&draft, window, |this, _, event: &InputEvent, _, cx| match event {
      InputEvent::Change if this.send_failed => {
        this.send_failed = false;
        cx.notify();
      },
      InputEvent::PressEnter { shift: false, .. } => this.send_chat(cx),
      _ => {},
    });
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    // The window's own close button: the call is left first, and `close` takes the window away.
    let view = cx.weak_entity();
    window.on_window_should_close(cx, move |window, cx| {
      view.update(cx, |this, cx| this.close(window, cx)).is_err()
    });
    let mut this = Self {
      call,
      audio: None,
      audio_error: None,
      audio_choice: CallAudio::default(),
      route: Route::default(),
      mic_asked: false,
      focus,
      hint: None,
      roster: Roster::default(),
      people: Vec::new(),
      speaking: false,
      pictures: Vec::new(),
      stage: (0, 0),
      scale: 1.,
      _images: cx.observe(&cx.global::<Images>().tick().clone(), |_, _, cx| cx.notify()),
      closing: None,
      url: url.to_string(),
      code: code_of(url).into(),
      copied: false,
      _copied_reset: None,
      state,
      chat: Chat::default(),
      chat_shown: false,
      audio_shown: false,
      notes_shown: false,
      notes_transcript: true,
      notes_stopping: false,
      devices: Devices::default(),
      device_list: None,
      chat_seen: 0,
      chat_scroll: ScrollHandle::new(),
      draft,
      sending: None,
      _send_timeout: None,
      send_failed: false,
      preview: None,
      _preview_reset: None,
      notified: Vec::new(),
      share: None,
      cameras: Cameras::default(),
      camera_choice: None,
      camera: None,
      mirror: None,
      camera_asked: false,
      camera_error: None,
      notes_refused: false,
      live,
      _events: events,
      _pictures: pictures,
      _asks: asks,
      _meter: meter,
      _settings: cx.observe_global::<Settings>(|this, cx| {
        let settings = cx.global::<Settings>();
        let (audio, no_camera, camera) = (
          settings.call_audio != this.audio_choice,
          settings.call_camera == CallCamera::AlwaysOff,
          settings.camera.clone(),
        );
        if audio {
          this.start_audio(cx);
        }
        if this.camera.is_some() {
          if no_camera {
            this.set_camera(false, cx);
          } else if camera != this.camera_choice {
            // Another camera was chosen: the call goes on sending, from that one.
            this.camera = None;
            this.open_camera(cx);
          }
        }
        this.publish(cx);
        cx.notify();
      }),
      _draft: draft_events,
      _main: cx.observe_global::<crate::Main>(|_, cx| cx.notify()),
    };
    this.start_audio(cx);
    this.publish(cx);
    this
  }

  /// Opens the microphone and the speaker as the settings say, in place of the ones that were open.
  fn start_audio(&mut self, cx: &mut Context<Self>) {
    // A call being left opens nothing again, whatever answer or change comes late.
    if self.closing.is_some() {
      return;
    }
    // The old unit goes before the new one opens the same devices.
    self.audio = None;
    let failed = self.audio_error.take();
    self.audio_choice = cx.global::<Settings>().call_audio.clone();
    // The demo's call is silent, and where it is shown there may be no devices at all.
    if gchat_core::demo_mode() {
      return;
    }
    match permissions::microphone() {
      permissions::Status::Allowed => {},
      permissions::Status::NotAsked => {
        permissions::request_microphone();
        self.mic_asked = true;
      },
      permissions::Status::Denied => {
        self.audio_error = Some((AudioError::Permission, AudioError::Permission.message()));
      },
    }
    // Read before the unit opens, so a change while it opens is seen on the next tick.
    let route = call_audio::route(&self.audio_choice);
    match Audio::start(&self.audio_choice, self.call.microphone().clone(), self.call.speaker().clone()) {
      Ok(audio) => {
        self.audio = Some(audio);
        self.route = route;
      },
      Err(error) => {
        // No route is kept, so the next tick tries again: a device that just connected may not be ready yet.
        self.route = Route::default();
        if failed.as_ref().is_some_and(|(previous, _)| *previous == error) {
          self.audio_error = failed;
        } else {
          tracing::warn!("call audio: {error:?}");
          self.audio_error = Some((error, error.message()));
        }
      },
    }
    cx.notify();
  }

  /// A tick of the meter: how loud the microphone is, and now and then what else may have changed outside the
  /// app (macOS's answer about the microphone, the devices plugged in).
  fn on_meter(&mut self, tick: u32, cx: &mut Context<Self>) {
    let heard = self.audio.as_ref().filter(|_| self.state.mic);
    let voice = heard.map_or(0, Audio::voice);
    let speaking = heard.is_some_and(Audio::speaking);
    if speaking != self.speaking {
      self.speaking = speaking;
      self.refresh(cx);
    }
    if voice != self.state.voice {
      self.state.voice = voice;
      cx.notify();
    }
    if !tick.is_multiple_of(10) {
      return;
    }
    if self.mic_asked && permissions::microphone() != permissions::Status::NotAsked {
      self.mic_asked = false;
      self.start_audio(cx);
    } else if !gchat_core::demo_mode() && self.closing.is_none() && call_audio::route(&self.audio_choice) != self.route
    {
      // Headphones connected or went, the chosen device was unplugged or is back, or the system's own input or
      // output changed: the unit keeps the devices it was opened with, so it is opened again on the new ones.
      tracing::info!("call audio: the devices changed, opening them again");
      self.start_audio(cx);
    }
    if self.camera_asked && permissions::camera() != permissions::Status::NotAsked {
      self.camera_asked = false;
      if permissions::camera() == permissions::Status::Allowed {
        self.set_camera(true, cx);
      }
    }
    if self.audio_shown {
      let (devices, cameras) = (call_audio::devices(), call_camera::cameras());
      if devices != self.devices || cameras != self.cameras {
        self.devices = devices;
        self.cameras = cameras;
        cx.notify();
      }
    }
  }

  /// Something the call told.
  fn on_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
    match event {
      Event::Joined(device) => {
        self.roster.joined(device);
        self.state.phase = Phase::Call;
        if cx.global::<Settings>().call_camera == CallCamera::StartOn {
          self.set_camera(true, cx);
        }
      },
      Event::Changed(Change::Message { name, device, person, text, seconds }) => {
        let sender = if self.roster.is_own(&device) {
          ""
        } else {
          person.as_str()
        };
        self.on_message(&name, sender, &text, seconds, window, cx);
      },
      Event::Changed(change) => {
        if let Change::Transcript { on, .. } = &change {
          self.state.transcript = *on;
        }
        if let Change::Notes { on, .. } = &change {
          self.state.notes = *on;
        }
        let hand = self.roster.own_hand();
        let waiting = self.roster.waiting().len();
        self.roster.apply(&change);
        // Someone new asks to be let in: said aloud when the user is not looking at the call.
        if let Some(guest) = self.roster.waiting().get(waiting).cloned() {
          self.knocked(&guest, window, cx);
        }
        // The hand follows the call where the call says otherwise: someone else can lower it.
        if self.roster.own_hand() != hand {
          self.state.hand = !hand;
        }
        self.prune(window, cx);
      },
      Event::NotesRefused => self.notes_refused = true,
      Event::Speaking(devices) => self.roster.speaking(devices),
      Event::Sharing(screen) => {
        self.state.presenting = screen.is_some();
        if screen.is_none() {
          self.share = None;
        }
        self.roster.sharing(screen);
      },
      Event::Ended(error) => {
        // A meeting that could not be joined here has Google's whole page in the browser.
        if self.state.phase == Phase::Joining
          && self.closing.is_none()
          && let Some(error) = error
        {
          tracing::warn!("the meeting could not be joined in the app: {error}");
          cx.open_url(&self.url);
        }
        window.remove_window();
        return;
      },
    }
    self.refresh(cx);
  }

  /// Works the people out again and tells the live call's readers.
  fn refresh(&mut self, cx: &mut Context<Self>) {
    // What the window knows of the user themselves; a muted microphone is not heard, whatever it picks up.
    let mine = [
      (Mark::Speaking, self.speaking && self.state.mic),
      (Mark::Muted, !self.state.mic),
      (Mark::Hand, self.state.hand),
      (Mark::Presenting, self.state.presenting),
      (Mark::Camera, self.state.camera),
    ];
    let mine: Vec<Mark> = mine.into_iter().filter_map(|(mark, on)| on.then_some(mark)).collect();
    self.people = self.roster.people(&mine);
    self.publish(cx);
    cx.notify();
  }

  /// Says what the call looks like now to whoever reads the live call (the MCP tools).
  fn publish(&self, cx: &App) {
    self.live.set(live::Status {
      code: self.code.to_string(),
      joined: self.state.phase == Phase::Call,
      no_camera: cx.global::<Settings>().call_camera == CallCamera::AlwaysOff,
      notes: self.state.notes,
      transcript: self.state.transcript,
      waiting: self
        .roster
        .waiting()
        .iter()
        .map(|guest| live::Guest {
          id: guest.id.to_string(),
          name: guest.name.to_string(),
        })
        .collect(),
      people: self
        .people
        .iter()
        .map(|person| live::Person {
          name: person.name.to_string(),
          me: person.me,
          marks: person.marks.clone(),
        })
        .collect(),
      messages: self
        .chat
        .messages
        .iter()
        .map(|message| (message.sender.to_string(), message.text.to_string()))
        .collect(),
    });
  }

  /// Something asked of the call from outside the window: it presses the same controls.
  fn on_ask(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
    match ask {
      Ask::Mute(muted) => self.set_mic(!muted, cx),
      Ask::Hand(raised) => self.set_hand(raised, cx),
      Ask::Notes { on, transcript } => self.set_notes(on, transcript, cx),
      Ask::Camera(on) => self.set_camera(on, cx),
      Ask::Say(text) => self.call.say(&text),
      // Only someone still at the door: the answer was for them, not for whoever knocks next.
      Ask::Admit(device, admit) => {
        if self.roster.waiting().iter().any(|guest| guest.id.as_ref() == device) {
          self.call.admit(&device, admit);
        }
      },
      Ask::Leave => self.close(window, cx),
    }
  }

  /// Someone asks to be let in while the call's window is in the background: a notification says so, unless do
  /// not disturb is on. A click on it brings the window forward, where the line with Admit and Deny is.
  fn knocked(&mut self, guest: &Guest, window: &Window, cx: &App) {
    if window.is_window_active() || crate::status::quiet(cx) {
      return;
    }
    let thread = format!("{DOOR_KEY}{}", self.code);
    let id = format!("{thread}/{}", guest.id);
    let sound = cx.global::<Settings>().sound.resolved();
    crate::notify::post(
      &id,
      &thread,
      &guest.name,
      Some(tr!("call.meeting")),
      tr!("call.guest.notification"),
      sound,
    );
    self.notified.push(id);
  }

  /// The line of someone who asks to be let in: who, and the buttons that admit and deny them.
  fn guest(guest: &Guest, images: &Images, cx: &mut Context<Self>) -> Div {
    let url = (!guest.avatar.is_empty()).then_some(guest.avatar.as_ref());
    let button = |id: &'static str, label: &'static str, background: Tone, foreground: Tone, admit: bool| {
      let device = guest.id.clone();
      div()
        .id(ElementId::Name(format!("{id}-{}", guest.id).into()))
        .px_3()
        .py_1()
        .rounded_full()
        .bg(rgb(background))
        .text_size(FONT_SM)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(foreground))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .on_click(cx.listener(move |this, _, _, _| this.call.admit(&device, admit)))
        .child(label)
    };
    let (deny, admit) = (
      button("deny", tr!("call.guest.deny"), FIELD, TEXT, false),
      button("admit", tr!("call.guest.admit"), ACCENT, BG, true),
    );
    h_flex()
      .h(px(GUEST_HEIGHT))
      .w_full()
      .flex_shrink_0()
      .px_4()
      .gap_3()
      .items_center()
      .border_b_1()
      .border_color(rgb(BORDER))
      .child(avatar(images, cx, url, None, &guest.name, 28.))
      .child(
        h_flex()
          .flex_1()
          .min_w_0()
          .gap_1()
          .text_size(FONT_MD)
          .child(
            div()
              .min_w_0()
              .truncate()
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(rgb(TEXT))
              .child(guest.name.clone()),
          )
          .child(div().flex_shrink_0().text_color(rgb(MUTED)).child(tr!("call.guest.request"))),
      )
      .child(deny)
      .child(admit)
  }

  fn set_mic(&mut self, on: bool, cx: &mut Context<Self>) {
    if self.state.mic != on {
      self.state.mic = on;
      self.call.mute(!on);
      self.refresh(cx);
    }
  }

  /// Has Gemini take notes, or stop. The button follows the call: it lights once Meet says notes are taken.
  fn set_notes(&mut self, on: bool, transcript: bool, cx: &mut Context<Self>) {
    self.notes_refused = false;
    if self.state.notes != on {
      self.call.take_notes(on, transcript);
    }
    self.refresh(cx);
  }

  fn set_hand(&mut self, raised: bool, cx: &mut Context<Self>) {
    if self.state.hand != raised {
      self.state.hand = raised;
      self.call.raise_hand(raised);
      self.refresh(cx);
    }
  }

  /// The room the picture `device` sends is drawn in, in device pixels: a shared screen has the stage, split
  /// between the screens there are; a camera has its tile.
  fn room(&self, device: &str) -> (u32, u32) {
    let screens = self.roster.screens();
    if screens.contains(&device) {
      let count = u32::try_from(screens.len()).unwrap_or(1).max(1);
      return (self.stage.0 / count, self.stage.1);
    }
    let side = |length: f32| (length * self.scale).round() as u32;
    (side(CAMERA_TILE.0), side(CAMERA_TILE.1))
  }

  /// Shows the newest picture `device` sent. The one it replaces is given back to GPUI, which would keep every
  /// picture it ever drew.
  fn show(&mut self, device: String, picture: Arc<RenderImage>, window: &mut Window, cx: &mut Context<Self>) {
    // A picture that was still on its way when its screen or camera went off.
    if !self.roster.shows(&device) {
      return;
    }
    if let Some((_, shown)) = self.pictures.iter_mut().find(|(sender, _)| *sender == device) {
      cx.drop_image(std::mem::replace(shown, picture), Some(window));
    } else {
      self.pictures.push((device, picture));
    }
    cx.notify();
  }

  /// Takes away the pictures of screens and cameras that went off.
  fn prune(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pictures)
      .into_iter()
      .partition(|(device, _)| self.roster.shows(device));
    self.pictures = kept;
    for (_, picture) in gone {
      cx.drop_image(picture, Some(window));
    }
  }

  fn picture(&self, device: &str) -> Option<&Arc<RenderImage>> {
    self
      .pictures
      .iter()
      .find(|(sender, _)| sender == device)
      .map(|(_, picture)| picture)
  }

  /// A chat message the call told of; `sender` is empty for the user's own. While the panel shows, every
  /// message counts as seen and the newest one is scrolled to. A message from someone else that the user is not
  /// looking at is announced.
  fn on_message(
    &mut self,
    name: &str,
    sender: &str,
    text: &str,
    seconds: u64,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let micros = i64::try_from(seconds).unwrap_or_default().saturating_mul(1_000_000);
    // The time of day, as Meet's own chat writes it: a call's chat is short-lived.
    let time = util::clock_text(&util::local(micros), crate::clock::is_24_hour());
    if !self.chat.push(name, sender, time, text) {
      return;
    }
    // The user's own message is back: it went.
    if sender.is_empty() && self.sending.as_deref() == Some(text.trim()) {
      self.sending = None;
      self._send_timeout = None;
      if self.draft.read(cx).value().trim() == text.trim() {
        self.draft.update(cx, |state, cx| state.set_value("", window, cx));
      }
    }
    let index = self.chat.messages.len() - 1;
    let watched = self.chat_shown && window.is_window_active();
    if !sender.is_empty() && !watched {
      self.announce(index, window, cx);
    }
    if self.chat_shown {
      self.see_chat();
    }
  }

  /// Tells the user about the message at `index`: beside the controls for a moment while the window is the
  /// active one, as a notification otherwise, unless do not disturb is on.
  fn announce(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
    if window.is_window_active() {
      self.preview = Some(index);
      self._preview_reset = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
        this
          .update(cx, |this, cx| {
            this.preview = None;
            cx.notify();
          })
          .ok();
      }));
      return;
    }
    if crate::status::quiet(cx) {
      return;
    }
    let message = &self.chat.messages[index];
    let thread = format!("{CHAT_KEY}{}", self.code);
    let id = format!("{thread}/{index}");
    let sound = cx.global::<Settings>().sound.resolved();
    crate::notify::post(&id, &thread, &message.sender, Some(tr!("call.meeting")), &message.text, sound);
    self.notified.push(id);
  }

  /// The panel shows the chat up to its newest message: nothing is left to announce.
  fn see_chat(&mut self) {
    self.chat_seen = self.chat.messages.len();
    self.chat_scroll.scroll_to_bottom();
    self.preview = None;
    if !self.notified.is_empty() {
      crate::notify::clear(&self.notified);
      self.notified.clear();
    }
  }

  /// Shows or hides the Audio panel, which takes the chat panel's place.
  fn toggle_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.notes_shown = false;
    if self.chat_shown {
      self.toggle_chat(window, cx);
    }
    self.audio_shown.toggle();
    if self.audio_shown {
      self.devices = call_audio::devices();
      self.cameras = call_camera::cameras();
    }
    cx.notify();
  }

  fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.audio_shown = false;
    self.notes_shown = false;
    self.chat_shown.toggle();
    if self.chat_shown {
      self.see_chat();
      self.draft.update(cx, |state, cx| state.focus(window, cx));
    } else {
      // The field goes with the panel: the keyboard goes back to the window, for the controls' keys.
      window.focus(&self.focus, cx);
    }
    cx.notify();
  }

  /// A control was pressed, by its button or its key.
  fn press(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
    match control {
      Control::Mic => self.set_mic(!self.state.mic, cx),
      Control::Audio => self.toggle_audio(window, cx),
      Control::Camera => self.set_camera(!self.state.camera, cx),
      Control::Share => self.toggle_share(cx),
      Control::Hand => self.set_hand(!self.state.hand, cx),
      Control::Notes => self.toggle_notes(window, cx),
      Control::Chat => self.toggle_chat(window, cx),
      Control::Leave => self.close(window, cx),
    }
  }

  /// Turns the camera on or off. On, the call gets its pictures and the user sees their own, mirrored, in their
  /// tile; the first time, macOS asks whether the app may see the camera, and the camera goes on with its yes.
  fn set_camera(&mut self, on: bool, cx: &mut Context<Self>) {
    self.camera_error = None;
    if !on {
      if self.camera.take().is_some() {
        self.call.camera_off();
      }
      self.state.camera = false;
      self.camera_asked = false;
      if let Some(old) = self.mirror.take() {
        cx.drop_image(old, None);
      }
      self.refresh(cx);
      return;
    }
    if self.camera.is_some() || self.closing.is_some() || cx.global::<Settings>().call_camera == CallCamera::AlwaysOff {
      return;
    }
    // The demo's call has nobody to show a camera to, and where it is shown there may be none.
    if gchat_core::demo_mode() {
      self.state.camera = true;
      self.refresh(cx);
      return;
    }
    match permissions::camera() {
      permissions::Status::Allowed => {},
      permissions::Status::NotAsked => {
        permissions::request_camera();
        self.camera_asked = true;
        return;
      },
      permissions::Status::Denied => {
        self.camera_error = Some(tr!("call.camera.permission").into());
        cx.open_url(crate::settings_view::CAMERA_PANE);
        cx.notify();
        return;
      },
    }
    self.open_camera(cx);
  }

  /// Opens the chosen camera and gives the call its pictures, in place of the camera there was.
  fn open_camera(&mut self, cx: &mut Context<Self>) {
    if self.closing.is_some() {
      return;
    }
    self.camera_choice = cx.global::<Settings>().camera.clone();
    // One picture of slack each way: the camera skips what the call or the window has not taken.
    let (frame_tx, frame_rx) = flume::bounded(1);
    let (mirror_tx, mirror_rx) = flume::bounded::<Picture>(1);
    let camera = match Camera::start(self.camera_choice.as_deref(), frame_tx, mirror_tx) {
      Ok(camera) => camera,
      Err(error) => {
        tracing::warn!("call camera: {error:?}");
        // The camera this one was to replace is gone too.
        self.set_camera(false, cx);
        self.camera_error = Some(error.message());
        return;
      },
    };
    self.call.camera(frame_rx);
    let mirror = cx.spawn(async move |this, cx| {
      while let Ok(picture) = mirror_rx.recv_async().await {
        let Ok(room) = this.update(cx, |this, _| this.room("")) else {
          break;
        };
        let image = cx.background_executor().spawn(async move { render_image(picture, room) }).await;
        let shown = this.update(cx, |this, cx| {
          // A picture that was on its way when the camera went off.
          if this.camera.is_some() {
            // The picture it replaces goes back to GPUI, which would keep every one it drew.
            if let Some(old) = std::mem::replace(&mut this.mirror, image) {
              cx.drop_image(old, None);
            }
            cx.notify();
          }
        });
        if shown.is_err() {
          break;
        }
      }
    });
    self.camera = Some((camera, mirror));
    self.state.camera = true;
    self.refresh(cx);
  }

  /// Starts sharing a screen, from the macOS picker, or stops the share there is. The call hears of the share
  /// with its first picture, so a picker closed without a choice shares nothing.
  fn toggle_share(&mut self, cx: &mut Context<Self>) {
    if self.share.take().is_some() || self.state.presenting {
      self.call.stop_sharing();
      return;
    }
    // The demo's call answers a share by itself: no picker, and no screen captured.
    if gchat_core::demo_mode() {
      self.call.share(flume::bounded(1).1);
      return;
    }
    if !screen::available() {
      return;
    }
    // One picture of slack: the capture skips pictures the call has not taken instead of piling them up.
    let (frame_tx, frame_rx) = flume::bounded(1);
    let (end_tx, end_rx) = flume::unbounded();
    let share = Share::pick(frame_tx, end_tx);
    let frames = cx.spawn(async move |this, cx| {
      let Ok(mut screen) = frame_rx.recv_async().await else {
        return;
      };
      let (screen_tx, screen_rx) = flume::bounded(1);
      if this.update(cx, |this, _| this.call.share(screen_rx)).is_err() {
        return;
      }
      while screen_tx.send_async(screen).await.is_ok() {
        let Ok(next) = frame_rx.recv_async().await else {
          return;
        };
        screen = next;
      }
    });
    let ended = cx.spawn(async move |this, cx| {
      let Ok(End::Cancelled | End::Stopped) = end_rx.recv_async().await else {
        return;
      };
      this
        .update(cx, |this, cx| {
          this.share = None;
          this.call.stop_sharing();
          cx.notify();
        })
        .ok();
    });
    self.share = Some((share, frames, ended));
  }

  /// Makes `button` the one of `control`: a click presses it, and while the pointer is on it the bar says its name
  /// and key beside the buttons.
  fn named(button: Stateful<Div>, control: Control, cx: &mut Context<Self>) -> Stateful<Div> {
    button
      .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
        if *hovered {
          this.hint = Some(control);
        } else if this.hint == Some(control) {
          this.hint = None;
        }
        cx.notify();
      }))
      .on_click(cx.listener(move |this, _, window, cx| this.press(control, window, cx)))
  }

  /// Sends what the field holds to the call's chat. The text stays in the field until the call tells of the
  /// message (`on_message`), or for `SEND` at most.
  fn send_chat(&mut self, cx: &mut Context<Self>) {
    if self.sending.is_some() {
      return;
    }
    let text = self.draft.read(cx).value().trim().to_string();
    if text.is_empty() {
      return;
    }
    self.call.say(&text);
    self.sending = Some(text);
    self.send_failed = false;
    self._send_timeout = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(SEND).await;
      this
        .update(cx, |this, cx| {
          if this.sending.take().is_some() {
            this.send_failed = true;
            cx.notify();
          }
        })
        .ok();
    }));
    cx.notify();
  }

  /// The text of a message, with its links to click.
  fn chat_text(index: usize, message: &ChatMessage) -> AnyElement {
    if message.links.is_empty() {
      return message.text.clone().into_any_element();
    }
    let style = HighlightStyle {
      color: Some(rgb(ACCENT).into()),
      underline: Some(UnderlineStyle {
        thickness: px(1.),
        color: None,
        wavy: false,
      }),
      ..Default::default()
    };
    let (ranges, addresses): (Vec<_>, Vec<_>) = message.links.iter().cloned().unzip();
    let styled =
      StyledText::new(message.text.clone()).with_highlights(ranges.iter().map(|range| (range.clone(), style)));
    InteractiveText::new(("chat-text", index), styled)
      .on_click(ranges, move |link, _, cx| {
        if let Some(address) = addresses.get(link) {
          cx.open_url(address);
        }
      })
      .into_any_element()
  }

  /// The chat panel beside the stage, `width` wide: the messages, then the field.
  fn chat_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
    let mut list = v_flex().w_full().px_3().pb_3().gap_1();
    // Messages in a row from one person at one time share a line with the name and the time, as in Meet.
    let mut head = None;
    for (index, message) in self.chat.messages.iter().enumerate() {
      if head != Some((&message.sender, &message.time)) {
        head = Some((&message.sender, &message.time));
        let sender = if message.sender.is_empty() {
          tr!("common.you").into()
        } else {
          message.sender.clone()
        };
        list = list.child(
          h_flex()
            .pt_2()
            .gap_2()
            .items_baseline()
            .child(
              div()
                .text_size(FONT_SM)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(sender),
            )
            .child(div().text_size(FONT_XS).text_color(rgb(MUTED)).child(message.time.clone())),
        );
      }
      list = list.child(
        div()
          .w_full()
          .text_size(FONT_MD)
          .text_color(rgb(TEXT))
          .child(Self::chat_text(index, message)),
      );
    }
    let messages = if self.chat.messages.is_empty() {
      div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_size(FONT_MD)
        .text_color(rgb(MUTED))
        .child(tr!("call.chat.empty"))
        .into_any_element()
    } else {
      div()
        .id("chat-messages")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&self.chat_scroll)
        .child(list)
        .into_any_element()
    };
    let note = |text: &'static str| div().text_size(FONT_SM).text_color(rgb(MUTED)).child(text);
    let field = h_flex()
      .min_h(px(36.))
      .pl_3()
      .pr_1()
      .items_end()
      .rounded(RADIUS_XL)
      .bg(rgb(FIELD))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .child(Textarea::new(&self.draft).appearance(false).bordered(false)),
      )
      .child(
        div()
          .id("chat-send")
          .size(px(28.))
          .mb(px(4.))
          .flex()
          .flex_shrink_0()
          .items_center()
          .justify_center()
          .rounded_full()
          .cursor_pointer()
          .hover(|s| s.opacity(0.85))
          // Dimmed while a message is on its way: the next one waits for it.
          .opacity(if self.sending.is_some() { 0.4 } else { 1. })
          .on_click(cx.listener(|this, _, _, cx| this.send_chat(cx)))
          .child(icon(Icon::Send, 15., ACCENT)),
      );
    v_flex()
      .w(px(width))
      .h_full()
      .flex_shrink_0()
      .border_l_1()
      .border_color(rgb(BORDER))
      .on_action(cx.listener(|this, _: &Escape, window, cx| {
        this.toggle_chat(window, cx);
        cx.stop_propagation();
      }))
      .child(Self::panel_head(
        tr!("call.chat.messages"),
        "chat-close",
        cx.listener(|this, _, window, cx| this.toggle_chat(window, cx)),
      ))
      .child(messages)
      .child(
        v_flex()
          .flex_shrink_0()
          .p_3()
          .gap_1p5()
          .children(self.send_failed.then(|| note(tr!("call.chat.not_sent"))))
          .child(field),
      )
  }

  fn copy_link(&mut self, cx: &mut Context<Self>) {
    cx.write_to_clipboard(ClipboardItem::new_string(self.url.clone()));
    self.copied = true;
    self._copied_reset = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
      this
        .update(cx, |this, cx| {
          this.copied = false;
          cx.notify();
        })
        .ok();
    }));
    cx.notify();
  }

  /// The head of a panel beside the stage: its title, and the button that closes it.
  fn panel_head(
    title: &'static str,
    close_id: &'static str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
  ) -> Div {
    h_flex()
      .h(px(40.))
      .flex_shrink_0()
      .pl_3()
      .pr_2()
      .items_center()
      .child(
        div()
          .flex_1()
          .text_size(FONT_MD)
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(rgb(TEXT))
          .child(title),
      )
      .child(
        div()
          .id(close_id)
          .size(px(26.))
          .flex()
          .items_center()
          .justify_center()
          .rounded_full()
          .cursor_pointer()
          .hover(|s| s.bg(rgb(FIELD)))
          .on_click(close)
          .child(icon(Icon::X, 14., MUTED)),
      )
  }

  /// The Audio panel beside the stage, `width` wide: which microphone and speaker the call uses, and how the
  /// voice is processed. Every row changes `Settings::call_audio`, which the devices are then opened again with.
  fn audio_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
    let audio = cx.global::<Settings>().call_audio.clone();
    let label = |text: &'static str| div().px_2().pt_3().pb_1().text_size(FONT_XS).text_color(rgb(MUTED)).child(text);
    let row = |id: ElementId| {
      h_flex()
        .id(id)
        .w_full()
        .min_h(px(34.))
        .px_2()
        .py_1()
        .gap_2()
        .items_center()
        .rounded(RADIUS_SM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(FIELD)))
    };
    // The devices of one kind in a select box: closed it names the chosen one, open it lists Default, each one
    // there is, and the chosen one while it is unplugged. The list opens in the panel, under the box.
    let section = |key: &'static str,
                   names: &[SharedString],
                   chosen: Option<&String>,
                   in_use: Option<SharedString>,
                   slot: fn(&mut Settings) -> &mut Option<String>,
                   cx: &mut Context<Self>| {
      let open = self.device_list == Some(key);
      let text = |name: SharedString, note: Option<SharedString>| {
        v_flex()
          .flex_1()
          .min_w_0()
          .child(div().truncate().text_size(FONT_MD).text_color(rgb(TEXT)).child(name))
          .children(note.map(|note| div().truncate().text_size(FONT_XS).text_color(rgb(MUTED)).child(note)))
      };
      // The chosen one is unplugged: the call uses another until it is back.
      let unplugged = chosen.filter(|name| !names.iter().any(|known| known.as_ref() == name.as_str()));
      let note = if unplugged.is_some() {
        Some(SharedString::from(tr!("call.audio.disconnected")))
      } else if chosen.is_none() {
        in_use.clone()
      } else {
        None
      };
      let name = chosen.map_or_else(|| SharedString::from(tr!("common.default")), SharedString::from);
      let head = h_flex()
        .id(key)
        .mx_2()
        .min_h(px(36.))
        .px_3()
        .py_1()
        .gap_2()
        .items_center()
        .rounded(RADIUS_MD)
        .bg(rgb(FIELD))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .on_click(cx.listener(move |this, _, _, cx| {
          this.device_list = (!open).then_some(key);
          cx.notify();
        }))
        .child(text(name, note))
        .child(icon(
          if open {
            Icon::ChevronUp
          } else {
            Icon::ChevronDown
          },
          14.,
          MUTED,
        ));
      let list = v_flex().w_full().child(label(tr!(key))).child(head);
      if !open {
        return list;
      }
      let device = |index: usize,
                    name: SharedString,
                    note: Option<SharedString>,
                    choice: Option<String>,
                    cx: &mut Context<Self>| {
        let picked = chosen == choice.as_ref();
        row((key, index).into())
          .on_click(cx.listener(move |this, _, _, cx| {
            this.device_list = None;
            let choice = choice.clone();
            Settings::update(cx, |settings| *slot(settings) = choice);
            cx.notify();
          }))
          .child(
            div()
              .w(px(14.))
              .flex_shrink_0()
              .children(picked.then(|| icon(Icon::Check, 14., ACCENT))),
          )
          .child(text(name, note))
      };
      let mut devices =
        v_flex()
          .mt(px(4.))
          .gap(ROW_GAP)
          .child(device(0, tr!("common.default").into(), in_use, None, cx));
      for (index, name) in names.iter().enumerate() {
        devices = devices.child(device(index + 1, name.clone(), None, Some(name.to_string()), cx));
      }
      if let Some(name) = unplugged {
        let note = Some(tr!("call.audio.disconnected").into());
        devices = devices.child(device(usize::MAX, name.clone().into(), note, Some(name.clone()), cx));
      }
      list.child(devices)
    };
    let toggle = |id: &'static str, name: &'static str, on: bool, flip: fn(&mut CallAudio), cx: &mut Context<Self>| {
      row(id.into())
        .on_click(cx.listener(move |_, _, _, cx| {
          Settings::update(cx, |settings| flip(&mut settings.call_audio));
        }))
        .child(div().flex_1().min_w_0().text_size(FONT_MD).text_color(rgb(TEXT)).child(name))
        .child(switch(on, 18.))
    };

    // Under Default, the device that stands for it: the system's own.
    let names = |names: &[String]| names.iter().map(SharedString::from).collect::<Vec<_>>();
    let standing = |name: &String| (!name.is_empty()).then(|| SharedString::from(name));
    let microphones = section(
      "call.audio.microphone",
      &names(&self.devices.mics),
      audio.mic.as_ref(),
      standing(&self.devices.default_mic),
      |settings| &mut settings.call_audio.mic,
      cx,
    );
    let speakers = section(
      "call.audio.speaker",
      &names(&self.devices.speakers),
      audio.speaker.as_ref(),
      standing(&self.devices.default_speaker),
      |settings| &mut settings.call_audio.speaker,
      cx,
    );
    let settings = cx.global::<Settings>();
    let (no_camera, camera) = (settings.call_camera == CallCamera::AlwaysOff, settings.camera.clone());
    // "Camera always off" leaves no camera to choose.
    let cameras = (!no_camera).then(|| {
      section(
        "call.audio.camera",
        &names(&self.cameras.names),
        camera.as_ref(),
        standing(&self.cameras.default),
        |settings| &mut settings.camera,
        cx,
      )
    });
    let processing = v_flex()
      .gap(ROW_GAP)
      .child(toggle(
        "voice-processing",
        tr!("call.audio.voice_processing"),
        audio.voice_processing,
        |audio| audio.voice_processing.toggle(),
        cx,
      ))
      .child(toggle(
        "auto-gain",
        tr!("call.audio.automatic_volume"),
        audio.auto_gain,
        |audio| audio.auto_gain.toggle(),
        cx,
      ))
      // Standard, Voice Isolation, or Wide Spectrum is macOS's own choice, in its menu bar.
      .child(
        row("mic-mode".into())
          .on_click(|_, _, _| call_audio::show_mic_modes())
          .child(
            div()
              .flex_1()
              .min_w_0()
              .text_size(FONT_MD)
              .text_color(rgb(TEXT))
              .child(tr!("call.audio.mic_mode")),
          )
          .child(icon(Icon::ChevronRight, 14., MUTED)),
      );
    let list = v_flex()
      .w_full()
      .child(microphones)
      .child(speakers)
      .children(cameras)
      .child(label(tr!("call.audio.processing")))
      .child(processing)
      .child(self.audio_error.as_ref().map_or_else(
        || {
          div()
            .px_2()
            .pt_2()
            .text_size(FONT_XS)
            .text_color(rgb(MUTED))
            .child(tr!("call.audio.processing_explanation"))
        },
        |(_, error)| {
          div()
            .px_2()
            .pt_2()
            .text_size(FONT_XS)
            .text_color(rgb(ACCENT))
            .child(error.clone())
        },
      ));
    v_flex()
      .w(px(width))
      .h_full()
      .flex_shrink_0()
      .border_l_1()
      .border_color(rgb(BORDER))
      .child(Self::panel_head(
        tr!("call.audio.title"),
        "audio-close",
        cx.listener(|this, _, window, cx| this.toggle_audio(window, cx)),
      ))
      .child(
        div()
          .id("audio-settings")
          .flex_1()
          .min_h_0()
          .overflow_y_scroll()
          .px_1()
          .pb_3()
          .child(list),
      )
  }

  /// Shows or hides the Notes panel, which takes the place of the chat's or the Audio panel. It opens as Meet's
  /// own does: the transcript goes with the notes, and stopping is asked a second time.
  fn toggle_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.chat_shown {
      self.toggle_chat(window, cx);
    }
    self.audio_shown = false;
    self.notes_shown.toggle();
    self.notes_transcript = true;
    self.notes_stopping = false;
    cx.notify();
  }

  /// The Notes panel beside the stage, `width` wide, as Meet's own: it starts Gemini's notes, with the transcript
  /// unless that is switched off, and stops them once the person said so twice.
  fn notes_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
    let state = self.state;
    let line = |text: &'static str| div().px_2().pt_2().text_size(FONT_MD).text_color(rgb(TEXT)).child(text);
    let small = |text: &'static str| div().px_2().text_size(FONT_XS).text_color(rgb(MUTED)).child(text);
    let button = |id: &'static str, label: &'static str, background: Tone, foreground: Tone| {
      div()
        .id(id)
        .h(px(32.))
        .px_4()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(background))
        .text_size(FONT_SM)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(foreground))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(label)
    };
    let transcript = |label: &'static str, cx: &mut Context<Self>| {
      h_flex()
        .id("notes-transcript")
        .w_full()
        .min_h(px(34.))
        .px_2()
        .py_1()
        .gap_2()
        .items_center()
        .rounded(RADIUS_SM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(FIELD)))
        .on_click(cx.listener(|this, _, _, cx| {
          this.notes_transcript.toggle();
          cx.notify();
        }))
        .child(div().flex_1().min_w_0().text_size(FONT_MD).text_color(rgb(TEXT)).child(label))
        .child(switch(self.notes_transcript, 18.))
    };
    let buttons = || h_flex().px_2().pt_2().gap_2();
    let body = if !state.notes {
      v_flex()
        .gap_1()
        .child(line(tr!("call.notes.prompt")))
        .child(small(tr!("call.notes.notice")))
        .child(transcript(tr!("call.notes.start_transcript"), cx))
        .child(
          buttons().child(button("notes-start", tr!("call.notes.start"), ACCENT, BG).on_click(cx.listener(
            |this, _, _, cx| {
              this.notes_shown = false;
              this.set_notes(true, this.notes_transcript, cx);
            },
          ))),
        )
    } else if self.notes_stopping {
      v_flex()
        .gap_1()
        .child(line(tr!("call.notes.confirm_stop")))
        .children(state.transcript.then(|| transcript(tr!("call.notes.stop_transcript"), cx)))
        .child(
          buttons()
            .child(
              button("notes-cancel", tr!("common.cancel"), FIELD, TEXT).on_click(cx.listener(|this, _, _, cx| {
                this.notes_stopping = false;
                cx.notify();
              })),
            )
            .child(
              button("notes-stop", tr!("call.notes.stop_button"), ACCENT, BG).on_click(cx.listener(
                |this, _, _, cx| {
                  this.notes_shown = false;
                  this.set_notes(false, this.notes_transcript, cx);
                },
              )),
            ),
        )
    } else {
      v_flex()
        .gap_1()
        .child(line(if state.transcript {
          tr!("call.notes.transcribing")
        } else {
          tr!("call.notes.active")
        }))
        .child(
          buttons().child(button("notes-end", tr!("call.notes.stop"), FIELD, TEXT).on_click(cx.listener(
            |this, _, _, cx| {
              this.notes_stopping = true;
              this.notes_transcript = true;
              cx.notify();
            },
          ))),
        )
    };
    v_flex()
      .w(px(width))
      .h_full()
      .flex_shrink_0()
      .border_l_1()
      .border_color(rgb(BORDER))
      .child(Self::panel_head(
        tr!("call.notes.title"),
        "notes-close",
        cx.listener(|this, _, window, cx| this.toggle_notes(window, cx)),
      ))
      .child(div().flex_1().min_h_0().px_1().pb_3().child(body))
  }

  /// Moves the meeting to the default browser: opens it there and closes this window.
  fn open_in_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    cx.open_url(&self.url);
    self.close(window, cx);
  }

  /// Closes the window, after the call was left: the devices and the share stop at once, the call is told to
  /// leave, and the window goes when the call says it is over (`Event::Ended`), or `LEAVE` later. Every way to
  /// close the window ends here, the window's own close button included (`on_window_should_close`).
  fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.closing.is_some() {
      return;
    }
    self.share = None;
    self.camera = None;
    self.audio = None;
    (self.mic_asked, self.camera_asked) = (false, false);
    self.call.leave();
    self.closing = Some(cx.spawn_in(window, async move |_, cx| {
      cx.background_executor().timer(LEAVE).await;
      let _ = cx.update(|window, _| window.remove_window());
    }));
  }

  fn control(id: &'static str, name: Icon, background: Tone) -> Stateful<Div> {
    Self::tinted(id, name, background, TEXT)
  }

  fn tinted(id: &'static str, name: Icon, background: Tone, foreground: Tone) -> Stateful<Div> {
    div()
      .id(id)
      .size(px(44.))
      .flex()
      .items_center()
      .justify_center()
      .rounded_full()
      .bg(rgb(background))
      .cursor_pointer()
      .hover(|s| s.opacity(0.85))
      .child(icon(name, 20., foreground))
  }

  /// The microphone button: neutral while on, red-tinted while off. While the microphone is on it carries a small
  /// voice meter, which shows that sound is going out.
  fn mic(state: CallState) -> Stateful<Div> {
    let width = px(76.);
    if !state.mic {
      return Self::control("mic", Icon::MicOff, OFF_BG).w(width);
    }
    let bar = |reach: f32| {
      div()
        .w(px(3.))
        .h(px((reach * f32::from(state.voice)).mul_add(3., 4.)))
        .rounded_full()
        .bg(rgb(if state.voice > 0 { GREEN } else { MUTED }))
    };
    Self::control("mic", Icon::Mic, FIELD).w(width).gap_2().child(
      h_flex()
        .h(px(18.))
        .gap(px(2.))
        .items_center()
        .child(bar(0.6))
        .child(bar(1.))
        .child(bar(0.6)),
    )
  }

  /// The people in the call as round pictures, in the room the top bar has left: as many as fit, then how many
  /// more there are. It takes the bar's spare width, which pushes the buttons after it to the right.
  fn people_row(&self, width: f32, cx: &App) -> Div {
    let slots = ((width - PEOPLE_RESERVED) / PERSON_SLOT).max(0.) as usize;
    let (shown, rest) = call_people::shown(self.people.len(), slots);
    let images = cx.global::<Images>();
    h_flex()
      .flex_1()
      .min_w_0()
      .h_full()
      .overflow_hidden()
      .items_center()
      .children(self.people.iter().take(shown).map(|person| Self::person(person, images, cx)))
      .children((rest > 0).then(|| {
        div()
          .px_1()
          .flex_shrink_0()
          .text_size(FONT_SM)
          .text_color(rgb(MUTED))
          .child(tr!("call.more_people", count = rest))
      }))
  }

  /// One person's picture. While they speak it has a ring in the accent color and a glow that pulses around it.
  fn person(person: &Person, images: &Images, cx: &App) -> Div {
    let url = (!person.avatar.is_empty()).then_some(person.avatar.as_ref());
    let ring = div()
      .size(px(PERSON_SIZE + 6.))
      .flex()
      .items_center()
      .justify_center()
      .rounded_full()
      .when(person.has(Mark::Speaking), |ring| ring.bg(rgb(ACCENT)))
      .child(
        div()
          .size(px(PERSON_SIZE + 2.))
          .flex()
          .items_center()
          .justify_center()
          .rounded_full()
          .bg(rgb(BG))
          .child(avatar(images, cx, url, None, &person.name, PERSON_SIZE)),
      );
    let glow = person.has(Mark::Speaking).then(|| {
      div().absolute().inset_0().rounded_full().bg(rgb(ACCENT)).with_animation(
        ElementId::Name(format!("speaking-{}", person.id).into()),
        Animation::new(std::time::Duration::from_millis(1200)).repeat(),
        |glow, delta| glow.opacity(0.3f32.mul_add((delta * std::f32::consts::PI).sin(), 0.1)),
      )
    });
    div()
      .relative()
      .size(px(PERSON_SLOT))
      .flex_shrink_0()
      .flex()
      .items_center()
      .justify_center()
      .children(glow)
      .child(ring)
  }

  /// The button that opens the main window again, only while it is closed: macOS keeps the app and the call going
  /// without it, and a click on the Dock icon then only brings this window forward. `labeled` is false where the
  /// bar has no room for the button's words; the icon alone then stands as tall as a line of them, so the button
  /// keeps the height of the bar's others.
  fn main_button(labeled: bool, window: &Window, cx: &App) -> Option<impl IntoElement> {
    crate::Main::closed(cx).then(|| {
      let mut text = window.text_style();
      text.font_size = FONT_SM.into();
      let line = text.line_height_in_pixels(window.rem_size());
      h_flex()
        .id("show-main")
        .occlude()
        .gap_1p5()
        .px_3()
        .py_1()
        .items_center()
        .rounded_full()
        .bg(rgb(FIELD))
        .text_size(FONT_SM)
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowMain), cx))
        .child(h_flex().h(line).items_center().child(icon(Icon::AppWindow, 13., TEXT)))
        .children(labeled.then(|| tr!("call.open_working")))
    })
  }

  /// A person on the stage: their camera when it is on, else their picture, with a ring while they speak; their
  /// name; and what they are doing.
  fn tile(&self, person: &Person, images: &Images, cx: &App) -> Div {
    let url = (!person.avatar.is_empty()).then_some(person.avatar.as_ref());
    let mark = |mark: Mark, name: Icon, tone: Tone| person.has(mark).then(|| icon(name, 13., tone));
    let speaking = person.has(Mark::Speaking);
    let camera = if person.me {
      self.mirror.as_ref()
    } else {
      self.picture(&person.id)
    };
    let face = camera.map_or_else(
      || {
        div()
          .p(px(3.))
          .rounded_full()
          .when(speaking, |ring| ring.bg(rgb(ACCENT)))
          .child(div().p(px(2.)).rounded_full().bg(rgb(BG)).child(avatar(
            images,
            cx,
            url,
            None,
            &person.name,
            TILE_SIZE,
          )))
      },
      |camera| {
        div()
          .p(px(3.))
          .rounded(RADIUS_XL)
          .when(speaking, |ring| ring.bg(rgb(ACCENT)))
          .child(
            img(ImageSource::Render(camera.clone()))
              .w(px(CAMERA_TILE.0))
              .h(px(CAMERA_TILE.1))
              .rounded(RADIUS_MD)
              .object_fit(ObjectFit::Cover),
          )
      },
    );
    v_flex().min_w(px(132.)).gap_2().items_center().child(face).child(
      h_flex()
        .max_w_full()
        .gap_1()
        .items_center()
        .child(
          div()
            .min_w_0()
            .truncate()
            .text_size(FONT_MD)
            .text_color(rgb(TEXT))
            .child(if person.me {
              SharedString::from(tr!("common.you"))
            } else {
              person.name.clone()
            }),
        )
        .children(mark(Mark::Muted, Icon::MicOff, MUTED))
        .children(mark(Mark::Hand, Icon::Hand, ACCENT))
        .children(mark(Mark::Presenting, Icon::ScreenShare, ACCENT)),
    )
  }

  /// What the middle of the window shows: the screens people share, side by side, else the people.
  fn stage(&self, cx: &App) -> Div {
    let stage = div().flex_1().min_w_0().h_full().flex().items_center().justify_center();
    let screens: Vec<_> = self
      .roster
      .screens()
      .into_iter()
      .filter_map(|device| self.picture(device))
      .collect();
    if !screens.is_empty() {
      return stage.gap_1().children(screens.into_iter().map(|screen| {
        div().flex_1().min_w_0().h_full().child(
          img(ImageSource::Render(screen.clone()))
            .size_full()
            .object_fit(ObjectFit::Contain),
        )
      }));
    }
    let note = |text: &'static str| div().text_size(FONT_MD).text_color(rgb(MUTED)).child(text);
    if self.state.phase == Phase::Joining {
      return stage.child(note(tr!("call.joining")));
    }
    let images = cx.global::<Images>();
    stage.child(
      v_flex()
        .max_w_full()
        .p_6()
        .gap_5()
        .items_center()
        .child(
          h_flex()
            .flex_wrap()
            .gap_5()
            .justify_center()
            .children(self.people.iter().map(|person| self.tile(person, images, cx))),
        )
        .children(
          self
            .camera_error
            .clone()
            .map(|error| div().text_size(FONT_MD).text_color(rgb(ACCENT)).child(error)),
        )
        .children(self.state.presenting.then(|| note(tr!("call.sharing"))))
        .children(self.state.notes.then(|| {
          note(if self.state.transcript {
            tr!("call.notes.transcribing")
          } else {
            tr!("call.notes.active")
          })
        }))
        .children(self.notes_refused.then(|| note(tr!("call.notes.refused"))))
        .children((self.people.len() < 2).then(|| note(tr!("call.alone")))),
    )
  }
}

impl Render for CallView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let width = window.viewport_size().width.as_f32();
    let state = self.state;

    let bar = h_flex()
      .w_full()
      .flex_shrink_0()
      // On macOS clear of the traffic lights.
      .pl(px(chrome::inset(84.)))
      .pr_3()
      .gap_2()
      .items_center()
      .child(icon(Icon::Video, 16., ACCENT))
      .child(
        div()
          .text_size(FONT_LG)
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(rgb(TEXT))
          .child(tr!("call.meeting")),
      )
      .child(div().text_size(FONT_SM).text_color(rgb(MUTED)).child(self.code.clone()))
      // For what this window does not do (cameras): the meeting in the default browser, and this window closed.
      .child(
        div()
          .id("open-in-browser")
          .occlude()
          .px_2()
          .rounded(RADIUS_SM)
          .bg(rgb(FIELD))
          .text_size(FONT_XS)
          .text_color(rgb(MUTED))
          .cursor_pointer()
          .hover(|s| s.opacity(0.85))
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .on_click(cx.listener(|this, _, window, cx| this.open_in_browser(window, cx)))
          .child(tr!("call.open_browser")),
      )
      .child(self.people_row(width, cx));
    // Under this width the bar has no room for the button's words beside the others.
    let bar = bar.children(Self::main_button(width >= 720., window, cx));
    let bar = bar.child(
      h_flex()
        .id("copy-link")
        .occlude()
        .gap_1p5()
        .px_3()
        .py_1()
        .items_center()
        .rounded_full()
        .bg(rgb(FIELD))
        .text_size(FONT_SM)
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, _, cx| this.copy_link(cx)))
        .child(icon(Icon::Copy, 13., TEXT))
        .child(if self.copied {
          steady_label(tr!("call.copied"), tr!("call.copy_link"))
        } else {
          steady_label(tr!("call.copy_link"), tr!("call.copied"))
        }),
    );

    // The controls show in a call, not while it is being joined.
    let native = state.phase == Phase::Call;
    if !native {
      self.hint = None;
    }
    // The keys of the controls need the focus inside this view, and a field that closed took it along.
    if window.focused(cx).is_none() {
      let focus = self.focus.clone();
      window.defer(cx, move |window, cx| window.focus(&focus, cx));
    }
    let chat_shown = self.chat_shown;
    let audio_shown = self.audio_shown;
    // Messages from the others that came while the panel was closed.
    let unread = if chat_shown {
      0
    } else {
      self.chat.unread(self.chat_seen)
    };
    // The newest of them shows for a moment in the room the bar has left of its buttons.
    let room = (width - CONTROLS_WIDTH) / 2. - 24.;
    let preview = self
      .preview
      .and_then(|index| self.chat.messages.get(index))
      .filter(|_| !chat_shown && room >= PREVIEW_MIN_WIDTH)
      .map(|message| {
        let line = message.text.lines().next().unwrap_or_default().to_string();
        div().absolute().left_3().top_0().bottom_0().flex().items_center().child(
          h_flex()
            .id("chat-preview")
            .max_w(px(room))
            .px_3()
            .py_1p5()
            .gap_1p5()
            .rounded_full()
            .bg(rgb(FIELD))
            .text_size(FONT_SM)
            .text_color(rgb(TEXT))
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_chat(window, cx)))
            .child(
              div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(message.sender.clone()),
            )
            .child(div().min_w_0().truncate().child(line)),
        )
      });
    // The control under the pointer, named with its key in the room right of the buttons; the key alone where
    // the name does not fit.
    let hint = self.hint.map(|control| {
      div().absolute().right_3().top_0().bottom_0().flex().items_center().child(
        h_flex()
          .max_w(px(room))
          .gap_2()
          .text_size(FONT_SM)
          .children((room >= HINT_MIN_WIDTH).then(|| {
            div()
              .min_w_0()
              .text_color(rgb(TEXT))
              .child(control.label(state, chat_shown, audio_shown))
          }))
          .child(div().flex_shrink_0().text_color(rgb(MUTED)).child(keys::text(control.keys()))),
      )
    });
    let controls = native.then(|| {
      h_flex()
        .h(px(CONTROLS_HEIGHT))
        .relative()
        .children(preview)
        .children(hint)
        .w_full()
        .flex_shrink_0()
        .gap_3()
        .items_center()
        .justify_center()
        .child(Self::named(
          Self::control("audio", Icon::More, if audio_shown { ACCENT_BG } else { FIELD }).size(px(32.)),
          Control::Audio,
          cx,
        ))
        .child(Self::named(Self::mic(state), Control::Mic, cx))
        // "Camera always off": no camera button anywhere.
        .children((cx.global::<Settings>().call_camera != CallCamera::AlwaysOff).then(|| {
          Self::named(
            if state.camera {
              Self::control("camera", Icon::Video, FIELD)
            } else {
              Self::control("camera", Icon::VideoOff, OFF_BG)
            },
            Control::Camera,
            cx,
          )
        }))
        // The picker for a shared screen needs macOS 14.
        .children(screen::available().then(|| {
          Self::named(
            Self::control("share", Icon::ScreenShare, if state.presenting { ACCENT_BG } else { FIELD }),
            Control::Share,
            cx,
          )
        }))
        .child(Self::named(
          Self::control("hand", Icon::Hand, if state.hand { ACCENT_BG } else { FIELD }),
          Control::Hand,
          cx,
        ))
        .child(Self::named(
          Self::control(
            "notes",
            Icon::Sparkles,
            if state.notes || self.notes_shown {
              ACCENT_BG
            } else {
              FIELD
            },
          ),
          Control::Notes,
          cx,
        ))
        .child(Self::named(
          Self::control("chat", Icon::MessageSquare, if chat_shown { ACCENT_BG } else { FIELD })
            .relative()
            .children((unread > 0).then(|| {
              div()
                .absolute()
                .top(px(-3.))
                .right(px(-3.))
                .min_w(px(18.))
                .h(px(18.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(ACCENT))
                .text_size(FONT_XS)
                .text_color(rgb(BG))
                .child(unread.to_string())
            })),
          Control::Chat,
          cx,
        ))
        .child(Self::named(
          Self::tinted("leave", Icon::PhoneOff, HANGUP, WHITE).w(px(64.)),
          Control::Leave,
          cx,
        ))
    });

    // The chat is part of a call.
    let panel = (width * CHAT_SHARE).clamp(*CHAT_WIDTH.start(), *CHAT_WIDTH.end());
    let side = if !native {
      None
    } else if chat_shown {
      Some(self.chat_panel(panel, cx))
    } else if audio_shown {
      Some(self.audio_panel(panel, cx))
    } else if self.notes_shown {
      Some(self.notes_panel(panel, cx))
    } else {
      None
    };
    // What is left of the window for the stage, in the screen's own pixels: a shared screen is fitted to it.
    let room = |length: f32| (length.max(0.) * window.scale_factor()).round() as u32;
    let viewport = window.viewport_size();
    self.scale = window.scale_factor();
    // The people asking to be let in, each on a line of their own over the stage.
    let waiting = self.roster.waiting().to_vec();
    let guests: Vec<Div> = {
      let images = cx.global::<Images>().clone();
      waiting.iter().map(|guest| Self::guest(guest, &images, cx)).collect()
    };
    let doors = GUEST_HEIGHT * waiting.len() as f32;
    self.stage = (
      room(width - if side.is_some() { panel } else { 0. }),
      room(viewport.height.as_f32() - TOP_BAR_HEIGHT - doors - if native { CONTROLS_HEIGHT } else { 0. }),
    );
    v_flex()
      .size_full()
      .bg(rgb(BG))
      .font_family(theme::sans())
      .track_focus(&self.focus)
      // Only with the app's controls on screen.
      .when(native, |root| root.key_context(KEY_CONTEXT))
      .on_action(cx.listener(|this, _: &ToggleMic, window, cx| this.press(Control::Mic, window, cx)))
      .on_action(cx.listener(|this, _: &ToggleAudio, window, cx| this.press(Control::Audio, window, cx)))
      .on_action(cx.listener(|this, _: &ToggleCamera, window, cx| this.press(Control::Camera, window, cx)))
      .on_action(cx.listener(|this, _: &ShareScreen, window, cx| this.press(Control::Share, window, cx)))
      .on_action(cx.listener(|this, _: &ToggleHand, window, cx| this.press(Control::Hand, window, cx)))
      .on_action(cx.listener(|this, _: &ToggleNotes, window, cx| this.press(Control::Notes, window, cx)))
      .on_action(cx.listener(|this, _: &ToggleChat, window, cx| this.press(Control::Chat, window, cx)))
      .on_action(cx.listener(|this, _: &LeaveCall, window, cx| this.press(Control::Leave, window, cx)))
      .child(chrome::top_bar(bar, TOP_BAR_HEIGHT))
      .children(guests)
      .child(h_flex().flex_1().min_h_0().w_full().child(self.stage(cx)).children(side))
      .children(controls)
  }
}

/// Opens the meeting at `url`. Built-in Meet joins it in a call window (the browser if the call or its window
/// cannot be made); otherwise, and while the Meet feature is off, the link opens in the browser like any other.
pub fn open(url: &str, cx: &mut App) {
  let settings = cx.global::<Settings>();
  // A lookup link names a meeting by something other than its code, which only Meet's own page resolves.
  if !settings.meet_builtin || !settings.meet || url.contains("/lookup/") {
    cx.open_url(url);
    return;
  }
  // The demo has a made-up call, which needs no account.
  let call = if gchat_core::demo_mode() {
    Call::demo()
  } else {
    Call::join(&code_of(url), false)
  };
  let call = match call {
    Ok(call) => call,
    Err(error) => {
      tracing::warn!("the call could not be started: {error}");
      cx.open_url(url);
      return;
    },
  };
  let url = url.to_string();
  let fallback = url.clone();
  // The call opens on the screen the active window is on. Bounds are relative to their display, so both name it.
  let display_id = cx.active_display().map(|display| display.id());
  let bounds = Bounds::centered(display_id, size(px(1100.), px(720.)), cx);
  let mut options = WindowOptions {
    window_bounds: Some(WindowBounds::Windowed(bounds)),
    display_id,
    window_min_size: Some(size(px(640.), px(420.))),
    ..Default::default()
  };
  chrome::set_title_bar(&mut options, tr!("call.meeting"), TOP_BAR_HEIGHT);
  let opening = open_window(options, cx, move |window, cx| {
    cx.new(|cx| CallView::new(&url, call, window, cx))
  });
  cx.spawn(async move |cx| {
    let opened = opening.await;
    cx.update(|cx| match opened {
      Ok((window, view)) => {
        let calls = cx.default_global::<Calls>();
        calls.0.retain(|(_, call)| call.upgrade().is_some());
        calls.0.push((window, view.downgrade()));
      },
      Err(_) => cx.open_url(&fallback),
    });
  })
  .detach();
}

/// Closes `window` when it is a call window, asking first in a call, and says whether it was one: any other window
/// is the caller's to close.
pub fn close_window(window: AnyWindowHandle, cx: &mut App) -> bool {
  let call = cx
    .try_global::<Calls>()
    .and_then(|calls| calls.0.iter().find(|(handle, _)| *handle == window))
    .and_then(|(_, view)| view.upgrade());
  let Some(call) = call else {
    return false;
  };
  let _ = window.update(cx, |_, window, cx| {
    if call.read(cx).state.phase != Phase::Call {
      call.update(cx, |this, cx| this.close(window, cx));
      return;
    }
    let answer = window.prompt(
      PromptLevel::Warning,
      tr!("call.confirm_leave"),
      Some(tr!("call.close_warning")),
      &[tr!("call.leave_button"), tr!("common.cancel")],
      cx,
    );
    window
      .spawn(cx, async move |cx| {
        if answer.await == Ok(0) {
          let _ = cx.update(|window, cx| call.update(cx, |this, cx| this.close(window, cx)));
        }
      })
      .detach();
  });
  true
}

/// A notification was clicked: when `key` is the one of a call's chat, that call's window comes forward with its
/// chat panel showing; when it is the one of someone asking to be let in, the window comes forward as it is. Says
/// whether the key was a call's.
pub fn show_chat(key: &str, cx: &mut App) -> bool {
  // Someone at the door: the window comes forward as it is, with their line on it.
  let (code, chat) = match (key.strip_prefix(CHAT_KEY), key.strip_prefix(DOOR_KEY)) {
    (Some(code), _) => (code, true),
    (None, Some(code)) => (code, false),
    (None, None) => return false,
  };
  let call = cx.try_global::<Calls>().and_then(|calls| {
    calls
      .0
      .iter()
      .filter_map(|(window, view)| Some((*window, view.upgrade()?)))
      .find(|(_, view)| view.read(cx).code.as_ref() == code)
  });
  if let Some((window, view)) = call {
    window
      .update(cx, |_, window, cx| {
        cx.activate(true);
        window.activate_window();
        view.update(cx, |this, cx| {
          if chat && !this.chat_shown {
            this.toggle_chat(window, cx);
          }
        });
      })
      .ok();
  }
  true
}

#[cfg(test)]
mod tests {
  use super::{code_of, fitted};

  #[test]
  fn a_big_picture_is_fitted_to_the_stage() {
    // A Retina screen in a stage half its size: scaled to fit, keeping its shape.
    assert_eq!(fitted((3078, 1684), (1600, 1200)), Some((1600, 875)));
    // The height is what is short.
    assert_eq!(fitted((1920, 1080), (1920, 540)), Some((960, 540)));
    // Fits, nearly fits, or is smaller: left as it came.
    assert_eq!(fitted((1920, 1050), (1920, 1080)), None);
    assert_eq!(fitted((1920, 1050), (1800, 1000)), None);
    assert_eq!(fitted((640, 360), (2200, 1300)), None);
    assert_eq!(fitted((0, 0), (100, 100)), None);
  }

  #[test]
  fn the_code_is_the_end_of_the_links_path() {
    assert_eq!(code_of("https://meet.google.com/abc-defg-hij"), "abc-defg-hij");
    assert_eq!(code_of("https://meet.google.com/abc-defg-hij?authuser=0#x"), "abc-defg-hij");
    assert_eq!(code_of("https://meet.google.com/abc-defg-hij/"), "abc-defg-hij");
  }
}
