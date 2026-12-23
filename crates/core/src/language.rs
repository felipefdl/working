//! The language is chosen once, before the engine starts. A settings change applies on the next launch.

use std::borrow::Cow;
use std::sync::{LazyLock, OnceLock};

use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::options::DecimalFormatterOptions;
use icu_locale::Locale;
use icu_plurals::{PluralCategory, PluralOperands, PluralRules};
#[doc(hidden)]
pub use rust_i18n::replace_patterns_cow as interpolate;

// String arguments can borrow through replacement, including fields of a borrowed message.
// Other Display values (counts, paths, errors) need to be rendered first.
#[doc(hidden)]
pub struct Argument<'a, T: ?Sized>(pub &'a T);

#[doc(hidden)]
pub trait RenderArgument<'a> {
  fn render(self) -> Cow<'a, str>;
}

impl<'a, T: AsRef<str> + ?Sized> RenderArgument<'a> for Argument<'a, T> {
  fn render(self) -> Cow<'a, str> {
    Cow::Borrowed(self.0.as_ref())
  }
}

// Method lookup auto-borrows only if the string implementation above doesn't apply.
impl<'a, T: std::fmt::Display + ?Sized> RenderArgument<'a> for &Argument<'a, T> {
  fn render(self) -> Cow<'a, str> {
    Cow::Owned(self.0.to_string())
  }
}

/// Look up a label or format a message with named `%{variable}` placeholders.
/// A label borrows the compiled catalog. Only an interpolated message owns its text.
#[macro_export]
macro_rules! tr {
  (locale: $lang:expr, $key:expr $(,)?) => {
    $crate::language::text_for($lang, $key)
  };
  (locale: $lang:expr, $key:expr, $($name:ident = $value:expr),+ $(,)?) => {{
    use $crate::language::RenderArgument as _;
    $crate::language::interpolate(
      $crate::language::text_for($lang, $key),
      &[$(stringify!($name)),+],
      &[$($crate::language::Argument(&($value)).render()),+],
    )
  }};
  ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
    $crate::tr!(locale: $crate::language::display_tag(), $key $(, $name = $value)*)
  };
}

/// Format a counted message, selecting the CLDR cardinal form and supplying `%{count}`.
#[macro_export]
macro_rules! trn {
  (locale: $lang:expr, $key:expr, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
    use $crate::language::RenderArgument as _;
    let count = $count;
    $crate::language::interpolate(
      $crate::language::plural($lang, $key, count),
      &["count" $(, stringify!($name))*],
      &[$crate::language::Argument(&count).render() $(, $crate::language::Argument(&($value)).render())*],
    )
  }};
  ($key:expr, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {
    $crate::trn!(locale: $crate::language::display_tag(), $key, $count $(, $name = $value)*)
  };
}

#[derive(Debug, PartialEq, Eq)]
struct Language {
  catalog: &'static str,
  region: String,
  use_system_format_region: bool,
}

static ACTIVE: OnceLock<Language> = OnceLock::new();

/// The available catalog tags and their native names, in a stable order for Settings.
pub fn choices() -> &'static [(&'static str, &'static str)] {
  static CHOICES: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    rust_i18n::available_locales!()
      .into_iter()
      .filter_map(|locale| {
        let Cow::Borrowed(code) = locale else {
          return None;
        };
        Some((code, text_for(code, "language.name")))
      })
      .collect()
  });
  &CHOICES
}

/// The native name of an installed language. Saved choices can outlive their catalogs.
pub fn name(code: &str) -> Option<&'static str> {
  choices().iter().find(|(tag, _)| *tag == code).map(|(_, name)| *name)
}

/// Accept BCP 47 and POSIX locale names such as `pt_BR.UTF-8`. The C locale has no regional format.
pub fn parse_locale(raw: &str) -> Option<Locale> {
  let name = raw.split(['.', '@']).next()?;
  if name == "C" || name == "POSIX" {
    return None;
  }
  if name.contains('_') {
    return Locale::try_from_str(&name.replace('_', "-")).ok();
  }
  Locale::try_from_str(name).ok()
}

fn resolve(preference: Option<&str>, system: impl IntoIterator<Item = impl AsRef<str>>) -> Language {
  let fallback = || Language {
    catalog: "en",
    region: "en-US".into(),
    use_system_format_region: true,
  };
  let resolve_one = |raw: &str| {
    let id = parse_locale(raw)?.id;
    let full = id.to_string();
    let base = id.language.as_str();
    let tags = || choices().iter().map(|&(tag, _)| tag);
    let catalog = tags()
      .find(|&tag| tag == full)
      .or_else(|| tags().find(|&tag| tag == base))
      .or_else(|| tags().find(|tag| tag.split_once('-').is_some_and(|(language, _)| language == base)))?;
    let region = if id.region.is_some() {
      full
    } else if catalog == "en" {
      "en-US".into()
    } else {
      catalog.to_owned()
    };
    Some(Language {
      catalog,
      region,
      use_system_format_region: preference.is_none() || id.region.is_none(),
    })
  };
  if let Some(preference) = preference {
    let Some(mut chosen) = resolve_one(preference) else {
      return fallback();
    };
    // Choosing "English" selects a translation, not necessarily American regional conventions.
    let (language, _) = chosen.catalog.split_once('-').unwrap_or((chosen.catalog, ""));
    if chosen.use_system_format_region
      && let Some(regional) = system
        .into_iter()
        .filter_map(|value| parse_locale(value.as_ref()))
        .find(|locale| locale.id.region.is_some() && locale.id.language.as_str() == language)
    {
      chosen.region = regional.id.to_string();
    }
    return chosen;
  }
  system
    .into_iter()
    .find_map(|value| resolve_one(value.as_ref()))
    .unwrap_or_else(fallback)
}

