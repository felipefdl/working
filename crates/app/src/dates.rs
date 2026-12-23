//! Regional display of Jiff civil dates and times. Working uses the Gregorian calendar for both arithmetic and display.

use std::fmt;
use std::sync::LazyLock;

use gpui_kit::component::date_picker::DateTime as PickerValue;
use icu_calendar::types::Weekday as IcuWeekday;
use icu_calendar::week::WeekInformation;
use icu_calendar::{Date as IcuDate, Gregorian};
use icu_datetime::fieldsets::{E, M, MD, MDE, T, YM, YMD, YMDE};
use icu_datetime::options::{Alignment, TimePrecision};
use icu_datetime::parts;
use icu_datetime::pattern::{DateTimePattern, FixedCalendarDateTimeNames, WeekdayNameLength};
use icu_datetime::preferences::HourCycle;
use icu_datetime::range::{FixedCalendarDateRangeFormatter, NoCalendarRangeFormatter};
use icu_datetime::{
  DateTimeFormatterLoadError, DateTimeFormatterPreferences, FixedCalendarDateTimeFormatter, FormattedDateTime,
  NoCalendarFormatter,
};
use icu_locale::subtags::Region;
use icu_locale::{Locale, locale};
use icu_time::Time as IcuTime;
use jiff::Span;
use jiff::civil::{Date, Time, Weekday};
use jiff_icu::ConvertFrom as _;
use writeable::{Part, PartsWrite, TryWriteable as _, Writeable};

pub(crate) static REGION: LazyLock<Locale> = LazyLock::new(|| {
  format_locale(
    gchat_core::language::region(),
    gchat_core::language::use_system_format_region(),
    crate::clock::format_region,
  )
});

// Only take the territory from the OS. Month and weekday names stay in the app's language.
fn format_locale(tag: &str, use_system: bool, system_region: impl FnOnce() -> Option<Region>) -> Locale {
  let mut locale = Locale::try_from_str(tag).unwrap_or_else(|error| {
    tracing::warn!(%tag, %error, "invalid formatting locale");
    locale!("en-US")
  });
  if use_system && let Some(region) = system_region() {
    locale.id.region = Some(region);
  }
  locale
}

// The locale is fixed at startup. ICU formatters can contain thread-local reference counts; cache each family on
// the thread that renders it, and only load the hour cycle in use. If compiled data fails to load, keep ISO values.
thread_local! {
  static DATES: Option<Dates> = cached(Dates::new(&REGION));
  static CLOCK_12: Option<Clock> = cached(Clock::new(&REGION, false));
  static CLOCK_24: Option<Clock> = cached(Clock::new(&REGION, true));
}

fn cached<T>(result: Result<T, impl fmt::Display>) -> Option<T> {
  result
    .inspect_err(|error| tracing::warn!(%error, "could not load regional date formats"))
    .ok()
}

fn gregorian(date: Date) -> IcuDate<Gregorian> {
  IcuDate::convert_from(date).to_calendar(Gregorian)
}

type Format<F> = FixedCalendarDateTimeFormatter<Gregorian, F>;
type Range<F> = FixedCalendarDateRangeFormatter<Gregorian, F>;

struct Dates {
  month_year: Format<YM>,
  month: Format<M>,
  short_month: Format<M>,
  day: Format<MD>,
  short_date: Format<YMD>,
  long_date: Format<YMD>,
  weekday: Format<E>,
  full_weekday: Format<E>,
  narrow_names: FixedCalendarDateTimeNames<Gregorian, E>,
  narrow_pattern: DateTimePattern,
  weekday_day: Format<MDE>,
  weekday_date: Format<YMDE>,
  full_weekday_month_day: Format<MDE>,
  date_range: Range<YMD>,
  weekday_range: Range<MDE>,
  month_range: Range<YM>,
}

