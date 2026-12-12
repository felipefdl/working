//! The call the person is in right now, for whoever is not its window: the MCP tools.
//!
//! A call runs outside this crate, beside the window that shows it. That window registers the call here: it
//! keeps a [`Status`] up to date and takes [`Ask`]s, so a tool does to the call exactly what the window's own
//! buttons do. One call at a time is the live one: the last that registered.

use std::sync::{Arc, Mutex, PoisonError};

/// Something asked of the live call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
  /// Mute or unmute the microphone.
  Mute(bool),
  /// Raise or lower the hand.
  Hand(bool),
  /// Turn the camera on or off.
  Camera(bool),
  /// Write a message in the call's chat.
  Say(String),
  /// Answer someone who asks to be let in, by their device (`Guest::id`): admit them, or deny them.
  Admit(String, bool),
  /// Leave the meeting.
  Leave,
}

/// Something to say about a person in the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
  /// Speaking right now.
  Speaking,
  /// Their microphone is off.
  Muted,
  /// Their hand is up.
  Hand,
  /// They are sharing their screen.
  Presenting,
  /// Their camera is on.
  Camera,
}

impl Mark {
  /// The mark in words.
  pub const fn words(self) -> &'static str {
    match self {
      Self::Speaking => "speaking",
      Self::Muted => "microphone off",
      Self::Hand => "hand up",
      Self::Presenting => "sharing a screen",
      Self::Camera => "camera on",
    }
  }
}

/// One person in the call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
  /// Their name.
  pub name: String,
  /// The signed-in person themselves.
  pub me: bool,
  /// What there is to say about them now.
  pub marks: Vec<Mark>,
}

/// Someone asking to be let into the call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guest {
  /// Meet's name for the device they ask from.
  pub id: String,
  /// Their name.
  pub name: String,
}

/// What the live call looks like now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
  /// The meeting's code, `abc-defg-hij`.
  pub code: String,
  /// The person is in the meeting, rather than still joining.
  pub joined: bool,
  /// Everyone in the call, the signed-in person first.
  pub people: Vec<Person>,
  /// The people asking to be let in.
  pub waiting: Vec<Guest>,
  /// The person's settings keep the camera off in every call.
  pub no_camera: bool,
  /// The chat's messages, oldest first: who wrote each (empty for the signed-in person) and its text.
  pub messages: Vec<(String, String)>,
}

struct Live {
  asks: flume::Sender<Ask>,
  status: Arc<Mutex<Status>>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// A call's place as the live one, held by its window. Dropping it takes the call away.
pub struct Registration {
  status: Arc<Mutex<Status>>,
}

impl Registration {
  /// Says what the call looks like now.
  pub fn set(&self, status: Status) {
    *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
  }
}

impl Drop for Registration {
  fn drop(&mut self) {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if live.as_ref().is_some_and(|live| Arc::ptr_eq(&live.status, &self.status)) {
      *live = None;
    }
  }
}

/// Makes a call the live one: its registration, and where what is asked of it arrives.
pub fn register() -> (Registration, flume::Receiver<Ask>) {
  let (asks, asked) = flume::unbounded();
  let status = Arc::new(Mutex::new(Status::default()));
  *LIVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Live { asks, status: status.clone() });
  (Registration { status }, asked)
}

/// The live call, when there is one.
pub fn status() -> Option<Status> {
  let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
  live
    .as_ref()
    .map(|live| live.status.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

/// Asks something of the live call. `false` when there is none.
pub fn ask(ask: Ask) -> bool {
  let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
  live.as_ref().is_some_and(|live| live.asks.send(ask).is_ok())
}

#[cfg(test)]
mod tests {
  use super::{Ask, Status, ask, register, status};

  /// One test: the live call is one for the whole process.
  #[test]
  fn the_last_call_registered_is_the_live_one() {
    let (first, first_asks) = register();
    first.set(Status {
      code: "abc-defg-hij".into(),
      ..Status::default()
    });
    assert_eq!(status().map(|status| status.code), Some("abc-defg-hij".into()));
    let (second, second_asks) = register();
    second.set(Status {
      code: "xyz-uvwx-yzz".into(),
      ..Status::default()
    });
    assert!(ask(Ask::Mute(true)));
    assert_eq!(second_asks.try_recv().ok(), Some(Ask::Mute(true)));
    assert!(first_asks.try_recv().is_err());
    // The first call ending does not take the second one's place away.
    drop(first);
    assert_eq!(status().map(|status| status.code), Some("xyz-uvwx-yzz".into()));
    drop(second);
    assert_eq!(status(), None);
    assert!(!ask(Ask::Leave));
  }
}
