//! Calendar date and layout math: which days a view shows, where events sit in a day column or a row of days, and
//! how times read. No GPUI here.

use std::collections::HashSet;

use gchat_core::{CalendarEvent, Micros, boundary_date, local_midnight};
use jiff::civil::Date;
use jiff::{Span, Timestamp, ZonedDateTime};
use serde::{Deserialize, Serialize};

pub const MINUTE: Micros = 60_000_000;
pub const HOUR: Micros = 60 * MINUTE;
pub const DAY: Micros = 24 * HOUR;
/// Minutes in a day column.
pub const DAY_MINUTES: u16 = 24 * 60;
/// Days the Schedule view lists from its first one.
const SCHEDULE_DAYS: u64 = 62;
/// A block is drawn at least this long, so a short event still shows its title.
const MIN_BLOCK_MINUTES: u16 = 25;

/// How the calendar lays out time, as Google Calendar's views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
  Day,
  #[default]
  Week,
  Month,
  Year,
  /// A list of the coming events, by day.
  Schedule,
  FourDays,
}

impl Mode {
  pub const ALL: [Self; 6] = [Self::Day, Self::Week, Self::Month, Self::Year, Self::Schedule, Self::FourDays];

  pub fn label(self) -> &'static str {
    match self {
      Self::Day => tr!("calendar.day"),
      Self::Week => tr!("calendar.week"),
      Self::Month => tr!("calendar.month"),
      Self::Year => tr!("calendar.year"),
      Self::Schedule => tr!("calendar.schedule"),
      Self::FourDays => tr!("calendar.four_days"),
    }
  }

  /// The key that switches to this view, as in Google Calendar.
  pub const fn key(self) -> &'static str {
    match self {
      Self::Day => "d",
      Self::Week => "w",
      Self::Month => "m",
      Self::Year => "y",
      Self::Schedule => "a",
      Self::FourDays => "x",
    }
  }

  /// Day, 4 days, and Week draw hours down the side.
  pub const fn has_hours(self) -> bool {
    matches!(self, Self::Day | Self::Week | Self::FourDays)
  }
}

/// The whole part of a positive measure, for counting lanes and minutes from pixels.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "a pixel measure clamped to what the type holds"
)]
pub fn whole(value: f32) -> u16 {
  value.clamp(0., f32::from(u16::MAX)) as u16
}

pub fn today() -> Date {
  ZonedDateTime::now().date()
}

pub fn now_micros() -> Micros {
  Timestamp::now().as_microsecond()
}

pub fn local(time: Micros) -> ZonedDateTime {
  gchat_core::local_time(time).unwrap_or_else(ZonedDateTime::now)
}

pub fn date_of(time: Micros) -> Date {
  local(time).date()
}

/// Local midnight at the start of `date`.
pub fn day_start(date: Date) -> Micros {
  local_midnight(date).unwrap_or_default()
}

/// `date` moved by `days` either way, none past the ends of the calendar.
fn shift(date: Date, days: i64) -> Option<Date> {
  date.checked_add(Span::new().try_days(days).ok()?).ok()
}

pub fn add_days(date: Date, days: u64) -> Date {
  i64::try_from(days).ok().and_then(|days| shift(date, days)).unwrap_or(date)
}

pub fn sub_days(date: Date, days: u64) -> Date {
  i64::try_from(days).ok().and_then(|days| shift(date, -days)).unwrap_or(date)
}

pub fn month_start(date: Date) -> Date {
  date.first_of_month()
}

/// `date` moved by whole months, on the same day when that month has it, else on its last day.
pub fn add_months(date: Date, months: u32, forward: bool) -> Date {
  let months = if forward {
    i64::from(months)
  } else {
    -i64::from(months)
  };
  Span::new()
    .try_months(months)
    .ok()
    .and_then(|span| date.checked_add(span).ok())
    .unwrap_or(date)
}

/// Whole weeks covering the month, starting on the region's first day of the week.
pub fn month_weeks(anchor: Date) -> Vec<Vec<Date>> {
  let first = month_start(anchor);
  let next = add_months(first, 1, true);
  let mut weeks = Vec::new();
  let mut day = crate::dates::week_start(first);
  while day < next {
    weeks.push((0..7).map(|offset| add_days(day, offset)).collect());
    day = add_days(day, 7);
  }
  weeks
}

