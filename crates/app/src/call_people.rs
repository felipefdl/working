//! The people of a Meet call, kept up from what the call tells (`gchat_meet::Change`).

use gchat_core::meet::live::Mark;
use gchat_meet::{Change, Stream};
use gpui_kit::SharedString;

/// One person in the call, as the window draws them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
  /// Meet's name for the device they joined from: someone who joined twice is there twice.
  pub id: SharedString,
  pub name: SharedString,
  /// The address of their picture; empty when Meet has none.
  pub avatar: SharedString,
  /// The user themselves.
  pub me: bool,
  /// Speaking, microphone off, hand up, sharing a screen.
  pub marks: Vec<Mark>,
}

impl Person {
  pub fn has(&self, mark: Mark) -> bool {
    self.marks.contains(&mark)
  }
}

/// Someone asking to be let into the meeting, whom a person in it admits or denies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guest {
  /// Meet's name for the device they ask from.
  pub id: SharedString,
  pub name: SharedString,
  /// The address of their picture; empty when Meet has none.
  pub avatar: SharedString,
}

/// A device in the call.
struct Member {
  device: String,
  name: String,
  avatar: String,
  /// The second device a shared screen is, not a person.
  presentation: bool,
}

/// Everyone in the call and what they are doing.
#[derive(Default)]
pub struct Roster {
  /// The user's own device, empty until the call is joined.
  own: String,
  /// The device the user's own shared screen is, while they share one.
  own_screen: Option<String>,
  members: Vec<Member>,
  streams: Vec<Stream>,
  /// The hands that are up: each one's name and the device whose it is.
  hands: Vec<(String, String)>,
  /// The devices heard right now.
  speaking: Vec<String>,
  /// The people asking to be let in, in the order they asked.
  waiting: Vec<Guest>,
  /// The name and picture of devices as the call told of them, in the meeting or not: every device until the call
  /// is joined, then the user's own alone. Meet does not always say that the device a call joined as is in it.
  seen: Vec<(String, String, String)>,
}

impl Roster {
  /// The call is joined as `device`.
  pub fn joined(&mut self, device: String) {
    self.seen.retain(|(seen, ..)| *seen == device);
    self.own = device;
  }

  /// The user's own device as a person: the call is joined, so they are in it, whatever Meet told of the device.
  /// `marks` is what the window knows of them: the call does not tell a device about itself.
  fn myself(&self, marks: &[Mark]) -> Person {
    let (name, avatar) = self
      .seen
      .iter()
      .find(|(device, ..)| *device == self.own)
      .map_or_else(Default::default, |(_, name, avatar)| (name.clone(), avatar.clone()));
    Person {
      id: self.own.clone().into(),
      name: name.into(),
      avatar: avatar.into(),
      me: true,
      marks: marks.to_vec(),
    }
  }

  /// The devices heard right now.
  pub fn speaking(&mut self, devices: Vec<String>) {
    self.speaking = devices;
  }

  /// Takes in one thing the call told. Chat messages are not the roster's.
  pub fn apply(&mut self, change: &Change) {
    match change {
      Change::Device {
        name,
        person,
        picture,
        here,
        waiting,
        presentation,
      } => {
        self.waiting.retain(|guest| guest.id.as_ref() != name.as_str());
        if *waiting {
          self.waiting.push(Guest {
            id: name.clone().into(),
            name: person.clone().into(),
            avatar: picture.clone().into(),
          });
        }
        // Told before the call is joined too, when which device is the user's own is not known yet.
        if !*presentation && (self.own.is_empty() || *name == self.own) {
          self.seen.retain(|(device, ..)| device != name);
          self.seen.push((name.clone(), person.clone(), picture.clone()));
        }
        self.members.retain(|member| member.device != *name);
        if *here {
          self.members.push(Member {
            device: name.clone(),
            name: person.clone(),
            avatar: picture.clone(),
            presentation: *presentation,
          });
        } else {
          self.streams.retain(|stream| stream.device != *name);
          self.hands.retain(|(_, device)| device != name);
        }
      },
      Change::Stream(stream) => {
        self.streams.retain(|known| known.ssrc != stream.ssrc);
        self.streams.push(stream.clone());
      },
      Change::StreamEnded(ssrc) => self.streams.retain(|stream| stream.ssrc != *ssrc),
      Change::HandRaised { name, device } => {
        self.hands.retain(|(hand, _)| hand != name);
        self.hands.push((name.clone(), device.clone()));
      },
      Change::HandLowered(name) => self.hands.retain(|(hand, _)| hand != name),
      Change::Message { .. } => {},
    }
  }

