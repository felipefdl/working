//! Windows: the user's regional format and clock pattern, including custom time formats in Control Panel.
#![allow(unsafe_code, reason = "GetLocaleInfoEx FFI")]
//!
//! `LOCALE_STIMEFORMAT` is a pattern such as `h:mm:ss tt` or `HH:mm:ss`: `H` is the hour in 24-hour form, `h` in
//! 12-hour form. It is read rather than the legacy `LOCALE_ITIME`, which does not follow every custom format.

use icu_locale::subtags::Region;
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SNAME, LOCALE_STIMEFORMAT};

pub fn format_region() -> Option<Region> {
  gchat_core::language::parse_locale(&locale_info(LOCALE_SNAME)?)?.id.region
}

/// Whether the user's time format writes the hour in 24-hour form.
pub fn is_24_hour() -> Option<bool> {
  format_is_24_hour(&locale_info(LOCALE_STIMEFORMAT)?)
}

fn locale_info(field: u32) -> Option<String> {
  // Both a locale name (up to 85 UTF-16 units) and a time pattern (80) fit, including their terminators.
  let mut buffer = [0_u16; 128];
  let capacity = i32::try_from(buffer.len()).unwrap_or(0);
  // SAFETY: a null locale name is `LOCALE_NAME_USER_DEFAULT`, and the buffer is writable for `capacity` wide chars.
  let written = unsafe { GetLocaleInfoEx(std::ptr::null(), field, buffer.as_mut_ptr(), capacity) };
  let Some(value) = usize::try_from(written)
    .ok()
    .and_then(|written| written.checked_sub(1))
    .and_then(|len| buffer.get(..len))
  else {
    tracing::warn!(field, "could not read the Windows regional format");
    return None;
  };
  Some(String::from_utf16_lossy(value))
}

/// The first unquoted hour field selects 24-hour (`H`) or 12-hour (`h`) time.
fn format_is_24_hour(format: &str) -> Option<bool> {
  let mut quoted = false;
  for character in format.chars() {
    match character {
      '\'' => quoted = !quoted,
      'H' if !quoted => return Some(true),
      'h' if !quoted => return Some(false),
      _ => {},
    }
  }
  None
}

#[cfg(test)]
mod tests {
  use super::format_is_24_hour;

  #[test]
  fn reads_the_hour_field() {
    assert_eq!(format_is_24_hour("HH:mm:ss"), Some(true));
    assert_eq!(format_is_24_hour("H:mm"), Some(true));
    assert_eq!(format_is_24_hour("h:mm:ss tt"), Some(false));
    assert_eq!(format_is_24_hour("hh:mm tt"), Some(false));
  }

  #[test]
  fn skips_quoted_text() {
    assert_eq!(format_is_24_hour("'H' h:mm tt"), Some(false));
    assert_eq!(format_is_24_hour("'h' HH:mm"), Some(true));
  }

  #[test]
  fn no_hour_leaves_the_choice_to_the_region() {
    assert_eq!(format_is_24_hour(""), None);
    assert_eq!(format_is_24_hour("mm:ss"), None);
  }
}