/// The days a view shows, in order. The Year view answers its whole year.
pub fn days(mode: Mode, anchor: Date) -> Vec<Date> {
  let run = |first: Date, count: u64| (0..count).map(|offset| add_days(first, offset)).collect();
  match mode {
    Mode::Day => vec![anchor],
    Mode::FourDays => run(anchor, 4),
    Mode::Week => run(crate::dates::week_start(anchor), 7),
    Mode::Month => month_weeks(anchor).into_iter().flatten().collect(),
    Mode::Schedule => run(anchor, SCHEDULE_DAYS),
    Mode::Year => {
      let first = anchor.first_of_year();
      let count = if first.in_leap_year() { 366 } else { 365 };
      run(first, count)
    },
  }
}

/// The time a view covers: from the start of its first day to the end of its last.
pub fn range(mode: Mode, anchor: Date) -> (Micros, Micros) {
  let days = days(mode, anchor);
  let first = days.first().copied().unwrap_or(anchor);
  let last = days.last().copied().unwrap_or(anchor);
  (day_start(first), day_start(add_days(last, 1)))
}

/// The date the previous or next button goes to.
pub fn step(mode: Mode, anchor: Date, forward: bool) -> Date {
  let by_days = |days: u64| {
    if forward {
      add_days(anchor, days)
    } else {
      sub_days(anchor, days)
    }
  };
  match mode {
    Mode::Day => by_days(1),
    Mode::FourDays => by_days(4),
    Mode::Week => by_days(7),
    Mode::Month | Mode::Schedule => add_months(month_start(anchor), 1, forward),
    Mode::Year => add_months(anchor, 12, forward),
  }
}

/// What the toolbar names the time on screen.
pub fn title(mode: Mode, anchor: Date) -> String {
  match mode {
    Mode::Day => crate::dates::long_date(anchor),
    Mode::Month => crate::dates::month_year(anchor),
    Mode::Year => anchor.year().to_string(),
    Mode::Week | Mode::FourDays | Mode::Schedule => {
      let days = days(mode, anchor);
      crate::dates::month_range(days.first().copied().unwrap_or(anchor), days.last().copied().unwrap_or(anchor))
    },
  }
}

/// Whether an event goes in the all-day strip: it is all-day, or runs for a day or more.
pub const fn is_banner(event: &CalendarEvent) -> bool {
  event.all_day || event.end - event.start >= DAY
}

/// The first and the last day an event touches. An event that ends at midnight does not touch the day after.
pub fn event_days(event: &CalendarEvent) -> (Date, Date) {
  if event.all_day {
    let first = boundary_date(event.start).unwrap_or_else(|| date_of(event.start));
    let after = boundary_date(event.end).unwrap_or(first);
    return (first, sub_days(after, 1).max(first));
  }
  let first = date_of(event.start);
  (first, date_of(event.end - 1).max(first))
}

/// A timed event in a day column: its minutes of that day, and which of how many side-by-side columns it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
  /// Index into the events given.
  pub event: usize,
  pub start: u16,
  /// At least `MIN_BLOCK_MINUTES` after `start`.
  pub end: u16,
  pub column: u16,
  pub columns: u16,
}

fn minute_of(time: Micros, day: Micros) -> u16 {
  let minutes = ((time - day) / MINUTE).clamp(0, i64::from(DAY_MINUTES));
  u16::try_from(minutes).unwrap_or(DAY_MINUTES)
}

