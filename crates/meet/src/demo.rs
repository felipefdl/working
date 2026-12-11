//! A made-up call for `WORKING_DEMO=1`: invented people who take turns speaking, write in the chat, and share a
//! drawn screen. No network and no sound; it answers every order a real call takes.
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "pixel arithmetic of the drawn screen, within its bounds"
)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

use crate::call::{Event, Order};
use crate::{Change, Frame, Picture, Stream};

const SPACE: &str = "spaces/demo";
/// The person's own device.
const OWN: &str = "spaces/demo/devices/1";
/// The others: their device number and name.
const OTHERS: [(u32, &str); 3] = [(2, "Jordan Park"), (3, "Riley Brooks"), (4, "Alex Kim")];
/// Someone who asks to be let in a while into the call.
const GUEST: (u32, &str) = (6, "Morgan Diaz");
/// The device the person's own shared screen is.
const OWN_SCREEN: u32 = 9;
/// The device a shared screen is, and whose.
const SCREEN: (u32, &str) = (5, "Riley Brooks");
const TICK: Duration = Duration::from_millis(200);
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// What the demo call holds of the caller's ends.
pub struct Ends {
  pub orders: mpsc::UnboundedReceiver<Order>,
  pub events: flume::Sender<Event>,
  /// Kept so that the microphone's frames have somewhere to go.
  pub microphone: flume::Receiver<Frame>,
  /// Kept open and silent.
  pub _speaker: flume::Sender<Frame>,
  pub pictures: flume::Sender<Picture>,
}

fn device(number: u32) -> String {
  format!("{SPACE}/devices/{number}")
}

fn now() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

struct Demo {
  ends: Ends,
  messages: u32,
  hand: bool,
}

impl Demo {
  fn tell(&self, change: Change) {
    let _ = self.ends.events.send(Event::Changed(change));
  }

  fn person(&self, number: u32, person: &str, presentation: bool, here: bool) {
    self.tell(Change::Device {
      name: device(number),
      person: person.into(),
      picture: String::new(),
      here,
      waiting: false,
      presentation,
    });
  }

  /// Someone from outside asks to be let in.
  fn knock(&self) {
    self.tell(Change::Device {
      name: device(GUEST.0),
      person: GUEST.1.into(),
      picture: String::new(),
      here: false,
      waiting: true,
      presentation: false,
    });
  }

  fn voice(&self, number: u32, off: bool) {
    self.tell(Change::Stream(Stream {
      video: false,
      ssrc: number,
      again: 0,
      device: device(number),
      off,
    }));
  }

  fn message(&mut self, number: u32, person: &str, text: &str) {
    self.messages += 1;
    self.tell(Change::Message {
      name: format!("{SPACE}/messages/{}", self.messages),
      device: device(number),
      person: person.into(),
      text: text.into(),
      seconds: now(),
    });
  }

  /// Answers an order. `false` when it ends the call.
  fn order(&mut self, order: Order) -> bool {
    match order {
      Order::Mute(muted) => self.voice(1, muted),
      Order::Hand(raised) if raised != self.hand => {
        self.hand = raised;
        let name = format!("{SPACE}/handRaises/1");
        self.tell(if raised {
          Change::HandRaised { name, device: OWN.into() }
        } else {
          Change::HandLowered(name)
        });
      },
      Order::Say(text) => {
        self.message(1, "You", &text);
        self.message(2, OTHERS[0].1, "Got it, thanks.");
      },
      Order::Share(screens) => {
        let _ = self.ends.events.send(Event::Sharing(screens.map(|_| device(OWN_SCREEN))));
      },
      Order::Admit(name, admit) if name == device(GUEST.0) => {
        self.person(GUEST.0, GUEST.1, false, admit);
        if admit {
          self.voice(GUEST.0, false);
        }
      },
      // The camera's own picture is the window's to show: the demo has nobody to send it to.
      Order::Hand(_) | Order::Admit(..) | Order::Camera(_) => {},
      Order::Leave => return false,
    }
    true
  }