  /// The user's own screen is shared as `device`, or no longer shared.
  pub fn sharing(&mut self, device: Option<String>) {
    self.own_screen = device;
  }

  /// Whether `device` is the user's own here: the one they joined as, or the one their shared screen is. A second
  /// computer or phone of theirs in the same meeting is someone else's, as far as this window goes.
  pub fn is_own(&self, device: &str) -> bool {
    !self.own.is_empty() && (device == self.own || self.own_screen.as_deref() == Some(device))
  }

  /// The people asking to be let in.
  pub fn waiting(&self) -> &[Guest] {
    &self.waiting
  }

  /// Whether the user's own hand is up.
  pub fn own_hand(&self) -> bool {
    self.hands.iter().any(|(_, device)| *device == self.own)
  }

  /// Whether `device` shows a picture the window draws: someone else's shared screen, or their camera, that is on.
  pub fn shows(&self, device: &str) -> bool {
    !self.is_own(device)
      && self
        .streams
        .iter()
        .any(|stream| stream.video && !stream.off && stream.device == device)
  }

  /// The shared screens that are on, other people's, in the order they came.
  pub fn screens(&self) -> Vec<&str> {
    self
      .members
      .iter()
      .filter(|member| member.presentation && self.shows(&member.device))
      .map(|member| member.device.as_str())
      .collect()
  }

  /// The people in the order the window shows them: the user first, then the others as they joined. A shared
  /// screen is not a person: it marks whose it is. `mine` is what the window knows of the user themselves.
  pub fn people(&self, mine: &[Mark]) -> Vec<Person> {
    let mut people = Vec::with_capacity(self.members.len() + 1);
    if !self.own.is_empty() {
      people.push(self.myself(mine));
    }
    for member in self
      .members
      .iter()
      .filter(|member| !member.presentation && member.device != self.own)
    {
      let muted = self
        .streams
        .iter()
        .any(|stream| !stream.video && stream.off && stream.device == member.device);
      let presenting = self
        .members
        .iter()
        .any(|screen| screen.presentation && screen.name == member.name && !self.is_own(&screen.device));
      let marks = [
        (Mark::Camera, self.shows(&member.device)),
        (Mark::Speaking, self.speaking.contains(&member.device)),
        (Mark::Muted, muted),
        (Mark::Hand, self.hands.iter().any(|(_, device)| *device == member.device)),
        (Mark::Presenting, presenting),
      ];
      people.push(Person {
        id: member.device.clone().into(),
        name: member.name.clone().into(),
        avatar: member.avatar.clone().into(),
        me: false,
        marks: marks.into_iter().filter_map(|(mark, on)| on.then_some(mark)).collect(),
      });
    }
    people
  }
}

/// How many of `count` pictures a row with room for `slots` shows, and how many the "+N" after them stands for.
/// The count takes a slot of its own, so it never stands for one person alone.
pub const fn shown(count: usize, slots: usize) -> (usize, usize) {
  if count <= slots {
    (count, 0)
  } else {
    let shown = slots.saturating_sub(1);
    (shown, count - shown)
  }
}

#[cfg(test)]
mod tests {
  use gchat_core::meet::live::Mark;
  use gchat_meet::{Change, Stream};

  use super::{Roster, shown};

  fn device(number: u32, person: &str, presentation: bool) -> Change {
    Change::Device {
      name: format!("spaces/a/devices/{number}"),
      person: person.into(),
      picture: String::new(),
      here: true,
      waiting: false,
      presentation,
    }
  }

  fn stream(number: u32, video: bool, off: bool) -> Change {
    Change::Stream(Stream {
      video,
      ssrc: number * 10 + u32::from(video),
      again: 0,
      device: format!("spaces/a/devices/{number}"),
      off,
    })
  }

  fn roster() -> Roster {
    let mut roster = Roster::default();
    // Meet tells of the user's own device before the call is joined, as not in the meeting, and may leave it at
    // that.
    roster.apply(&Change::Device {
      name: "spaces/a/devices/2".into(),
      person: "Sam Lee".into(),
      picture: String::new(),
      here: false,
      waiting: false,
      presentation: false,
    });
    roster.joined("spaces/a/devices/2".into());
    for change in [
      device(1, "Jordan Park", false),
      device(3, "Riley Brooks", false),
      stream(1, false, true),
      stream(3, false, false),
    ] {
      roster.apply(&change);
    }
    roster
  }