/// The timed events of `day`, laid out so that overlapping ones sit side by side.
pub fn day_blocks(events: &[CalendarEvent], day: Date) -> Vec<Block> {
  let (from, until) = (day_start(day), day_start(add_days(day, 1)));
  let mut blocks: Vec<Block> = events
    .iter()
    .enumerate()
    .filter(|(_, event)| !is_banner(event) && event.start < until && event.end.max(event.start + 1) > from)
    .map(|(index, event)| {
      let start = minute_of(event.start, from).min(DAY_MINUTES - MIN_BLOCK_MINUTES);
      let end = minute_of(event.end, from).max(start + MIN_BLOCK_MINUTES);
      Block {
        event: index,
        start,
        end,
        column: 0,
        columns: 1,
      }
    })
    .collect();
  blocks.sort_by_key(|block| (block.start, std::cmp::Reverse(block.end)));

  // A cluster is a run of blocks that overlap one another in a chain; its blocks share the column count.
  let mut cluster_from = 0;
  let mut cluster_end = 0;
  let mut column_ends: Vec<u16> = Vec::new();
  let close = |blocks: &mut [Block], from: usize, columns: usize| {
    let columns = u16::try_from(columns).unwrap_or(u16::MAX).max(1);
    for block in blocks.iter_mut().skip(from) {
      block.columns = columns;
    }
  };
  for index in 0..blocks.len() {
    let Some(block) = blocks.get(index).copied() else {
      break;
    };
    if block.start >= cluster_end && index > cluster_from {
      let (done, _) = blocks.split_at_mut(index);
      close(done, cluster_from, column_ends.len());
      cluster_from = index;
      column_ends.clear();
    }
    let free = column_ends.iter().position(|end| *end <= block.start);
    let column = free.unwrap_or(column_ends.len());
    match column_ends.get_mut(column) {
      Some(end) => *end = block.end,
      None => column_ends.push(block.end),
    }
    if let Some(held) = blocks.get_mut(index) {
      held.column = u16::try_from(column).unwrap_or(u16::MAX);
    }
    cluster_end = cluster_end.max(block.end);
  }
  close(&mut blocks, cluster_from, column_ends.len());
  blocks
}

/// An event across consecutive days of one row: the day columns it covers and the lane it sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
  /// Index into the events given.
  pub event: usize,
  pub first: u8,
  pub last: u8,
  pub lane: u16,
  /// The event starts before this run, or goes on after it.
  pub open_start: bool,
  pub open_end: bool,
  /// Drawn as a filled bar (an all-day strip event) rather than as a line with a time.
  pub banner: bool,
}

/// A row of days with its events placed in lanes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Row {
  pub runs: Vec<Run>,
  /// Per day, how many events did not fit.
  pub more: Vec<u16>,
  /// Lanes in use, counting the one that says how many more.
  pub lanes: u16,
}

/// Places the events of a row of consecutive `days` in at most `lanes` lanes. With `timed` off, only the all-day
/// strip's events are placed. A day with more events than lanes keeps its last lane to say how many more.
pub fn row(events: &[CalendarEvent], days: &[Date], lanes: u16, timed: bool) -> Row {
  let (Some(first_day), Some(last_day)) = (days.first().copied(), days.last().copied()) else {
    return Row::default();
  };
  let column = |date: Date| {
    let offset = date.max(first_day).since(first_day).map_or(i32::MAX, |span| span.get_days());
    u8::try_from(offset).unwrap_or(u8::MAX)
  };
  // Bars first, the longer ones on top, then the timed events in order.
  let mut picks: Vec<(usize, Date, Date, bool)> = events
    .iter()
    .enumerate()
    .filter(|(_, event)| timed || is_banner(event))
    .map(|(index, event)| {
      let (first, last) = event_days(event);
      (index, first, last, is_banner(event))
    })
    .filter(|(_, first, last, _)| *first <= last_day && *last >= first_day)
    .collect();
  picks.sort_by_key(|(index, first, last, banner)| (!banner, *first, std::cmp::Reverse(*last), *index));

  let mut taken: Vec<Vec<bool>> = vec![Vec::new(); days.len()];
  let mut placed: Vec<Run> = Vec::new();
  for (event, first, last, banner) in picks {
    let (from, to) = (column(first), column(last.min(last_day)));
    let span = usize::from(from)..=usize::from(to);
    let free = |lane: usize| {
      taken
        .iter()
        .enumerate()
        .filter(|(day, _)| span.contains(day))
        .all(|(_, lanes)| !lanes.get(lane).copied().unwrap_or(false))
    };
    // Every lane in use is below this length, so the one at it is free.
    let deepest = taken.iter().map(Vec::len).max().unwrap_or(0);
    let lane = (0..=deepest).find(|lane| free(*lane)).unwrap_or(deepest);
    for lanes in taken
      .iter_mut()
      .enumerate()
      .filter(|(day, _)| span.contains(day))
      .map(|(_, l)| l)
    {
      if lanes.len() <= lane {
        lanes.resize(lane + 1, false);
      }
      if let Some(slot) = lanes.get_mut(lane) {
        *slot = true;
      }
    }
    placed.push(Run {
      event,
      first: from,
      last: to,
      lane: u16::try_from(lane).unwrap_or(u16::MAX),
      open_start: first < first_day,
      open_end: last > last_day,
      banner,
    });
  }

  // A day that needs more lanes than there are shows one fewer, and counts the rest.
  let limits: Vec<u16> = taken
    .iter()
    .map(|day| {
      if day.len() > usize::from(lanes) {
        lanes.saturating_sub(1)
      } else {
        lanes
      }
    })
    .collect();
  let limit = |day: u8| limits.get(usize::from(day)).copied().unwrap_or(lanes);
  let mut out = Row {
    runs: Vec::new(),
    more: vec![0; days.len()],
    lanes: 0,
  };
  for run in placed {
    // Split into the stretches of days where its lane shows.
    let mut open: Option<u8> = None;
    for day in run.first..=run.last {
      let shown = run.lane < limit(day);
      if !shown && let Some(count) = out.more.get_mut(usize::from(day)) {
        *count += 1;
      }
      match (shown, open) {
        (true, None) => open = Some(day),
        (false, Some(from)) => {
          out.runs.push(Run {
            first: from,
            last: day - 1,
            open_start: run.open_start || from > run.first,
            open_end: true,
            ..run
          });
          open = None;
        },
        _ => {},
      }
    }
    if let Some(from) = open {
      out.runs.push(Run {
        first: from,
        open_start: run.open_start || from > run.first,
        ..run
      });
    }
  }
  let used = taken.iter().map(Vec::len).max().unwrap_or(0);
  out.lanes = u16::try_from(used).unwrap_or(u16::MAX).min(lanes);
  out
}

