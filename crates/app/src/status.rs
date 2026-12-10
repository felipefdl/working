//! When the user shows as online, and when notifications stay quiet: the activity status the settings ask
//! for, turned into what the core tells Google Chat, and the do-not-disturb schedules Google Chat keeps.
#![allow(unsafe_code, reason = "CoreGraphics (macOS) and Win32 (Windows) idle-time FFI")]

use std::time::Duration;

use gchat_core::{Command, Core, DndSchedules, Presence};
use gpui_kit::*;
use jiff::ZonedDateTime;

use crate::settings::{ActivityStatus, Settings};

/// Without a key or pointer event for this long, the user is not at the computer (as Slack counts it).
const IDLE_AFTER_SECS: f64 = 600.;

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
  fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

#[cfg(target_os = "macos")]
fn idle() -> bool {
  // SAFETY: a plain C call. 0 is the combined session state, all bits set is "any input event".
  unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) >= IDLE_AFTER_SECS }
}

/// The X server's screen-saver extension, which counts the time since the last input of the whole session (the app
/// runs on X11, see `main.rs`). Not idle when there is no X display or no such extension.
#[cfg(target_os = "linux")]
fn idle() -> bool {
  use std::sync::LazyLock;

  use x11rb::connection::Connection as _;
  use x11rb::protocol::screensaver::ConnectionExt as _;
  use x11rb::rust_connection::RustConnection;

  /// The connection and the root window of its first screen, opened once.
  static DISPLAY: LazyLock<Option<(RustConnection, u32)>> = LazyLock::new(|| {
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    Some((connection, root))
  });
  let Some((connection, root)) = &*DISPLAY else {
    return false;
  };
  connection
    .screensaver_query_info(*root)
    .ok()
    .and_then(|cookie| cookie.reply().ok())
    .is_some_and(|info| f64::from(info.ms_since_user_input) / 1000. >= IDLE_AFTER_SECS)
}

#[cfg(target_os = "windows")]
fn idle() -> bool {
  use windows_sys::Win32::System::SystemInformation::GetTickCount;
  use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

  let mut info = LASTINPUTINFO {
    cbSize: size_of::<LASTINPUTINFO>() as u32,
    dwTime: 0,
  };
  // SAFETY: `info` is a live LASTINPUTINFO with its size set, as the call requires; GetTickCount takes nothing.
  let (read, now) = unsafe { (GetLastInputInfo(&raw mut info), GetTickCount()) };
  // Both are milliseconds since boot that wrap after 49.7 days, so the wrapping difference is the idle time.
  read != 0 && f64::from(now.wrapping_sub(info.dwTime)) / 1000. >= IDLE_AFTER_SECS
}

fn now_minute() -> u16 {
  let now = ZonedDateTime::now();
  (i16::from(now.hour()) * 60 + i16::from(now.minute())) as u16
}

/// Whether `minute` of the day is inside `start..end`. A range that ends at or before its start runs past
/// midnight.
const fn within(start: u16, end: u16, minute: u16) -> bool {
  if start < end {
    start <= minute && minute < end
  } else {
    minute >= start || minute < end
  }
}

pub fn presence(settings: &Settings) -> Presence {
  let at_mac = || {
    if idle() {
      Presence::Idle
    } else {
      Presence::Active
    }
  };
  let in_hours = within(settings.hours_start, settings.hours_end, now_minute());
  match settings.status {
    ActivityStatus::Automatic => at_mac(),
    ActivityStatus::AutomaticInHours if in_hours => at_mac(),
    ActivityStatus::OnlineInHours if in_hours => Presence::Active,
    ActivityStatus::AutomaticInHours | ActivityStatus::OnlineInHours => Presence::Away,
    ActivityStatus::AlwaysOnline => Presence::Active,
    ActivityStatus::AlwaysOffline => Presence::Away,
  }
}

/// Keeps the core told how the user should show, as the settings, the clock and the keyboard change it. Only a change
/// is sent; `apply` sends at once when the status button changes it.
pub fn keep_presence(core: Core, cx: &mut App) {
  cx.spawn(async move |cx| {
    let mut sent = None;
    loop {
      let presence = cx.update(|cx| {
        if cx.global::<Settings>().away {
          Presence::Away
        } else {
          presence(cx.global::<Settings>())
        }
      });
      if sent != Some(presence) {
        sent = Some(presence);
        core.send(Command::SetPresence(presence));
      }
      cx.background_executor().timer(Duration::from_secs(5)).await;
    }
  })
  .detach();
}

/// Tells the core how the user should show right now, including a "set as away" from the status button.
pub fn apply(core: &Core, cx: &App) {
  let presence = if cx.global::<Settings>().away {
    Presence::Away
  } else {
    presence(cx.global::<Settings>())
  };
  core.send(Command::SetPresence(presence));
}

