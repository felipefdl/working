//! Small pure helpers: time formatting, initials, avatar colors, fuzzy matching.

use gchat_core::Micros;
use gpui_kit::{Hsla, hsla};
use jiff::ZonedDateTime;
use jiff::civil::{Date, Time};

use crate::dates;

pub fn local(t: Micros) -> ZonedDateTime {
  gchat_core::local_time(t).unwrap_or_else(ZonedDateTime::now)
}

/// Message headers and conversation rows share the same labels for the first hour.
fn recent(seconds: i64) -> Option<String> {
  match seconds {
    ..60 => Some(tr!("dates.now").into()),
    60..3600 => Some(tr!("dates.minutes", count = seconds / 60)),
    _ => None,
  }
}

/// `now`, `4 min`, `11:22 AM` (`11:22` on a 24-hour clock), `Yesterday`, `Nov 3`.
pub fn rel_time(t: Micros) -> String {
  if t <= 0 {
    return String::new();
  }
  let now = ZonedDateTime::now();
  let then = local(t);
  if let Some(text) = recent(now.duration_since(&then).as_secs()) {
    return text;
  }
  if then.date() == now.date() {
    return clock_text(&then, crate::clock::is_24_hour());
  }
  if now.date().yesterday().ok() == Some(then.date()) {
    return tr!("common.yesterday").into();
  }
  if then.year() == now.year() {
    dates::day(then.date())
  } else {
    dates::short_date(then.date())
  }
}

/// Time shown in a message header: minutes while recent, the clock time otherwise.
pub fn message_time(t: Micros) -> String {
  let now = ZonedDateTime::now();
  let then = local(t);
  recent(now.duration_since(&then).as_secs()).unwrap_or_else(|| clock_text(&then, crate::clock::is_24_hour()))
}

// The desktop decides the hour cycle. ICU handles field order, day periods and shared range fields.

/// `7:24 AM`, or `7:24` when `h24`: a time of day on its own, as lists and message headers write it.
pub fn time_text(at: Time, h24: bool) -> String {
  dates::time_text(at, h24)
}

/// `time_text` of a zoned time.
pub fn clock_text(at: &ZonedDateTime, h24: bool) -> String {
  time_text(at.time(), h24)
}

/// `11 AM` (`11:00` when `h24`): the label of an hour line.
pub fn hour_text(hour: i8, h24: bool) -> String {
  let at = Time::new(hour.rem_euclid(24), 0, 0, 0).unwrap_or(Time::midnight());
  dates::range_text(at, at, h24)
}

/// `11 AM – 12 PM`, `10 – 11:30 AM` (`11:00 – 12:00` when `h24`): a start and an end of one day.
pub fn range_text(start: Time, end: Time, h24: bool) -> String {
  dates::range_text(start, end, h24)
}

/// The local day of `t` as a number (days since 0001-01-01), and the span of microseconds of that day, so the times
/// after it on the same day need no time-zone conversion. A day whose midnight cannot be found (a time-zone change at
/// midnight) spans `t` alone.
pub fn day_span(t: Micros) -> (i32, std::ops::Range<Micros>) {
  let date = local(t).date();
  let midnight = |date: Date| gchat_core::local_instant(date.to_datetime(Time::midnight()));
  let span = match (midnight(date), date.tomorrow().ok().and_then(midnight)) {
    (Some(start), Some(end)) if start <= t && t < end => start..end,
    _ => t..t.saturating_add(1),
  };
  let number = date.since(Date::constant(1, 1, 1)).map_or(0, |days| days.get_days());
  (number, span)
}

pub fn date_label(t: Micros) -> String {
  day_label(local(t).date(), ZonedDateTime::now().date())
}

fn day_label(then: Date, today: Date) -> String {
  if then == today {
    tr!("common.today").into()
  } else if today.yesterday().ok() == Some(then) {
    tr!("common.yesterday").into()
  } else if then.year() == today.year() {
    dates::full_weekday_day(then)
  } else {
    dates::full_weekday_date(then)
  }
}

pub fn initials(name: &str) -> String {
  let mut out = String::new();
  for word in name.split_whitespace() {
    if let Some(c) = word.chars().find(|c| c.is_alphanumeric()) {
      out.extend(c.to_uppercase());
      if out.chars().count() == 2 {
        break;
      }
    }
  }
  if out.is_empty() { "?".into() } else { out }
}

pub fn name_color(name: &str) -> Hsla {
  let mut h: u32 = 2166136261;
  for b in name.bytes() {
    h = (h ^ u32::from(b)).wrapping_mul(16777619);
  }
  hsla((h % 360) as f32 / 360.0, 0.42, 0.40, 1.0)
}