/// The days of `days` that have an event, for the Year view's marks.
pub fn busy_days(events: &[CalendarEvent]) -> HashSet<Date> {
  let mut busy = HashSet::new();
  for event in events {
    let (first, last) = event_days(event);
    let mut day = first;
    while day <= last {
      busy.insert(day);
      day = add_days(day, 1);
    }
  }
  busy
}

/// The events of each day from `first`, for the Schedule view: only days that have one, an event that spans days on
/// each of them, all-day ones first.
pub fn agenda(events: &[CalendarEvent], days: &[Date]) -> Vec<(Date, Vec<usize>)> {
  days
    .iter()
    .filter_map(|day| {
      let mut held: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, event)| {
          let (first, last) = event_days(event);
          first <= *day && last >= *day
        })
        .map(|(index, _)| index)
        .collect();
      held.sort_by_key(|index| events.get(*index).map(|event| (!is_banner(event), event.start)));
      (!held.is_empty()).then_some((*day, held))
    })
    .collect()
}

/// `7:24 AM` (`7:24` on a 24-hour clock): an event's start on its own, through `util::time_text`.
pub fn clock(time: Micros) -> String {
  clock_with(time, crate::clock::is_24_hour())
}

/// `clock`, on a 24-hour clock when `h24`.
fn clock_with(time: Micros, h24: bool) -> String {
  crate::util::time_text(local(time).time(), h24)
}

/// `7 – 7:30 AM`, `11:30 AM – 12:30 PM` (`7:00 – 7:30` on a 24-hour clock): a start and an end on one day, through
/// `util::range_text`.
pub fn clock_range(start: Micros, end: Micros) -> String {
  clock_range_with(start, end, crate::clock::is_24_hour())
}

/// `clock_range`, on a 24-hour clock when `h24`.
fn clock_range_with(start: Micros, end: Micros, h24: bool) -> String {
  crate::util::range_text(local(start).time(), local(end).time(), h24)
}

/// `12 AM`, `1 PM` (`0:00`, `13:00` on a 24-hour clock): the label of an hour line, through `util::hour_text`.
pub fn hour_label(hour: u8) -> String {
  crate::util::hour_text(i8::try_from(hour).unwrap_or(0), crate::clock::is_24_hour())
}

