//! Joins a meeting with the saved session and says what the call tells: counts and shapes, never names or text.
//! `cargo run -p gchat-meet --example call -- <meeting code> [seconds] [act] [big] [cam]`
//!
//! It joins the meeting for real, as the signed-in person, with a tone for a voice. With `act` it also raises its
//! hand, writes one chat message, shares a moving test picture (the size of a Retina screen with `big`), mutes, and
//! unmutes. With `cam` its camera is on, with a drawn picture that moves. This binary prints
//! diagnostics on purpose.

#![allow(
  clippy::print_stdout,
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::too_many_lines,
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_precision_loss,
  clippy::cast_sign_loss,
  reason = "probe is a diagnostic CLI"
)]

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
  use std::time::{Duration, Instant};

  use gchat_meet::{Call, Change, Event, FRAME, Level, Screen};

  let mut args = std::env::args().skip(1);
  let code = args.next().expect("usage: call <meeting code> [seconds] [act]");
  let seconds: u64 = args.next().and_then(|text| text.parse().ok()).unwrap_or(30);
  let words: Vec<String> = args.collect();
  let (act, big, cam) = (
    words.iter().any(|word| word == "act"),
    words.iter().any(|word| word == "big"),
    words.iter().any(|word| word == "cam"),
  );
  let short = |name: &str| name.rsplit('/').next().unwrap_or_default().to_owned();

  let call = Call::join(&code, false).expect("the call starts");
  let started = Instant::now();
  // The voice: a 440 Hz tone, a frame every 20 ms.
  let microphone = call.microphone().clone();
  std::thread::spawn(move || {
    let mut at = 0_u64;
    let mut next = Instant::now();
    loop {
      let frame = (0..FRAME)
        .map(|sample| (((at + sample as u64) as f32) * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.2)
        .collect();
      at += FRAME as u64;
      if microphone.try_send(frame).is_err() && microphone.is_disconnected() {
        break;
      }
      next += Duration::from_millis(20);
      std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
  });

  // The camera: a 640×360 picture whose bands of grey move, ten times a second.
  if cam {
    let (camera, camera_rx) = flume::bounded::<Screen>(2);
    call.camera(camera_rx);
    std::thread::spawn(move || {
      let mut step = 0_usize;
      loop {
        step += 4;
        let mut i420 = vec![0_u8; 640 * 360];
        for (row, line) in i420.chunks_mut(640).enumerate() {
          for (column, pixel) in line.iter_mut().enumerate() {
            *pixel = if ((column + row + step) / 40).is_multiple_of(2) {
              200
            } else {
              70
            };
          }
        }
        i420.extend(vec![128_u8; 640 * 360 / 2]);
        if camera.send(Screen { width: 640, height: 360, i420 }).is_err() {
          break;
        }
        std::thread::sleep(Duration::from_millis(100));
      }
    });
  }

  let (screens, screen_rx) = flume::bounded::<Screen>(2);
  let mut steps: Vec<(u64, &str)> = if act {
    vec![
      (6, "hand up"),
      (9, "say"),
      (11, "hand down"),
      (13, "share"),
      (22, "stop sharing"),
      (24, "mute"),
      (27, "unmute"),
    ]
  } else {
    Vec::new()
  };
  steps.reverse();
  let mut screen_rx = Some(screen_rx);
  let (mut sharing, mut heard, mut loudest, mut pictures, mut size) = (false, 0_u64, Level(127), 0_u64, (0, 0));
  let mut senders = std::collections::BTreeMap::new();
  let mut shade = 0_u8;
  let mut last_screen = Instant::now();
  loop {
    let elapsed = started.elapsed();
    if elapsed > Duration::from_secs(seconds) {
      break;
    }
    if steps.last().is_some_and(|(at, _)| elapsed >= Duration::from_secs(*at)) {
      let (_, step) = steps.pop().unwrap();
      println!("t+{}s: {step}", elapsed.as_secs());
      match step {
        "hand up" => call.raise_hand(true),
        "hand down" => call.raise_hand(false),
        "say" => call.say("native call probe"),
        "share" => {
          if let Some(screens) = screen_rx.take() {
            call.share(screens);
            sharing = true;
          }
        },
        "stop sharing" => {
          call.stop_sharing();
          sharing = false;
        },
        "mute" => call.mute(true),
        _ => call.mute(false),
      }
    }
    // The shared picture, five times a second: a page of fine dark strokes in lines, as text is, with a bar that
    // moves. `big` makes it the size of a Retina screen.
    if sharing && last_screen.elapsed() >= Duration::from_millis(200) {
      last_screen = Instant::now();
      shade = shade.wrapping_add(8);
      let (width, height) = if big {
        (2880_usize, 1620_usize)
      } else {
        (640, 360)
      };
      let mut i420 = vec![235_u8; width * height];
      for (row, line) in i420.chunks_mut(width).enumerate() {
        let text = row % 28 < 14 && row > 60;
        for (column, pixel) in line.iter_mut().enumerate() {
          let stroke = (column / 2 + (row / 28) * 7) % 5 < 2 && column % 97 > 12;
          if text && stroke && column > 80 && column < width - 80 {
            *pixel = 30;
          }
          if row < 40 && column / 8 % 64 == usize::from(shade) / 4 {
            *pixel = 90;
          }
        }
      }
      i420.extend(vec![128_u8; width * height / 2]);
      let _ = screens.try_send(Screen {
        width: width as u32,
        height: height as u32,
        i420,
      });
    }
    while let Ok(frame) = call.speaker().try_recv() {
      heard += 1;
      loudest = Level(loudest.0.min(Level::of(&frame).0));
    }
    while let Ok(picture) = call.pictures().try_recv() {
      pictures += 1;
      size = (picture.width, picture.height);
      *senders.entry(short(&picture.device)).or_insert(0_u64) += 1;
    }
    match call.events().recv_timeout(Duration::from_millis(20)) {
      Ok(Event::Joined(device)) => println!("joined as …/devices/{}", short(&device)),
      Ok(Event::Changed(change)) => match change {
        Change::Device {
          name,
          here,
          waiting,
          presentation,
          person,
          ..
        } => println!(
          "device {} {}{}, name of {} characters",
          short(&name),
          if here {
            "here"
          } else if waiting {
            "asking to join"
          } else {
            "gone"
          },
          if presentation {
            " (a presentation)"
          } else {
            ""
          },
          person.chars().count()
        ),
        Change::Stream(stream) => println!(
          "{} of {} is {}",
          if stream.video { "picture" } else { "voice" },
          short(&stream.device),
          if stream.off { "off" } else { "on" }
        ),
        Change::StreamEnded(_) => println!("a stream ended"),
        Change::HandRaised { device, .. } => println!("hand of {} raised", short(&device)),
        Change::HandLowered(name) => println!("hand {} lowered", short(&name)),
        Change::Message { device, text, .. } => {
          println!("message of {} characters from {}", text.chars().count(), short(&device));
        },
      },
      Ok(Event::Speaking(devices)) => {
        println!("speaking: {:?}", devices.iter().map(|device| short(device)).collect::<Vec<_>>());
      },
      Ok(Event::Sharing(screen)) => println!("sharing: {}", screen.is_some()),
      Ok(Event::Ended(why)) => {
        println!("ended: {}", why.unwrap_or_else(|| "left".into()));
        return;
      },
      Err(_) => {},
    }
  }
  println!(
    "heard {heard} frames (loudest -{} dB), {pictures} pictures (last {}x{}) from {} devices: {senders:?}",
    loudest.0,
    size.0,
    size.1,
    senders.len()
  );
  call.leave();
  while let Ok(event) = call.events().recv_timeout(Duration::from_secs(8)) {
    if let Event::Ended(why) = event {
      println!("ended: {}", why.unwrap_or_else(|| "left".into()));
      break;
    }
  }
}
