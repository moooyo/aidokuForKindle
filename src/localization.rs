//! Runtime interface translations for the native Kindle E-ink frontend.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use kindle_app_shell::ShellStrings;
use kindle_reader_kit::ReaderStrings;

include!(concat!(env!("OUT_DIR"), "/i18n_tables.rs"));

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum Language {
    SimplifiedChinese = 0,
    TraditionalChinese = 1,
    English = 2,
    Japanese = 3,
}

impl Language {
    fn from_code(code: &str) -> Option<Self> {
        match code {
            "zh-CN" => Some(Self::SimplifiedChinese),
            "zh-TW" => Some(Self::TraditionalChinese),
            "en" => Some(Self::English),
            "ja" => Some(Self::Japanese),
            _ => None,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::SimplifiedChinese => "zh-CN",
            Self::TraditionalChinese => "zh-TW",
            Self::English => "en",
            Self::Japanese => "ja",
        }
    }

    fn load() -> Self {
        match LANGUAGE.load(Ordering::Acquire) {
            1 => Self::TraditionalChinese,
            2 => Self::English,
            3 => Self::Japanese,
            _ => Self::SimplifiedChinese,
        }
    }
}

static LANGUAGE: AtomicU8 = AtomicU8::new(Language::SimplifiedChinese as u8);

fn catalog(language: Language) -> &'static [(&'static str, &'static str)] {
    match language {
        Language::SimplifiedChinese => CATALOG_ZH_CN,
        Language::TraditionalChinese => CATALOG_ZH_TW,
        Language::English => CATALOG_EN,
        Language::Japanese => CATALOG_JA,
    }
}

fn catalog_get(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .map(|index| table[index].1)
}

fn lookup(language: Language, key: &str) -> Option<&'static str> {
    catalog_get(catalog(language), key)
        .or_else(|| {
            (language != Language::English)
                .then(|| catalog_get(CATALOG_EN, key))
                .flatten()
        })
        .or_else(|| {
            (language != Language::SimplifiedChinese)
                .then(|| catalog_get(CATALOG_ZH_CN, key))
                .flatten()
        })
}

/// Select the process interface language. Unknown codes leave it unchanged.
/// Returns true only when the selected language changed.
pub fn set_language(code: &str) -> bool {
    let Some(language) = Language::from_code(code) else {
        return false;
    };
    LANGUAGE.swap(language as u8, Ordering::AcqRel) != language as u8
}

pub fn language() -> &'static str {
    Language::load().code()
}

/// Zero-copy lookup returning a borrowed string slice from the static i18n catalog.
#[inline]
pub fn text_ref<'a>(key: &'a str) -> &'a str {
    lookup(Language::load(), key).unwrap_or(key)
}

/// Missing locale entries fall back to English, then the original catalog.
pub fn translate(key: &str) -> String {
    text_ref(key).to_owned()
}

/// Interpolate `{name}` placeholders in a translated template string.
pub fn format(key: &str, values: &[(&str, String)]) -> String {
    values.iter().fold(translate(key), |value, (name, replacement)| {
        value.replace(&format!("{{{name}}}"), replacement)
    })
}

fn shell_strings_for(language: Language) -> &'static ShellStrings {
    static CACHE: [OnceLock<ShellStrings>; 4] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    CACHE[language as usize].get_or_init(|| {
        ShellStrings::from_lookup(|k| lookup(language, k).map(str::to_owned))
            .expect("assets/i18n catalogs must cover all required suite.* ShellStrings keys")
    })
}

fn reader_strings_for(language: Language) -> &'static ReaderStrings {
    static CACHE: [OnceLock<ReaderStrings>; 4] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    CACHE[language as usize].get_or_init(|| {
        ReaderStrings::from_lookup(|k| lookup(language, k).map(str::to_owned))
            .expect("assets/i18n catalogs must cover all required suite.* ReaderStrings keys")
    })
}

/// Cached Kindle Suite shell strings for the active interface language.
#[inline]
pub fn shell_strings() -> &'static ShellStrings {
    shell_strings_for(Language::load())
}

/// Cached Kindle Suite unified reader strings for the active interface language.
#[inline]
pub fn reader_strings() -> &'static ReaderStrings {
    reader_strings_for(Language::load())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn placeholders(value: &str) -> BTreeSet<&str> {
        value
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(key, _)| key))
            .collect()
    }

    #[test]
    fn supported_codes_round_trip_and_unknown_codes_are_rejected() {
        for code in ["zh-CN", "zh-TW", "en", "ja"] {
            assert_eq!(Language::from_code(code).unwrap().code(), code);
        }
        assert_eq!(Language::from_code("de"), None);
        assert_eq!(Language::from_code(""), None);
    }

    #[test]
    fn main_navigation_is_translated_for_every_locale() {
        assert_eq!(lookup(Language::English, "library"), Some("Library"));
        assert_eq!(
            lookup(Language::TraditionalChinese, "library"),
            Some("書櫃")
        );
        assert_eq!(lookup(Language::Japanese, "library"), Some("本棚"));
    }

    #[test]
    fn translated_templates_preserve_named_placeholders() {
        let simplified = catalog(Language::SimplifiedChinese);
        for (locale, translations) in [
            ("en", catalog(Language::English)),
            ("zh-TW", catalog(Language::TraditionalChinese)),
            ("ja", catalog(Language::Japanese)),
        ] {
            for &(key, translated) in translations {
                let Some(original) = catalog_get(simplified, key) else {
                    continue;
                };
                assert_eq!(
                    placeholders(original),
                    placeholders(translated),
                    "Placeholder mismatch for {locale}/{key}"
                );
            }
        }
    }

    #[test]
    fn every_supported_catalog_covers_the_bundled_interface() {
        let simplified = catalog(Language::SimplifiedChinese);
        for (locale, translations) in [
            ("en", catalog(Language::English)),
            ("zh-TW", catalog(Language::TraditionalChinese)),
            ("ja", catalog(Language::Japanese)),
        ] {
            for &(key, _) in simplified {
                assert!(
                    catalog_get(translations, key).is_some(),
                    "Missing translation for {locale}/{key}"
                );
            }
        }
    }

    #[test]
    fn unknown_labels_can_fall_back_without_changing_user_text() {
        assert_eq!(lookup(Language::English, "unregistered_label_key"), None);
    }

    #[test]
    fn shell_and_reader_strings_load_for_every_supported_locale() {
        for lang in [
            Language::SimplifiedChinese,
            Language::TraditionalChinese,
            Language::English,
            Language::Japanese,
        ] {
            let shell = shell_strings_for(lang);
            assert!(!shell.shelf.title.is_empty());
            assert!(!shell.settings.title.is_empty());
            let reader = reader_strings_for(lang);
            assert!(!reader.tab_comic.is_empty());
            assert!(!reader.strip_return.is_empty());
        }
    }
}
