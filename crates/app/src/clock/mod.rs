//! The OS's formatting region and 12/24-hour clock preference.
//!
//! The date formatters and clock preference are cached for the run. Where the clock preference cannot be read,
//! use the region's hour cycle. `warm` starts the read as the app starts, so the first frame does not wait for it.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(target_os = "windows")]
use windows as os;

use std::sync::LazyLock;

use icu_datetime::NoCalendarFormatter;
use icu_datetime::fieldsets::T;
use icu_datetime::preferences::HourCycle;
use icu_datetime::provider::fields::components::Bag;
use icu_locale::Locale;
use icu_locale::subtags::Region;
use icu_time::Time;

/// The OS's answer, read on first use.
static IS_24_HOUR: LazyLock<bool> =
  LazyLock::new(|| os::is_24_hour().unwrap_or_else(|| locale_is_24_hour(&crate::dates::REGION)));

/// The region for dates and times, which can differ from the desktop's display language.
pub(crate) fn format_region() -> Option<Region> {
  os::format_region()
}

/// Ask ICU for the locale's default pattern before applying the desktop override.
pub(crate) fn locale_is_24_hour(locale: &Locale) -> bool {
  match NoCalendarFormatter::try_new(locale.into(), T::hm()) {
    Ok(formatter) => {
      let pattern = formatter.format(&Time::start_of_day()).pattern();
      matches!(Bag::from(&pattern).hour_cycle, Some(HourCycle::H23))
    },
    Err(error) => {
      tracing::warn!(%error, "could not load the regional hour cycle");
      false
    },
  }
}

/// Whether the OS shows clock times in 24-hour form. Read once per run.
pub fn is_24_hour() -> bool {
  *IS_24_HOUR
}

/// Starts the read on a thread of its own, at startup: Linux may wait on the settings portal, and by the time the
/// first window draws the answer is there. Asking before it is waits only for what is left of the read.
pub fn warm() {
  let spawned = std::thread::Builder::new().name("clock-warm".into()).spawn(|| {
    LazyLock::force(&IS_24_HOUR);
  });
  if let Err(error) = spawned {
    tracing::warn!("could not read the clock format ahead of the first frame: {error}");
  }
}