impl Dates {
  fn new(locale: &Locale) -> Result<Self, Box<dyn std::error::Error>> {
    let prefs = locale.into();
    // A standalone narrow name is not necessarily the first letter of the abbreviated name.
    let mut narrow_names = FixedCalendarDateTimeNames::new_without_number_formatting(prefs);
    narrow_names.include_weekday_names(WeekdayNameLength::StandaloneNarrow)?;
    Ok(Self {
      month_year: Format::try_new(prefs, YM::long())?,
      month: Format::try_new(prefs, M::long())?,
      short_month: Format::try_new(prefs, M::medium())?,
      day: Format::try_new(prefs, MD::medium())?,
      short_date: Format::try_new(prefs, YMD::medium())?,
      long_date: Format::try_new(prefs, YMD::long())?,
      weekday: Format::try_new(prefs, E::medium())?,
      full_weekday: Format::try_new(prefs, E::long())?,
      narrow_names,
      narrow_pattern: DateTimePattern::try_from_pattern_str("ccccc")?,
      weekday_day: Format::try_new(prefs, MDE::medium())?,
      weekday_date: Format::try_new(prefs, YMDE::medium())?,
      full_weekday_month_day: Format::try_new(prefs, MDE::long())?,
      date_range: Range::try_new(prefs, YMD::medium())?,
      weekday_range: Range::try_new(prefs, MDE::medium())?,
      month_range: Range::try_new(prefs, YM::medium())?,
    })
  }

  fn narrow_weekday(&self, date: IcuDate<Gregorian>) -> String {
    let formatted = self.narrow_names.with_pattern_unchecked(&self.narrow_pattern).format(&date);
    match formatted.try_write_to_string() {
      Ok(text) => text.into_owned(),
      Err((error, _)) => {
        tracing::warn!(%error, "could not format a narrow weekday");
        self.weekday.format(&date).to_string()
      },
    }
  }

  fn full_weekday_day(&self, date: IcuDate<Gregorian>, year: bool) -> String {
    let formatted = if year {
      self.weekday_date.format(&date)
    } else {
      self.weekday_day.format(&date)
    };
    Label::new(Style::FullWeekday(&self.full_weekday.format(&date))).render(&formatted)
  }

  fn date_range(&self, start: Date, end: Date) -> String {
    Label::new(Style::Regular).render(&self.date_range.format(&gregorian(start), &gregorian(end)))
  }

  fn month_range(&self, start: Date, end: Date) -> String {
    if (start.year(), start.month()) == (end.year(), end.month()) {
      return self.month_year.format(&gregorian(start)).to_string();
    }
    Label::new(Style::Regular).render(&self.month_range.format(&gregorian(start), &gregorian(end)))
  }
}

fn on_date(date: Date, render: impl FnOnce(&Dates, &IcuDate<Gregorian>) -> String) -> String {
  DATES.with(|formats| {
    formats
      .as_ref()
      .map_or_else(|| date.to_string(), |f| render(f, &gregorian(date)))
  })
}

pub fn month_year(date: Date) -> String {
  on_date(date, |f, d| f.month_year.format(d).to_string())
}

pub fn month(date: Date) -> String {
  on_date(date, |f, d| f.month.format(d).to_string())
}

pub fn short_month(date: Date) -> String {
  on_date(date, |f, d| f.short_month.format(d).to_string())
}

pub fn day(date: Date) -> String {
  on_date(date, |f, d| f.day.format(d).to_string())
}

pub fn short_date(date: Date) -> String {
  on_date(date, |f, d| f.short_date.format(d).to_string())
}

pub fn long_date(date: Date) -> String {
  on_date(date, |f, d| f.long_date.format(d).to_string())
}

pub fn weekday(date: Date) -> String {
  weekday_name(date.weekday())
}

pub fn weekday_name(weekday: Weekday) -> String {
  DATES.with(|formats| {
    formats.as_ref().map_or_else(
      || weekday.to_monday_one_offset().to_string(),
      |f| f.weekday.format(&IcuWeekday::convert_from(weekday)).to_string(),
    )
  })
}

pub fn narrow_weekday(date: Date) -> String {
  on_date(date, |f, d| f.narrow_weekday(*d))
}