/// Rewrites a `googleusercontent.com` image URL to ask for a square image of `size` pixels.
pub fn sized_avatar(url: &str, size: u32) -> String {
  if !url.contains("googleusercontent.com") {
    return url.to_string();
  }
  let slash = url.rfind('/').unwrap_or(0);
  if let Some(eq) = url[slash..].rfind('=') {
    let eq = slash + eq;
    let tail = &url[eq + 1..];
    let mut chars = tail.chars();
    let sized = matches!(chars.next(), Some('s' | 'w' | 'h')) && chars.next().is_some_and(|c| c.is_ascii_digit());
    return if sized {
      format!("{}=s{}-c", &url[..eq], size)
    } else {
      url.to_string()
    };
  }
  if url.contains('?') {
    return url.to_string();
  }
  format!("{url}=s{size}-c")
}

/// Pixel size to request for an avatar shown at `logical` points.
pub fn avatar_px(logical: f32) -> u32 {
  if logical <= 32.0 { 64 } else { 96 }
}

#[cfg(test)]
mod tests {
  use super::{avatar_px, initials, rel_time, sized_avatar};

  #[test]
  fn initials_take_two_alnum_letters() {
    assert_eq!(initials("Ada Lovelace"), "AL");
    assert_eq!(initials("  ana"), "A");
    assert_eq!(initials("..."), "?");
    assert_eq!(initials(""), "?");
  }

  #[test]
  fn sized_avatar_rewrites_google_urls() {
    assert_eq!(
      sized_avatar("https://lh3.googleusercontent.com/a/A=s96-c", 64),
      "https://lh3.googleusercontent.com/a/A=s64-c"
    );
    assert_eq!(
      sized_avatar("https://lh3.googleusercontent.com/a/A", 64),
      "https://lh3.googleusercontent.com/a/A=s64-c"
    );
    assert_eq!(sized_avatar("https://example.com/a.png", 64), "https://example.com/a.png");
  }

  #[test]
  fn avatar_px_steps() {
    assert_eq!(avatar_px(24.0), 64);
    assert_eq!(avatar_px(32.0), 64);
    assert_eq!(avatar_px(40.0), 96);
  }

  #[test]
  fn rel_time_hides_missing_times() {
    assert_eq!(rel_time(0), "");
    assert_eq!(rel_time(-1), "");
  }
}

#[cfg(test)]
mod day_tests {
  use jiff::civil::date;

  use super::{day_label, day_span, recent};

  #[test]
  fn relative_labels_change_on_the_minute_and_at_the_civil_day_boundary() {
    assert_eq!(recent(59).as_deref(), Some("now"));
    assert_eq!(recent(60).as_deref(), Some("1 min"));
    assert_eq!(recent(3599).as_deref(), Some("59 min"));
    assert_eq!(recent(3600), None);
    let today = date(2027, 1, 1);
    assert_eq!(day_label(today, today), "Today");
    assert_eq!(day_label(date(2026, 12, 31), today), "Yesterday");
    assert_eq!(day_label(date(2026, 12, 30), today), "Wednesday, Dec 30, 2026");
  }

  #[test]
  fn day_span_holds_its_time_and_the_rest_of_its_day() {
    let t = 1_700_000_000_000_000;
    let (key, span) = day_span(t);
    assert!(span.contains(&t));
    assert_eq!(day_span(span.start).0, key);
    assert_eq!(day_span(span.end - 1).0, key);
    if span.end - span.start > 1 {
      assert_eq!(day_span(span.end).0, key + 1);
    }
  }
}

#[cfg(test)]
mod time_tests {
  use jiff::civil::{Time, time};

  use super::{hour_text, range_text, time_text};

  fn at(hour: i8, minute: i8) -> Time {
    time(hour, minute, 0, 0)
  }

  #[test]
  fn times_read_one_way_on_a_12_hour_clock() {
    assert_eq!(time_text(at(7, 24), false), "7:24 AM");
    assert_eq!(time_text(at(0, 5), false), "12:05 AM");
    assert_eq!(time_text(at(12, 0), false), "12:00 PM");
    assert_eq!(
      (hour_text(0, false), hour_text(12, false), hour_text(13, false)),
      ("12 AM".into(), "12 PM".into(), "1 PM".into())
    );
    assert_eq!(range_text(at(11, 0), at(12, 0), false), "11 AM – 12 PM");
    assert_eq!(range_text(at(10, 0), at(11, 30), false), "10 – 11:30 AM");
    assert_eq!(range_text(at(13, 45), at(14, 45), false), "1:45 – 2:45 PM");
    assert_eq!(range_text(at(23, 0), at(0, 0), false), "11 PM – 12 AM");
  }

  #[test]
  fn times_keep_their_minutes_on_a_24_hour_clock() {
    assert_eq!(time_text(at(7, 24), true), "7:24");
    assert_eq!(time_text(at(19, 0), true), "19:00");
    assert_eq!((hour_text(0, true), hour_text(13, true)), ("0:00".into(), "13:00".into()));
    assert_eq!(range_text(at(11, 0), at(12, 0), true), "11:00 – 12:00");
  }
}