/// Choose the app and Google language before creating menus, windows, requests or cached projections.
/// GPUI Kit uses the same `rust-i18n` locale as Working.
pub fn initialize(preference: Option<&str>) {
  let language = ACTIVE.get_or_init(|| resolve(preference, sys_locale::get_locales()));
  rust_i18n::set_locale(language.catalog);
}

/// The active translation catalog and Google language tag. Standalone engine clients default to English.
pub fn tag() -> &'static str {
  ACTIVE.get().map_or("en", |language| language.catalog)
}

/// The regional locale for dates and numbers (for example, `en-GB` even with the `en` catalog).
pub fn region() -> &'static str {
  ACTIVE.get().map_or("en-US", |language| &language.region)
}

/// A regional choice such as `pt-BR` takes precedence over the OS date format.
pub fn use_system_format_region() -> bool {
  ACTIVE.get().is_some_and(|language| language.use_system_format_region)
}

tokio::task_local! {
  static DISPLAY_TAG: &'static str;
}

/// Scope agent-facing messages without changing Google requests or concurrent UI work.
pub(crate) fn display_in<F: Future>(locale: &'static str, future: F) -> impl Future<Output = F::Output> {
  DISPLAY_TAG.scope(locale, future)
}

#[doc(hidden)]
pub fn display_tag() -> &'static str {
  DISPLAY_TAG.try_with(|locale| *locale).unwrap_or_else(|_| tag())
}

/// A compiled label in a specific language, independent of the current UI (e.g. for agent output).
pub fn text_for(locale: &str, key: &'static str) -> &'static str {
  // The built-in rust-i18n backend borrows catalog entries. Its owned value is a missing-key diagnostic.
  match rust_i18n::t!(key, locale = locale) {
    Cow::Borrowed(value) => value,
    Cow::Owned(_) => key,
  }
}

fn rules(locale: &str) -> Option<PluralRules> {
  PluralRules::try_new_cardinal(locale.parse::<Locale>().ok()?.into()).ok()
}

thread_local! {
  static RULES: Option<PluralRules> = rules(tag());
  static DECIMAL: Option<DecimalFormatter> = decimal_formatter(region());
}

#[doc(hidden)]
pub fn plural(locale: &str, key: &'static str, count: impl Into<PluralOperands>) -> &'static str {
  plural_message(crate::_rust_i18n_backend(), locale, key, count.into())
}

fn plural_message<'a>(
  catalog: &'a dyn rust_i18n::Backend,
  locale: &str,
  key: &'a str,
  count: PluralOperands,
) -> &'a str {
  // The normal translation lookup tries English immediately. Exhaust the local forms first.
  for language in [locale, "en"] {
    let suffix = plural_suffix(language, count);
    let lookup = |form: &str| catalog.translate(language, &format!("{key}.{form}"));
    let message = lookup(suffix).or_else(|| {
      if suffix == "other" {
        None
      } else {
        lookup("other")
      }
    });
    if let Some(Cow::Borrowed(message)) = message {
      return message;
    }
    if language == "en" {
      break;
    }
  }
  key
}

fn plural_suffix(locale: &str, count: PluralOperands) -> &'static str {
  let select = |rules: &Option<PluralRules>| rules.as_ref().map(|rule| rule.category_for(count));
  let form = if locale == tag() {
    RULES.with(select)
  } else {
    select(&rules(locale))
  };
  match form {
    Some(PluralCategory::Zero) => "zero",
    Some(PluralCategory::One) => "one",
    Some(PluralCategory::Two) => "two",
    Some(PluralCategory::Few) => "few",
    Some(PluralCategory::Many) => "many",
    _ => "other",
  }
}

fn decimal_formatter(locale: &str) -> Option<DecimalFormatter> {
  DecimalFormatter::try_new(locale.parse::<Locale>().ok()?.into(), DecimalFormatterOptions::default()).ok()
}

fn format_tenths(formatter: Option<&DecimalFormatter>, value: u64) -> String {
  let mut number = Decimal::from(value);
  number.multiply_pow10(-1);
  formatter.map_or_else(|| number.to_string(), |fmt| fmt.format(&number).to_string())
}