pub fn weekday_day(date: Date) -> String {
  on_date(date, |f, d| f.weekday_day.format(d).to_string())
}

pub fn weekday_date(date: Date) -> String {
  on_date(date, |f, d| f.weekday_date.format(d).to_string())
}

pub fn full_weekday_day(date: Date) -> String {
  on_date(date, |f, d| f.full_weekday_day(*d, false))
}

pub fn full_weekday_date(date: Date) -> String {
  on_date(date, |f, d| f.full_weekday_day(*d, true))
}

pub fn full_weekday_month_day(date: Date) -> String {
  on_date(date, |f, d| f.full_weekday_month_day.format(d).to_string())
}

/// Inclusive dates, sharing the month and year where the locale permits.
pub fn date_range(start: Date, end: Date) -> String {
  DATES.with(|f| {
    f.as_ref()
      .map_or_else(|| format!("{start}/{end}"), |f| f.date_range(start, end))
  })
}

/// The calendar title spells out one month and abbreviates the ends of a range.
pub fn month_range(start: Date, end: Date) -> String {
  DATES.with(|f| {
    f.as_ref()
      .map_or_else(|| format!("{start}/{end}"), |f| f.month_range(start, end))
  })
}

pub fn picker_date(value: PickerValue) -> String {
  match value {
    PickerValue::Single(Some(date)) => weekday_date(date.date()),
    PickerValue::Range(Some(start), Some(end)) => date_range(start.date(), end.date()),
    _ => String::new(),
  }
}

pub fn picker_day(value: PickerValue) -> String {
  match value {
    PickerValue::Single(Some(date)) => weekday_day(date.date()),
    PickerValue::Range(Some(start), Some(end)) => DATES.with(|f| {
      let (start, end) = (start.date(), end.date());
      f.as_ref().map_or_else(
        || format!("{start}/{end}"),
        |f| Label::new(Style::Regular).render(&f.weekday_range.format(&gregorian(start), &gregorian(end))),
      )
    }),
    _ => String::new(),
  }
}

fn first_day(locale: &Locale) -> Weekday {
  cached(WeekInformation::try_new(locale.into()))
    .map_or(Weekday::Sunday, |info| Weekday::convert_from(info.first_weekday))
}

pub fn first_weekday() -> Weekday {
  static FIRST: LazyLock<Weekday> = LazyLock::new(|| first_day(&REGION));
  *FIRST
}

fn start_of_week(date: Date, first: Weekday) -> Date {
  date.saturating_sub(Span::new().days(date.weekday().since(first)))
}

pub fn week_start(date: Date) -> Date {
  start_of_week(date, first_weekday())
}

struct Clock {
  time: NoCalendarFormatter<T>,
  column: NoCalendarFormatter<T>,
  range: NoCalendarRangeFormatter<T>,
  h24: bool,
  unpad: bool,
}

impl Clock {
  fn new(locale: &Locale, h24: bool) -> Result<Self, DateTimeFormatterLoadError> {
    let mut prefs = DateTimeFormatterPreferences::from(locale);
    prefs.hour_cycle = Some(if h24 {
      HourCycle::Clock24
    } else {
      HourCycle::Clock12
    });
    Ok(Self {
      time: NoCalendarFormatter::try_new(prefs, T::hm())?,
      column: NoCalendarFormatter::try_new(prefs, T::hm().with_alignment(Alignment::Column))?,
      range: NoCalendarRangeFormatter::try_new(prefs, T::hm().with_time_precision(TimePrecision::MinuteOptional))?,
      h24,
      // Keep the compact hour when a user switches a 12-hour locale to a 24-hour clock.
      unpad: h24 && !crate::clock::locale_is_24_hour(locale),
    })
  }

  fn time(&self, at: Time, column: bool) -> String {
    let formatter = if column { &self.column } else { &self.time };
    let style = if self.unpad && !column {
      Style::Unpadded
    } else {
      Style::Regular
    };
    Label::new(style).render(&formatter.format(&IcuTime::convert_from(at)))
  }