/// The do-not-disturb schedules of the account, once Google Chat answered with them.
#[derive(Default)]
pub struct DndState(pub Option<DndSchedules>);

impl Global for DndState {}

/// How the signed-in user shows right now, once Google Chat has answered.
#[derive(Default)]
pub struct Mine(pub gchat_core::MyStatus);

impl Global for Mine {}

/// Do not disturb is on right now, by one of the account's schedules or by the status button: Google Chat stays
/// quiet then, and so do the app's notifications.
pub fn quiet(cx: &App) -> bool {
  let scheduled = cx.global::<DndState>().0.as_ref().is_some_and(muted_now);
  let manual = cx
    .try_global::<Mine>()
    .is_some_and(|mine| mine.0.dnd_on(crate::status_menu::now_usec()));
  scheduled || manual
}

/// Whether a schedule that is turned on covers this moment.
pub fn muted_now(schedules: &DndSchedules) -> bool {
  let now = ZonedDateTime::now();
  let today = now.weekday().to_monday_one_offset() as u8;
  let yesterday = if today == 1 { 7 } else { today - 1 };
  let minute = now_minute();
  schedules.schedules.iter().filter(|schedule| schedule.enabled).any(|schedule| {
    if schedule.start < schedule.end {
      schedule.days.contains(&today) && schedule.start <= minute && minute < schedule.end
    } else {
      // Past midnight it belongs to the day it started on.
      (schedule.days.contains(&today) && minute >= schedule.start)
        || (schedule.days.contains(&yesterday) && minute < schedule.end)
    }
  })
}

/// A minute of the day as a clock shows it: "7:00 PM", or "19:00" on a 24-hour clock.
pub fn clock(minute: u16) -> String {
  clock_with(minute, crate::clock::is_24_hour())
}

/// `clock`, on a 24-hour clock when `h24`, through `util::time_text`.
fn clock_with(minute: u16, h24: bool) -> String {
  let (hour, minute) = (minute / 60 % 24, minute % 60);
  let at = jiff::civil::Time::new(i8::try_from(hour).unwrap_or(0), i8::try_from(minute).unwrap_or(0), 0, 0);
  crate::util::time_text(at.unwrap_or(jiff::civil::Time::midnight()), h24)
}

/// Days of a schedule in the order Google Chat keeps them: "Sun, Mon, Tue".
pub fn days_text(days: &[u8]) -> String {
  let names: Vec<&str> = days
    .iter()
    .filter_map(|day| WEEK.iter().find(|(number, _)| number == day))
    .map(|(_, name)| *name)
    .collect();
  names.join(", ")
}

/// The week as Google Chat orders it, with each day's number in a schedule.
pub const WEEK: [(u8, &str); 7] = [
  (7, "Sun"),
  (1, "Mon"),
  (2, "Tue"),
  (3, "Wed"),
  (4, "Thu"),
  (5, "Fri"),
  (6, "Sat"),
];

#[cfg(test)]
mod tests {
  use super::{clock_with, days_text, presence, within};
  use crate::settings::{ActivityStatus, Settings};
  use gchat_core::Presence;

  #[test]
  fn within_handles_midnight() {
    assert!(within(9 * 60, 17 * 60, 12 * 60));
    assert!(!within(9 * 60, 17 * 60, 8 * 60));
    assert!(within(22 * 60, 6 * 60, 23 * 60));
    assert!(within(22 * 60, 6 * 60, 2 * 60));
    assert!(!within(22 * 60, 6 * 60, 12 * 60));
  }

  #[test]
  fn clock_is_12_hour() {
    assert_eq!(clock_with(0, false), "12:00 AM");
    assert_eq!(clock_with(12 * 60 + 5, false), "12:05 PM");
    assert_eq!(clock_with(19 * 60, false), "7:00 PM");
  }

  #[test]
  fn clock_is_24_hour() {
    assert_eq!(clock_with(0, true), "0:00");
    assert_eq!(clock_with(12 * 60 + 5, true), "12:05");
    assert_eq!(clock_with(19 * 60, true), "19:00");
  }

  #[test]
  fn days_text_names_in_input_order() {
    assert_eq!(days_text(&[7, 1, 2]), "Sun, Mon, Tue");
    assert_eq!(days_text(&[1, 7]), "Mon, Sun");
    assert_eq!(days_text(&[]), "");
  }

  #[test]
  fn presence_fixed_modes() {
    let online = Settings {
      status: ActivityStatus::AlwaysOnline,
      ..Settings::default()
    };
    let away = Settings {
      status: ActivityStatus::AlwaysOffline,
      ..Settings::default()
    };
    assert_eq!(presence(&online), Presence::Active);
    assert_eq!(presence(&away), Presence::Away);
  }
}