  #[test]
  fn the_user_comes_first_and_everyone_has_their_marks() {
    let mut roster = roster();
    roster.speaking(vec!["spaces/a/devices/3".into()]);
    roster.apply(&Change::HandRaised {
      name: "spaces/a/handRaises/1".into(),
      device: "spaces/a/devices/1".into(),
    });
    let people = roster.people(&[Mark::Muted]);
    let seen: Vec<_> = people
      .iter()
      .map(|person| (person.name.as_ref(), person.marks.clone()))
      .collect();
    assert_eq!(
      seen,
      [
        ("Sam Lee", vec![Mark::Muted]),
        ("Jordan Park", vec![Mark::Muted, Mark::Hand]),
        ("Riley Brooks", vec![Mark::Speaking]),
      ]
    );
    assert!(people[0].me);
    roster.apply(&Change::HandLowered("spaces/a/handRaises/1".into()));
    assert!(!roster.people(&[])[1].has(Mark::Hand));
  }

  #[test]
  fn a_shared_screen_marks_its_person_and_is_watched() {
    let mut roster = roster();
    assert_eq!(roster.screens(), [] as [&str; 0]);
    roster.apply(&device(4, "Riley Brooks", true));
    roster.apply(&stream(4, true, false));
    // A camera shows too, and is not a screen.
    roster.apply(&stream(1, true, false));
    assert!(roster.shows("spaces/a/devices/1"));
    assert!(!roster.shows("spaces/a/devices/3"));
    let people = roster.people(&[]);
    assert_eq!(people.len(), 3);
    assert!(people[2].has(Mark::Presenting));
    assert_eq!(roster.screens(), ["spaces/a/devices/4"]);
    // The screen's device leaves: its picture goes with it.
    roster.apply(&Change::Device {
      name: "spaces/a/devices/4".into(),
      person: "Riley Brooks".into(),
      picture: String::new(),
      here: false,
      waiting: false,
      presentation: true,
    });
    assert_eq!(roster.screens(), [] as [&str; 0]);
    assert!(!roster.people(&[])[2].has(Mark::Presenting));
  }

  #[test]
  fn the_users_own_screen_is_theirs() {
    let mut roster = roster();
    roster.sharing(Some("spaces/a/devices/5".into()));
    roster.apply(&device(5, "Sam Lee", true));
    roster.apply(&stream(5, true, false));
    assert!(roster.is_own("spaces/a/devices/5"));
    assert!(!roster.is_own("spaces/a/devices/1"));
    assert_eq!(roster.screens(), [] as [&str; 0]);
    // The screen they share from another computer in the same meeting is watched like anyone's.
    roster.apply(&device(6, "Sam Lee", true));
    roster.apply(&stream(6, true, false));
    assert_eq!(roster.screens(), ["spaces/a/devices/6"]);
    roster.apply(&Change::StreamEnded(61));
    roster.apply(&Change::HandRaised {
      name: "spaces/a/handRaises/2".into(),
      device: "spaces/a/devices/2".into(),
    });
    assert!(roster.own_hand());
  }

  #[test]
  fn a_guest_waits_until_answered() {
    let mut roster = roster();
    let guest = |here: bool, waiting: bool| Change::Device {
      name: "spaces/a/devices/9".into(),
      person: "Morgan Diaz".into(),
      picture: String::new(),
      here,
      waiting,
      presentation: false,
    };
    roster.apply(&guest(false, true));
    // Told twice, they wait once, and are not in the call.
    roster.apply(&guest(false, true));
    let names: Vec<_> = roster.waiting().iter().map(|guest| guest.name.as_ref()).collect();
    assert_eq!(names, ["Morgan Diaz"]);
    assert_eq!(roster.people(&[]).len(), 3);
    // Admitted: in the call, and no longer waiting. Denied would be gone from both.
    roster.apply(&guest(true, false));
    assert_eq!(roster.waiting(), []);
    assert_eq!(roster.people(&[]).len(), 4);
  }

  #[test]
  fn the_count_takes_a_slot() {
    assert_eq!(shown(3, 5), (3, 0));
    assert_eq!(shown(5, 5), (5, 0));
    assert_eq!(shown(6, 5), (4, 2));
    assert_eq!(shown(4, 1), (0, 4));
    assert_eq!(shown(4, 0), (0, 4));
  }
}