  fn range(&self, start: Time, end: Time) -> String {
    let style = if !self.h24 {
      Style::Compact
    } else if self.unpad {
      Style::Unpadded
    } else {
      Style::Regular
    };
    Label::new(style).render(&self.range.format(&IcuTime::convert_from(start), &IcuTime::convert_from(end)))
  }
}

const fn clock(h24: bool) -> &'static std::thread::LocalKey<Option<Clock>> {
  if h24 { &CLOCK_24 } else { &CLOCK_12 }
}

fn time(at: Time, h24: bool, column: bool) -> String {
  clock(h24).with(|f| {
    f.as_ref()
      .map_or_else(|| at.strftime("%H:%M").to_string(), |f| f.time(at, column))
  })
}

pub fn irc_time(at: Time, h24: bool) -> String {
  time(at, h24, true)
}

pub fn time_text(at: Time, h24: bool) -> String {
  time(at, h24, false)
}

pub fn range_text(start: Time, end: Time, h24: bool) -> String {
  clock(h24).with(|f| {
    f.as_ref().map_or_else(
      || format!("{}/{}", start.strftime("%H:%M"), end.strftime("%H:%M")),
      |f| f.range(start, end),
    )
  })
}

// ICU chooses the order, punctuation and shared parts. Customize only the named fields where Working's labels
// differ from a stock length: a full weekday beside a short month, and independently compact ends of a time range.
enum Style<'a> {
  Regular,
  FullWeekday(&'a FormattedDateTime<'a>),
  Unpadded,
  Compact,
}

struct Label<'a> {
  style: Style<'a>,
  text: String,
  hour_end: usize,
}

impl<'a> Label<'a> {
  const fn new(style: Style<'a>) -> Self {
    Self { style, text: String::new(), hour_end: 0 }
  }

  fn render(mut self, value: &impl Writeable) -> String {
    // Writing into a String is infallible.
    let _ = value.write_to_parts(&mut self);
    self.text
  }
}

impl fmt::Write for Label<'_> {
  fn write_str(&mut self, text: &str) -> fmt::Result {
    // Use the same spaces as the rest of the UI, including in text copied out of a label.
    self.text.extend(text.chars().map(|c| match c {
      '\u{2009}' | '\u{202f}' | '\u{a0}' => ' ',
      _ => c,
    }));
    Ok(())
  }
}