/// When an event is, in words: `Friday, November 13 ⋅ 11:30 AM – 12:30 PM`, `Thursday, November 26`,
/// `Nov 30 – Dec 2, 2026`.
pub fn when_line(event: &CalendarEvent) -> String {
  when_line_with(event, crate::clock::is_24_hour())
}

/// `when_line`, on a 24-hour clock when `h24`.
fn when_line_with(event: &CalendarEvent, h24: bool) -> String {
  let (first, last) = event_days(event);
  if event.all_day {
    if first == last {
      return crate::dates::full_weekday_month_day(first);
    }
    return crate::dates::date_range(first, last);
  }
  if first == last {
    return format!(
      "{} ⋅ {}",
      crate::dates::full_weekday_month_day(first),
      clock_range_with(event.start, event.end, h24)
    );
  }
  format!(
    "{}, {} – {}, {}",
    crate::dates::day(first),
    clock_with(event.start, h24),
    crate::dates::day(last),
    clock_with(event.end, h24)
  )
}

/// When an event starts, as its reminder says it: `Starting now`, `In 10 minutes`, `In 1 hour`, `In 2 hours 30
/// minutes`.
pub fn starts_in(minutes: u32) -> String {
  match (minutes / 60, minutes % 60) {
    (0, 0) => tr!("calendar.starts_now").to_owned(),
    (0, rest) => trn!("calendar.starts_minutes", rest),
    (hours, 0) => trn!("calendar.starts_hours", hours),
    (hours, rest) => trn!("calendar.starts_hours_minutes", hours, minutes = trn!("calendar.minutes", rest)),
  }
}

/// A missing title gets a label only for display, never in an editable or stored event.
pub fn event_title(title: &str) -> &str {
  if title.is_empty() {
    tr!("common.no_title")
  } else {
    title
  }
}

/// Both the editor and the event card show custom reminders set on another device.
pub fn reminder_time(minutes: u32) -> String {
  match minutes {
    0 => tr!("calendar.at_event_time").to_owned(),
    _ if minutes.is_multiple_of(1440) => trn!("calendar.days_before", minutes / 1440),
    _ if minutes.is_multiple_of(60) => trn!("calendar.hours_before", minutes / 60),
    _ => trn!("calendar.minutes_before", minutes),
  }
}

/// Room kept between the event card and the event it is about.
pub const CARD_GAP: f32 = 8.0;
/// Room kept between the event card and the window's edges.
pub const CARD_MARGIN: f32 = 12.0;

/// A rectangle in window pixels, from its top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
  pub x: f32,
  pub y: f32,
  pub width: f32,
  pub height: f32,
}

impl Rect {
  /// How much of `other` this one covers, in square pixels.
  fn overlap(self, other: Self) -> f32 {
    let across = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
    let down = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
    across.max(0.) * down.max(0.)
  }
}

/// Where the event card of `card` size (width, height) goes, by its top left corner, in a window of `window` size,
/// for the event drawn at `event`: beside the event's trailing side, `CARD_GAP` from it with their tops aligned, or
/// beside its leading side when the trailing one has no room. Always `CARD_MARGIN` inside the window. When neither
/// side has room, the place beside, under, or over the event that covers least of it.
pub fn card_place(event: Rect, card: (f32, f32), window: (f32, f32)) -> (f32, f32) {
  let (width, height) = card;
  let fit_x = |x: f32| x.min(window.0 - CARD_MARGIN - width).max(CARD_MARGIN);
  let fit_y = |y: f32| y.min(window.1 - CARD_MARGIN - height).max(CARD_MARGIN);
  let top = fit_y(event.y);
  let trailing = event.x + event.width + CARD_GAP;
  if trailing + width <= window.0 - CARD_MARGIN {
    return (trailing, top);
  }
  let leading = event.x - CARD_GAP - width;
  if leading >= CARD_MARGIN {
    return (leading, top);
  }
  let places = [
    (fit_x(trailing), top),
    (fit_x(leading), top),
    (fit_x(event.x), fit_y(event.y + event.height + CARD_GAP)),
    (fit_x(event.x), fit_y(event.y - CARD_GAP - height)),
  ];
  let covered = |(x, y): (f32, f32)| Rect { x, y, width, height }.overlap(event);
  places
    .into_iter()
    .min_by(|a, b| covered(*a).total_cmp(&covered(*b)))
    .unwrap_or((CARD_MARGIN, top))
}

