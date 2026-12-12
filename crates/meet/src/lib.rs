//! A Google Meet call without Meet's page: the media side of `gchat_core::meet`.
//!
//! [`Call::join`] puts the signed-in person in a meeting on a WebRTC connection of its own. The caller owns the
//! devices: it feeds the microphone in as 20 ms frames, plays the frames the call gives back, draws the pictures
//! it decodes, and hands in pictures of the screen while sharing. Everything else about the call comes as
//! [`Event`]s.
//!
//! macOS only for now: on other systems the crate is empty and meetings open in the browser.
#![cfg(target_os = "macos")]

mod call;
mod demo;
mod picture;
mod voice;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use tokio::sync::mpsc;

pub use call::Event;
use call::{Order, Start};
pub use gchat_core::meet::frames::{Change, Stream};
pub use picture::{Picture, Screen};
pub use voice::{FRAME, Frame, Level};

/// A call the person is in, until [`Call::leave`] or the handle is dropped.
pub struct Call {
  orders: mpsc::UnboundedSender<Order>,
  events: flume::Receiver<Event>,
  microphone: flume::Sender<Frame>,
  speaker: flume::Receiver<Frame>,
  pictures: flume::Receiver<Picture>,
  /// The microphone is muted: read by what sends the microphone, so a mute holds from the moment it is asked.
  muted: Arc<AtomicBool>,
  /// The person left, or the handle is gone: a call still joining then never enters the meeting.
  gone: Arc<AtomicBool>,
}

impl Drop for Call {
  fn drop(&mut self) {
    self.gone.store(true, Ordering::Relaxed);
  }
}

impl Call {
  /// Joins the meeting `code` (`abc-defg-hij`) with the saved session, on threads of its own. The answer comes
  /// at once: [`Event::Joined`] says when the person is in, and [`Event::Ended`] when the call is over or never
  /// began. `muted` is how the microphone starts.
  pub fn join(code: &str, muted: bool) -> Result<Self> {
    let (orders, order_rx) = mpsc::unbounded_channel();
    let (event_tx, events) = flume::unbounded();
    // Sound and pictures are dropped when nobody takes them in time: a call never waits for its window.
    let (microphone, microphone_rx) = flume::bounded(25);
    let (speaker_tx, speaker) = flume::bounded(25);
    let (picture_tx, pictures) = flume::bounded(8);
    let runtime = tokio::runtime::Builder::new_multi_thread()
      .worker_threads(2)
      .thread_name("meet")
      .enable_all()
      .build()?;
    let (muted, gone) = (Arc::new(AtomicBool::new(muted)), Arc::new(AtomicBool::new(false)));
    let start = Start {
      code: code.to_owned(),
      muted: muted.clone(),
      gone: gone.clone(),
      orders: order_rx,
      events: event_tx,
      microphone: microphone_rx,
      speaker: speaker_tx,
      pictures: picture_tx,
    };
    std::thread::Builder::new()
      .name("meet-call".into())
      .spawn(move || runtime.block_on(call::run(start)))?;
    Ok(Self {
      orders,
      events,
      microphone,
      speaker,
      pictures,
      muted,
      gone,
    })
  }

  /// A made-up call that needs no account and no network: invented people who speak in turn, write in the chat,
  /// and share a drawn screen. It answers everything a real call does, in silence.
  pub fn demo() -> Result<Self> {
    let (orders, order_rx) = mpsc::unbounded_channel();
    let (event_tx, events) = flume::unbounded();
    let (microphone, microphone_rx) = flume::bounded(25);
    let (speaker_tx, speaker) = flume::bounded(25);
    let (picture_tx, pictures) = flume::bounded(8);
    let ends = demo::Ends {
      orders: order_rx,
      events: event_tx,
      microphone: microphone_rx,
      _speaker: speaker_tx,
      pictures: picture_tx,
    };
    std::thread::Builder::new()
      .name("meet-demo".into())
      .spawn(move || demo::run(ends))?;
    Ok(Self {
      orders,
      events,
      microphone,
      speaker,
      pictures,
      muted: Arc::default(),
      gone: Arc::default(),
    })
  }

  /// What the call tells.
  pub const fn events(&self) -> &flume::Receiver<Event> {
    &self.events
  }

  /// Where the microphone's frames go: [`FRAME`] samples each, 48 kHz mono. A frame sent while the call cannot
  /// take it is dropped by `try_send`.
  pub const fn microphone(&self) -> &flume::Sender<Frame> {
    &self.microphone
  }

  /// The call's sound, a frame every 20 ms while anyone is heard.
  pub const fn speaker(&self) -> &flume::Receiver<Frame> {
    &self.speaker
  }

  /// The pictures being watched, shared screens and cameras, each as it changes and under its device.
  pub const fn pictures(&self) -> &flume::Receiver<Picture> {
    &self.pictures
  }

  /// Mutes or unmutes the microphone, which everyone in the call sees.
  pub fn mute(&self, muted: bool) {
    // Before the order: the call may be busy with another one, and a muted microphone must not be sent meanwhile.
    self.muted.store(muted, Ordering::Relaxed);
    let _ = self.orders.send(Order::Mute(muted));
  }

  /// Raises or lowers the hand.
  pub fn raise_hand(&self, raised: bool) {
    let _ = self.orders.send(Order::Hand(raised));
  }

  /// Writes a message in the call's chat.
  pub fn say(&self, text: &str) {
    let _ = self.orders.send(Order::Say(text.to_owned()));
  }

  /// Shares the screen whose pictures `screens` gives, until [`Call::stop_sharing`] or `screens` closes.
  pub fn share(&self, screens: flume::Receiver<Screen>) {
    let _ = self.orders.send(Order::Share(Some(screens)));
  }

  /// Stops sharing the screen.
  pub fn stop_sharing(&self) {
    let _ = self.orders.send(Order::Share(None));
  }

  /// Turns the camera on: `pictures` gives what it sees, until [`Call::camera_off`] or `pictures` closes.
  pub fn camera(&self, pictures: flume::Receiver<Screen>) {
    let _ = self.orders.send(Order::Camera(Some(pictures)));
  }

  /// Turns the camera off.
  pub fn camera_off(&self) {
    let _ = self.orders.send(Order::Camera(None));
  }

  /// Answers `device`, which asks to be let in (a `Change::Device` that is `waiting`): admits it, or denies it.
  pub fn admit(&self, device: &str, admit: bool) {
    let _ = self.orders.send(Order::Admit(device.to_owned(), admit));
  }

  /// Leaves the meeting.
  pub fn leave(&self) {
    self.gone.store(true, Ordering::Relaxed);
    let _ = self.orders.send(Order::Leave);
  }
}