  /// What the others do at `tick`.
  fn script(&mut self, tick: u64) {
    // Each of the others speaks for three seconds in turn, then a second of quiet.
    if tick.is_multiple_of(5) {
      let turn = (tick / 5) % 4;
      let speaking = OTHERS.get(turn as usize).map(|(number, _)| device(*number));
      let _ = self.ends.events.send(Event::Speaking(speaking.into_iter().collect()));
    }
    match tick {
      20 => self.message(
        2,
        OTHERS[0].1,
        "Morning! Can everyone see the agenda? https://example.com/agenda",
      ),
      40 => {
        self.person(SCREEN.0, SCREEN.1, true, true);
        self.tell(Change::Stream(Stream {
          video: true,
          ssrc: 50,
          again: 51,
          device: device(SCREEN.0),
          off: false,
        }));
      },
      60 => self.tell(Change::HandRaised {
        name: format!("{SPACE}/handRaises/2"),
        device: device(4),
      }),
      90 => self.message(3, OTHERS[1].1, "Sharing the roadmap now."),
      110 => self.knock(),
      _ => {},
    }
    if tick >= 40 && tick.is_multiple_of(5) {
      let _ = self.ends.pictures.try_send(screen(tick / 5));
    }
  }
}

/// The shared screen at `step`: a page with a heading bar, lines of text as gray bars, and a chart whose bars
/// move.
fn screen(step: u64) -> Picture {
  let mut bgra = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
  let mut fill = |left: u32, top: u32, width: u32, height: u32, color: [u8; 3]| {
    for row in top..(top + height).min(HEIGHT) {
      let start = ((row * WIDTH + left) * 4) as usize;
      let end = ((row * WIDTH + (left + width).min(WIDTH)) * 4) as usize;
      if let Some(pixels) = bgra.get_mut(start..end) {
        for pixel in pixels.as_chunks_mut::<4>().0 {
          *pixel = [color[2], color[1], color[0], 255];
        }
      }
    }
  };
  fill(0, 0, WIDTH, HEIGHT, [250, 250, 252]);
  fill(0, 0, WIDTH, 72, [36, 99, 235]);
  fill(40, 24, 320, 24, [255, 255, 255]);
  for line in 0..6u32 {
    fill(80, 130 + line * 44, 420 - line * 30, 16, [180, 184, 194]);
  }
  for bar in 0..6u64 {
    let height = 120 + ((step * 37 + bar * 71) % 300) as u32;
    fill(640 + bar as u32 * 92, 620 - height, 60, height, [16, 163, 127]);
  }
  fill(620, 620, 580, 4, [60, 64, 72]);
  Picture {
    device: device(SCREEN.0),
    width: WIDTH,
    height: HEIGHT,
    bgra,
  }
}

/// Runs the made-up call until it is left or its handle is dropped.
pub fn run(ends: Ends) {
  let mut demo = Demo { ends, messages: 0, hand: false };
  let _ = demo.ends.events.send(Event::Joined(OWN.into()));
  demo.person(1, "You", false, true);
  for (number, name) in OTHERS {
    demo.person(number, name, false, true);
    demo.voice(number, number == 4);
  }
  let mut tick = 0;
  loop {
    std::thread::sleep(TICK);
    loop {
      match demo.ends.orders.try_recv() {
        Ok(order) => {
          if !demo.order(order) {
            let _ = demo.ends.events.send(Event::Ended(None));
            return;
          }
        },
        Err(mpsc::error::TryRecvError::Empty) => break,
        Err(mpsc::error::TryRecvError::Disconnected) => return,
      }
    }
    // Nobody reads the microphone: its frames are taken so that they do not pile up.
    while demo.ends.microphone.try_recv().is_ok() {}
    tick += 1;
    demo.script(tick);
  }
}

#[cfg(test)]
mod tests {
  use super::{HEIGHT, WIDTH, screen};

  #[test]
  fn the_drawn_screen_is_a_whole_picture() {
    let picture = screen(3);
    assert_eq!(picture.bgra.len(), (WIDTH * HEIGHT * 4) as usize);
    // The heading bar is blue, the page under it nearly white; every pixel is opaque.
    assert_eq!(picture.bgra.get(..4), Some(&[235, 99, 36, 255][..]));
    assert!(picture.bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
  }
}