/// A value expressed in tenths, displayed with one fractional digit in the regional locale.
pub fn tenths(value: u64) -> String {
  DECIMAL.with(|formatter| format_tenths(formatter.as_ref(), value))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn translated_messages_keep_their_arguments() {
    use std::collections::BTreeSet;

    let catalog = crate::_rust_i18n_backend();
    let fields = regex::Regex::new(r"%\{[^}]+\}").unwrap();
    let arguments = |message: &str| {
      fields
        .find_iter(message)
        .map(|item| item.as_str().to_owned())
        .collect::<BTreeSet<_>>()
    };
    for &(locale, _) in choices() {
      assert!(
        catalog.translate(locale, "language.name").is_some(),
        "Missing name for {locale}"
      );
      for (key, translated) in catalog.messages_for_locale(locale).unwrap() {
        assert!(!translated.trim().is_empty(), "Blank {locale}: {key}");
        if locale == "en" {
          assert!(catalog.translate("pt-BR", &key).is_some(), "Missing pt-BR: {key}");
          continue;
        }
        let original = catalog
          .translate("en", &key)
          .or_else(|| {
            let (base, suffix) = key.rsplit_once('.')?;
            match suffix {
              "zero" | "one" | "two" | "few" | "many" => catalog.translate("en", &format!("{base}.other")),
              _ => None,
            }
          })
          .unwrap_or_else(|| panic!("Unknown {locale}: {key}"));
        assert_eq!(arguments(&original), arguments(&translated), "{locale}: {key}");
      }
    }
  }

  #[test]
  fn local_other_precedes_english_and_english_uses_its_own_plural_rules() {
    let mut catalog = rust_i18n::SimpleBackend::new();
    catalog.add_translations(
      "en".into(),
      [("items.one".into(), "item".into()), ("items.other".into(), "items".into())].into(),
    );
    catalog.add_translations("pt-BR".into(), [("items.other".into(), "itens".into())].into());
    assert_eq!(plural_message(&catalog, "pt-BR", "items", 1_u32.into()), "itens");
    assert_eq!(plural_message(&catalog, "fr", "items", 0_u32.into()), "items");
  }

  #[test]
  fn language_and_region_respect_preference_order() {
    let system = ["zz-ZZ", "pt_BR.UTF-8", "en-US"];
    let chosen = resolve(None, system);
    assert_eq!(chosen.catalog, "pt-BR");
    assert_eq!(chosen.region, "pt-BR");
    assert!(chosen.use_system_format_region);
    assert_eq!(resolve(Some("en"), system).region, "en-US");
    let portuguese = resolve(Some("pt-BR"), ["pt-PT", "en-US"]);
    assert_eq!(portuguese.region, "pt-BR");
    assert!(!portuguese.use_system_format_region);
    let english = resolve(Some("en"), ["pt-PT", "en", "en-GB", "en-US"]);
    assert_eq!(english.region, "en-GB");
    assert!(english.use_system_format_region);
    assert_eq!(resolve(Some("en"), ["en-GB"]).region, "en-GB");
    assert_eq!(resolve(None, ["pt"]).catalog, "pt-BR");
    assert_eq!(resolve(None, ["en_GB"]).region, "en-GB");
    for unsupported in ["C", "POSIX", "zz-ZZ", "pt-BR\r\nOther: bad", ""] {
      assert_eq!(resolve(None, [unsupported]).catalog, "en");
      assert_eq!(resolve(Some(unsupported), ["pt-BR"]).region, "en-US");
    }
  }

  #[test]
  fn cardinal_forms_follow_each_catalog_without_expanding_user_text() {
    assert_eq!(trn!(locale: "en", "conversation.replies", 0), "0 replies");
    assert_eq!(trn!(locale: "pt-BR", "conversation.replies", 0), "0 resposta");
    assert_eq!(trn!(locale: "pt-BR", "conversation.replies", 1), "1 resposta");
    assert_eq!(trn!(locale: "pt-BR", "conversation.replies", 2), "2 respostas");
    assert_eq!(
      trn!(locale: "pt-BR", "conversation.read_more", 2, names = "%{count}"),
      "Lida por %{count} e mais 2 pessoas"
    );
  }

  #[test]
  fn missing_translation_falls_back_to_the_english_label() {
    assert_eq!(text_for("pt-BR", "common.settings"), "Configurações");
    assert_eq!(text_for("und", "common.settings"), "Settings");
    assert_eq!(name("pt-BR"), Some("Português (Brasil)"));
  }

  #[test]
  fn decimal_places_follow_the_region_and_preserve_a_trailing_zero() {
    let br = decimal_formatter("pt-BR");
    assert_eq!(format_tenths(br.as_ref(), 15), "1,5");
    assert_eq!(format_tenths(br.as_ref(), 10), "1,0");
    assert_eq!(format_tenths(decimal_formatter("en-US").as_ref(), 15), "1.5");
  }
}
