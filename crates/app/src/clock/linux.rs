//! Linux: the desktop's clock format through the XDG settings portal, else the locale's territory.
//!
//! GNOME and the desktops built on its settings keep the choice in `org.gnome.desktop.interface` `clock-format`
//! (`'24h'` or `'12h'`), which `org.freedesktop.portal.Settings` hands out. The portal call runs on a thread of its
//! own and is given up after [`PORTAL_WAIT`], so a missing or slow portal never holds the UI thread long and never
//! runs inside GPUI. If the portal has no answer, honor the POSIX time locale before the app's formatting region.

use std::sync::LazyLock;
use std::time::Duration;

use icu_locale::Locale;
use icu_locale::subtags::Region;
use zbus::{Connection, OwnedVariant, Variant};

const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const NAMESPACE: &str = "org.gnome.desktop.interface";
const KEY: &str = "clock-format";

/// How long the first caller waits for the portal before the locale decides.
const PORTAL_WAIT: Duration = Duration::from_millis(250);

static TIME_LOCALE: LazyLock<Option<Locale>> = LazyLock::new(|| time_locale(|name| std::env::var(name).ok()));

pub fn format_region() -> Option<Region> {
  TIME_LOCALE.as_ref()?.id.region
}

/// Whether the desktop, else the locale, shows the hour in 24-hour form.
pub fn is_24_hour() -> Option<bool> {
  portal().or_else(|| TIME_LOCALE.as_ref().map(super::locale_is_24_hour))
}

/// The portal's `clock-format`, when it answers in time.
fn portal() -> Option<bool> {
  let (sender, receiver) = flume::bounded(1);
  let spawned = std::thread::Builder::new().name("clock-format".into()).spawn(move || {
    let _ = sender.send(zbus::block_on(read_clock_format()));
  });
  if let Err(error) = spawned {
    tracing::warn!("could not ask the settings portal for the clock format: {error}");
    return None;
  }
  match receiver.recv_timeout(PORTAL_WAIT).ok().flatten()?.as_str() {
    "24h" => Some(true),
    "12h" => Some(false),
    _ => None,
  }
}

/// Reads `clock-format` from the settings portal: `ReadOne` where the portal has it (version 2), else the older
/// `Read`, whose answer is wrapped in one more variant.
async fn read_clock_format() -> Option<String> {
  let connection = Connection::session().await.ok()?;
  for method in ["ReadOne", "Read"] {
    let reply = connection
      .call_method(Some(PORTAL_NAME), PORTAL_PATH, Some(SETTINGS), method, &(NAMESPACE, KEY))
      .await;
    if let Ok(reply) = reply {
      let value = reply.body().deserialize::<OwnedVariant>().ok()?;
      return text(&value).map(str::to_owned);
    }
  }
  None
}

/// The string inside a value, through any variants around it.
fn text<'a>(value: &'a Variant<'_>) -> Option<&'a str> {
  match value {
    Variant::Variant(inner) => text(inner),
    other => <&str>::try_from(other).ok(),
  }
}

/// The first usable POSIX time locale, independent of the language of translated messages.
fn time_locale(read: impl Fn(&str) -> Option<String>) -> Option<Locale> {
  ["LC_ALL", "LC_TIME", "LANG"]
    .into_iter()
    .filter_map(read)
    .find_map(|raw| gchat_core::language::parse_locale(&raw))
}

#[cfg(test)]
mod tests {
  use icu_locale::locale;

  use super::time_locale;

  fn locale_is_24_hour(raw: &str) -> Option<bool> {
    time_locale(|_| Some(raw.into())).as_ref().map(crate::clock::locale_is_24_hour)
  }

  #[test]
  fn time_locale_uses_posix_precedence_and_skips_unusable_values() {
    let resolve = |all: &str, time: &str| {
      time_locale(|name| match name {
        "LC_ALL" => Some(all.into()),
        "LC_TIME" => Some(time.into()),
        "LANG" => Some("en_US.UTF-8".into()),
        _ => None,
      })
    };
    assert_eq!(resolve("de_DE.UTF-8", "en_GB"), Some(locale!("de-DE")));
    assert_eq!(resolve("", "en_GB.UTF-8"), Some(locale!("en-GB")));
    assert_eq!(resolve("C.UTF-8", "POSIX"), Some(locale!("en-US")));
    assert_eq!(resolve("invalid!", ""), Some(locale!("en-US")));
    assert_eq!(time_locale(|_| None), None);
  }

  #[test]
  fn twelve_hour_territories() {
    assert_eq!(locale_is_24_hour("en_US.UTF-8"), Some(false));
    assert_eq!(locale_is_24_hour("en_AU.UTF-8"), Some(false));
    assert_eq!(locale_is_24_hour("en_IN"), Some(false));
    assert_eq!(locale_is_24_hour("ko_KR.UTF-8"), Some(false));
  }

  #[test]
  fn other_territories_are_24_hour() {
    assert_eq!(locale_is_24_hour("en_GB.UTF-8"), Some(true));
    assert_eq!(locale_is_24_hour("pt_BR.UTF-8"), Some(true));
    assert_eq!(locale_is_24_hour("de_DE.UTF-8@euro"), Some(true));
    assert_eq!(locale_is_24_hour("fr_FR"), Some(true));
  }

  #[test]
  fn unset_and_posix_leave_the_choice_to_the_region() {
    assert_eq!(locale_is_24_hour(""), None);
    assert_eq!(locale_is_24_hour("C"), None);
    assert_eq!(locale_is_24_hour("C.UTF-8"), None);
    assert_eq!(locale_is_24_hour("POSIX"), None);
  }
}