#[cfg(test)]
mod card_tests {
  use super::{CARD_GAP, CARD_MARGIN, Rect, card_place};

  const CARD: (f32, f32) = (380., 300.);
  const WINDOW: (f32, f32) = (1200., 800.);

  fn event(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect { x, y, width, height }
  }

  #[test]
  fn the_card_opens_beside_the_trailing_side() {
    assert_eq!(card_place(event(200., 150., 120., 48.), CARD, WINDOW), (320. + CARD_GAP, 150.));
  }

  #[test]
  fn the_card_flips_to_the_leading_side_without_room() {
    assert_eq!(
      card_place(event(900., 150., 120., 48.), CARD, WINDOW),
      (900. - CARD_GAP - 380., 150.)
    );
  }

  #[test]
  fn the_card_stays_inside_the_bottom_of_the_window() {
    let (_, y) = card_place(event(200., 700., 120., 48.), CARD, WINDOW);
    assert_eq!(y, 800. - CARD_MARGIN - 300.);
  }

  #[test]
  fn with_no_room_on_either_side_the_card_covers_least_of_the_event() {
    // A wide event at the top of a narrow window: under it covers none of it.
    let wide = event(40., 60., 520., 40.);
    let (x, y) = card_place(wide, CARD, (600., 800.));
    assert_eq!((x, y), (40., 100. + CARD_GAP));
    // A window too small for anything to miss it: still inside the window.
    let (x, y) = card_place(event(0., 0., 400., 400.), CARD, (400., 400.));
    assert!(x >= CARD_MARGIN && y >= CARD_MARGIN);
  }
}

#[cfg(test)]
mod tests {
  use gchat_core::{EventKind, Reminder, Visibility};

  use super::*;

  fn date(year: i16, month: i8, day: i8) -> Date {
    Date::new(year, month, day).expect("a date")
  }

  fn timed(day: Date, from: (i64, i64), to: (i64, i64)) -> CalendarEvent {
    let base = day_start(day);
    CalendarEvent {
      id: format!("e-{}-{}", from.0, from.1),
      calendar_id: "c".into(),
      title: "Sync".into(),
      start: base + from.0 * HOUR + from.1 * MINUTE,
      end: base + to.0 * HOUR + to.1 * MINUTE,
      all_day: false,
      location: String::new(),
      description: String::new(),
      meet_url: None,
      link: String::new(),
      color: None,
      color_id: None,
      guests: Vec::new(),
      organizer: String::new(),
      series: None,
      kind: EventKind::Event,
      busy: true,
      visibility: Visibility::Default,
      reminder: Reminder::Default,
      can_edit: true,
      can_delete: true,
      my_rsvp: None,
    }
  }

  fn whole(first: Date, last: Date) -> CalendarEvent {
    CalendarEvent {
      start: day_start(first),
      end: day_start(add_days(last, 1)),
      all_day: true,
      ..timed(first, (0, 0), (0, 0))
    }
  }

  #[test]
  fn weeks_start_on_sunday_and_cover_the_month() {
    // November 2026 starts on a Sunday and ends on a Monday: five weeks, the last one into December.
    let weeks = month_weeks(date(2026, 11, 13));
    assert_eq!(weeks.len(), 5);
    assert_eq!(weeks.first().and_then(|week| week.first()), Some(&date(2026, 11, 1)));
    assert_eq!(weeks.last().and_then(|week| week.last()), Some(&date(2026, 12, 5)));
    assert_eq!(crate::dates::week_start(date(2026, 11, 13)), date(2026, 11, 8));
    assert_eq!(month_weeks(date(2026, 8, 10)).len(), 6);
  }

  #[test]
  fn titles_name_one_or_two_months() {
    assert_eq!(title(Mode::Day, date(2026, 11, 13)), "November 13, 2026");
    assert_eq!(title(Mode::Week, date(2026, 11, 13)), "November 2026");
    assert_eq!(title(Mode::Week, date(2026, 12, 1)), "Nov – Dec 2026");
    assert_eq!(title(Mode::FourDays, date(2026, 12, 30)), "Dec 2026 – Jan 2027");
    assert_eq!(title(Mode::Year, date(2026, 11, 13)), "2026");
  }

