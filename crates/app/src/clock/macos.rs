//! macOS: the hour format of the current locale, which carries the 24-hour switch of System Settings (General, Date
//! & Time) as well as the region's own choice.
//!
//! The `j` skeleton asks the locale for its preferred hour field: the pattern it answers has an `a` (the AM/PM
//! marker) only when hours show in 12-hour form.

use icu_locale::subtags::Region;
use objc2_foundation::{NSDateFormatter, NSLocale, NSString};

/// `regionCode` also honors an explicit region override in the current locale.
pub fn format_region() -> Option<Region> {
  let locale = NSLocale::currentLocale();
  #[expect(deprecated, reason = "macOS 13 predates NSLocale.regionCode")]
  let code = if objc2::available!(macos = 14.0) {
    locale.regionCode()
  } else {
    locale.countryCode()
  };
  code?.to_string().parse().ok()
}

/// Whether the user's locale writes the hour in 24-hour form.
pub fn is_24_hour() -> Option<bool> {
  let template = NSString::from_str("j");
  let locale = NSLocale::currentLocale();
  NSDateFormatter::dateFormatFromTemplate_options_locale(&template, 0, Some(&locale))
    .map(|pattern| !pattern.to_string().contains('a'))
}