impl PartsWrite for Label<'_> {
  type SubPartsWrite = Self;

  fn with_part(&mut self, part: Part, mut write: impl FnMut(&mut Self) -> fmt::Result) -> fmt::Result {
    if part == parts::WEEKDAY
      && let Style::FullWeekday(weekday) = &self.style
    {
      return weekday.write_to(&mut self.text);
    }
    let start = self.text.len();
    write(self)?;
    if part == parts::HOUR {
      if matches!(self.style, Style::Unpadded)
        && self
          .text
          .get(start..)
          .is_some_and(|hour| hour.starts_with('0') && hour.len() > 1)
      {
        self.text.remove(start);
      }
      self.hour_end = self.text.len();
    } else if part == parts::MINUTE && matches!(self.style, Style::Compact) && self.text.get(start..) == Some("00") {
      self.text.truncate(self.hour_end);
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use icu_locale::locale;
  use jiff::civil::{Weekday, date, time};

  use super::{Clock, Dates, first_day, format_locale, gregorian, start_of_week};

  #[test]
  fn system_region_sets_date_order_and_week_start_without_switching_languages() {
    let friday = gregorian(date(2026, 11, 13));
    let gb = format_locale("en-US", true, || locale!("en-GB").id.region);
    assert_eq!(Dates::new(&gb).unwrap().short_date.format(&friday).to_string(), "13 Nov 2026");
    assert_eq!(first_day(&gb), Weekday::Monday);
    let us = format_locale("en-GB", true, || locale!("es-US").id.region);
    let dates = Dates::new(&us).unwrap();
    assert_eq!(dates.full_weekday_day(friday, true), "Friday, Nov 13, 2026");
    assert_eq!(first_day(&us), Weekday::Sunday);
  }

  #[test]
  fn explicit_region_or_missing_system_region_keeps_the_resolved_locale() {
    let gb = || locale!("en-GB").id.region;
    assert_eq!(format_locale("pt-BR", false, gb), locale!("pt-BR"));
    assert_eq!(format_locale("pt-BR", true, gb), locale!("pt-GB"));
    assert_eq!(format_locale("en-GB", true, || None), locale!("en-GB"));
    assert_eq!(format_locale("invalid!", true, || None), locale!("en-US"));
  }

  #[test]
  fn regional_order_and_names_stay_together() {
    let friday = gregorian(date(2026, 11, 13));
    let br = Dates::new(&locale!("pt-BR")).unwrap();
    let us = Dates::new(&locale!("en-US")).unwrap();
    let gb = Dates::new(&locale!("en-GB")).unwrap();
    assert_eq!(br.long_date.format(&friday).to_string(), "13 de novembro de 2026");
    assert_eq!(br.month_year.format(&friday).to_string(), "novembro de 2026");
    assert_eq!(br.full_weekday.format(&friday).to_string(), "sexta-feira");
    assert_eq!(br.narrow_weekday(friday), "S");
    assert_eq!(us.full_weekday_day(friday, true), "Friday, Nov 13, 2026");
    assert_eq!(gb.short_date.format(&friday).to_string(), "13 Nov 2026");
    assert_eq!(us.short_date.format(&friday).to_string(), "Nov 13, 2026");
  }

  #[test]
  fn ranges_keep_both_years_only_when_crossing_new_year() {
    let us = Dates::new(&locale!("en-US")).unwrap();
    let br = Dates::new(&locale!("pt-BR")).unwrap();
    let last = date(2026, 12, 31);
    let next = date(2027, 1, 1);
    assert_eq!(us.month_range(date(2026, 11, 30), last), "Nov – Dec 2026");
    assert_eq!(us.month_range(last, next), "Dec 2026 – Jan 2027");
    assert_eq!(us.date_range(last, next), "Dec 31, 2026 – Jan 1, 2027");
    assert_eq!(br.month_range(date(2026, 12, 1), last), "dezembro de 2026");
    let range = br.date_range(last, next);
    assert_eq!(range, "31 de dez. de 2026 – 1 de jan. de 2027");
  }

  #[test]
  fn picker_keeps_a_short_weekday_and_only_the_editor_includes_the_year() {
    let value = super::PickerValue::Single(Some(date(2026, 11, 13).at(17, 5, 0, 0)));
    assert_eq!(super::picker_date(value), "Fri, Nov 13, 2026");
    assert_eq!(super::picker_day(value), "Fri, Nov 13");
  }

  #[test]
  fn week_start_crosses_the_year_according_to_the_region() {
    let sunday = date(2027, 1, 3);
    for locale in [locale!("en-US"), locale!("pt-BR")] {
      let first = first_day(&locale);
      assert_eq!(first, Weekday::Sunday);
      assert_eq!(start_of_week(sunday, first), sunday);
      assert_eq!(start_of_week(date(2027, 1, 1), first), date(2026, 12, 27));
    }
    let first = first_day(&locale!("en-GB"));
    assert_eq!(first, Weekday::Monday);
    assert_eq!(start_of_week(sunday, first), date(2026, 12, 28));
  }

  #[test]
  fn hour_cycle_can_override_the_region_without_changing_date_formats() {
    let br = locale!("pt-BR");
    let early = time(7, 5, 0, 0);
    let late = time(19, 5, 0, 0);
    let clock = Clock::new(&br, true).unwrap();
    assert_eq!(clock.time(early, true), "07:05");
    assert_eq!(clock.time(late, false), "19:05");
    let clock = Clock::new(&br, false).unwrap();
    assert_eq!(clock.time(late, false), "7:05 PM");
    assert_eq!(clock.time(early, true), "07:05 AM");
  }
}