  #[test]
  fn steps_follow_the_view() {
    assert_eq!(step(Mode::Week, date(2026, 11, 13), true), date(2026, 11, 20));
    assert_eq!(step(Mode::FourDays, date(2026, 11, 13), false), date(2026, 11, 9));
    assert_eq!(step(Mode::Month, date(2026, 1, 31), true), date(2026, 2, 1));
    assert_eq!(step(Mode::Year, date(2028, 2, 29), true), date(2029, 2, 28));
  }

  #[test]
  fn the_year_view_covers_the_whole_year() {
    assert_eq!(days(Mode::Year, date(2028, 5, 5)).len(), 366);
    let (start, end) = range(Mode::Year, date(2026, 5, 5));
    assert_eq!((date_of(start), date_of(end)), (date(2026, 1, 1), date(2027, 1, 1)));
  }

  #[test]
  fn overlapping_events_share_the_column() {
    let day = date(2026, 11, 13);
    let events = vec![
      timed(day, (9, 0), (10, 0)),
      timed(day, (9, 30), (10, 30)),
      timed(day, (10, 0), (11, 0)),
      timed(day, (14, 0), (15, 0)),
    ];
    let blocks = day_blocks(&events, day);
    let of = |event: usize| blocks.iter().find(|block| block.event == event).copied().expect("placed");
    assert_eq!((of(0).column, of(0).columns), (0, 2));
    assert_eq!((of(1).column, of(1).columns), (1, 2));
    // Starts as the first one ends: it takes that column again.
    assert_eq!((of(2).column, of(2).columns), (0, 2));
    assert_eq!((of(3).column, of(3).columns), (0, 1));
    assert_eq!((of(3).start, of(3).end), (14 * 60, 15 * 60));
  }

  #[test]
  fn short_and_late_events_keep_a_readable_block() {
    let day = date(2026, 11, 13);
    let blocks = day_blocks(&[timed(day, (9, 0), (9, 5)), timed(day, (23, 55), (24, 30))], day);
    assert_eq!(blocks.first().map(|block| block.end - block.start), Some(MIN_BLOCK_MINUTES));
    assert_eq!(blocks.get(1).map(|block| block.end), Some(DAY_MINUTES));
    // The part after midnight is on the next day.
    assert_eq!(day_blocks(&[timed(day, (23, 55), (24, 30))], add_days(day, 1)).len(), 1);
  }

  #[test]
  fn all_day_events_end_on_their_last_day() {
    let event = whole(date(2026, 11, 26), date(2026, 11, 27));
    assert_eq!(event_days(&event), (date(2026, 11, 26), date(2026, 11, 27)));
    let night = timed(date(2026, 11, 13), (22, 0), (24, 0));
    assert_eq!(event_days(&night), (date(2026, 11, 13), date(2026, 11, 13)));
    assert!(is_banner(&event) && !is_banner(&night));
  }

  #[test]
  fn rows_stack_bars_over_timed_events_and_count_the_rest() {
    let week = days(Mode::Week, date(2026, 11, 13));
    let monday = date(2026, 11, 9);
    let events = vec![
      timed(monday, (9, 0), (10, 0)),
      whole(date(2026, 11, 7), date(2026, 11, 10)),
      timed(monday, (11, 0), (12, 0)),
      timed(monday, (13, 0), (14, 0)),
    ];
    let placed = row(&events, &week, 3, true);
    let bar = placed.runs.iter().find(|run| run.event == 1).expect("the bar");
    assert_eq!((bar.first, bar.last, bar.lane), (0, 2, 0));
    assert!(bar.open_start && !bar.open_end && bar.banner);
    // Monday holds four things in three lanes: two show, and the last lane counts the other two.
    assert_eq!(placed.more, vec![0, 2, 0, 0, 0, 0, 0]);
    assert!(placed.runs.iter().any(|run| run.event == 0 && run.lane == 1));
    assert!(placed.runs.iter().all(|run| run.event != 2 && run.event != 3));
    assert_eq!(placed.lanes, 3);

    let strip = row(&events, &week, 4, false);
    assert_eq!(strip.runs.len(), 1);
    assert_eq!(strip.lanes, 1);
  }

  #[test]
  fn a_bar_hidden_on_a_crowded_day_shows_on_the_others() {
    let week = days(Mode::Week, date(2026, 11, 13));
    let tuesday = date(2026, 11, 10);
    let events = vec![
      whole(date(2026, 11, 9), date(2026, 11, 11)),
      whole(date(2026, 11, 9), date(2026, 11, 11)),
      whole(tuesday, tuesday),
    ];
    let placed = row(&events, &week, 2, true);
    let second: Vec<(u8, u8)> = placed
      .runs
      .iter()
      .filter(|run| run.event == 1)
      .map(|run| (run.first, run.last))
      .collect();
    assert_eq!(second, vec![(1, 1), (3, 3)]);
    assert_eq!(placed.more, vec![0, 0, 2, 0, 0, 0, 0]);
  }

  #[test]
  fn the_agenda_lists_days_with_events() {
    let first = date(2026, 11, 13);
    let events = vec![
      timed(add_days(first, 1), (9, 0), (10, 0)),
      whole(add_days(first, 1), add_days(first, 2)),
    ];
    let listed = agenda(&events, &days(Mode::Schedule, first));
    assert_eq!(listed.len(), 2);
    assert_eq!(listed.first(), Some(&(add_days(first, 1), vec![1, 0])));
    assert_eq!(busy_days(&events).len(), 2);
  }

  #[test]
  fn times_read_in_the_one_style() {
    let day = date(2026, 11, 13);
    let morning = timed(day, (7, 0), (7, 30));
    assert_eq!(clock_with(morning.start, false), "7:00 AM");
    assert_eq!(clock_range_with(morning.start, morning.end, false), "7 – 7:30 AM");
    let noon = timed(day, (11, 30), (12, 30));
    assert_eq!(clock_range_with(noon.start, noon.end, false), "11:30 AM – 12:30 PM");
    assert_eq!(when_line_with(&noon, false), "Friday, November 13 ⋅ 11:30 AM – 12:30 PM");
    assert_eq!(
      when_line_with(&whole(date(2026, 11, 30), date(2026, 12, 2)), false),
      "Nov 30 – Dec 2, 2026"
    );
    assert_eq!(when_line_with(&whole(day, day), false), "Friday, November 13");
  }

  #[test]
  fn times_read_on_a_24_hour_clock() {
    let day = date(2026, 11, 13);
    let morning = timed(day, (7, 0), (7, 30));
    assert_eq!(clock_with(morning.start, true), "7:00");
    assert_eq!(clock_range_with(morning.start, morning.end, true), "7:00 – 7:30");
    let noon = timed(day, (11, 30), (12, 30));
    assert_eq!(clock_range_with(noon.start, noon.end, true), "11:30 – 12:30");
    assert_eq!(when_line_with(&noon, true), "Friday, November 13 ⋅ 11:30 – 12:30");
  }
}

#[cfg(test)]
mod starts_in_tests {
  use super::{reminder_time, starts_in};

  #[test]
  fn custom_reminders_use_the_largest_exact_unit() {
    assert_eq!(reminder_time(0), "At the time of the event");
    assert_eq!(reminder_time(1), "1 minute before");
    assert_eq!(reminder_time(61), "61 minutes before");
    assert_eq!(reminder_time(120), "2 hours before");
    assert_eq!(reminder_time(1440), "1 day before");
    assert_eq!(reminder_time(2880), "2 days before");
  }

  #[test]
  fn a_reminder_says_when_its_event_starts() {
    assert_eq!(starts_in(0), "Starting now");
    assert_eq!(starts_in(1), "In 1 minute");
    assert_eq!(starts_in(10), "In 10 minutes");
    assert_eq!(starts_in(60), "In 1 hour");
    assert_eq!(starts_in(61), "In 1 hour 1 minute");
    assert_eq!(starts_in(150), "In 2 hours 30 minutes");
    assert_eq!(starts_in(1440), "In 24 hours");
  }
}
