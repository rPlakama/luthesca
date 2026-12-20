//! Curated AO3 target languages and LibreTranslate code mapping.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Language {
    pub bcp47: &'static str,
    pub english: &'static str,
    pub native: &'static str,
    pub libre: Option<&'static str>,
    pub ao3_names: &'static [&'static str],
}

impl Language {
    pub fn prompt_name(&self) -> String {
        format!("{} ({})", self.english, self.bcp47)
    }

    pub fn libre_code(&self) -> Option<&'static str> {
        self.libre
    }

    pub fn matches_declared(&self, declared: &str) -> bool {
        let declared = normalise(declared);
        if declared.is_empty() {
            return false;
        }
        declared == normalise(self.english)
            || declared == normalise(self.native)
            || self.ao3_names.iter().any(|n| declared == normalise(n))
    }
}

pub const DEFAULT_TARGET: &str = "pt-BR";

pub const LANGUAGES: &[Language] = &[
    Language {
        bcp47: "ar",
        english: "Arabic",
        native: "العربية",
        libre: Some("ar"),
        ao3_names: &["Arabic", "العربية"],
    },
    Language {
        bcp47: "zh-CN",
        english: "Chinese (Simplified)",
        native: "简体中文",
        libre: Some("zh"),
        ao3_names: &[
            "Chinese",
            "Chinese (Simplified)",
            "简体中文",
            "中文-普通话 國語",
        ],
    },
    Language {
        bcp47: "zh-TW",
        english: "Chinese (Traditional)",
        native: "繁體中文",
        libre: Some("zt"),
        ao3_names: &["Chinese (Traditional)", "繁體中文", "中文-繁體"],
    },
    Language {
        bcp47: "cs",
        english: "Czech",
        native: "Čeština",
        libre: Some("cs"),
        ao3_names: &["Czech", "Čeština"],
    },
    Language {
        bcp47: "da",
        english: "Danish",
        native: "Dansk",
        libre: Some("da"),
        ao3_names: &["Danish", "Dansk"],
    },
    Language {
        bcp47: "nl",
        english: "Dutch",
        native: "Nederlands",
        libre: Some("nl"),
        ao3_names: &["Dutch", "Nederlands"],
    },
    Language {
        bcp47: "en",
        english: "English",
        native: "English",
        libre: Some("en"),
        ao3_names: &["English"],
    },
    Language {
        bcp47: "fi",
        english: "Finnish",
        native: "Suomi",
        libre: Some("fi"),
        ao3_names: &["Finnish", "Suomi"],
    },
    Language {
        bcp47: "fr",
        english: "French",
        native: "Français",
        libre: Some("fr"),
        ao3_names: &["French", "Français"],
    },
    Language {
        bcp47: "de",
        english: "German",
        native: "Deutsch",
        libre: Some("de"),
        ao3_names: &["German", "Deutsch"],
    },
    Language {
        bcp47: "el",
        english: "Greek",
        native: "Ελληνικά",
        libre: Some("el"),
        ao3_names: &["Greek", "Ελληνικά"],
    },
    Language {
        bcp47: "he",
        english: "Hebrew",
        native: "עברית",
        libre: Some("he"),
        ao3_names: &["Hebrew", "עברית"],
    },
    Language {
        bcp47: "hi",
        english: "Hindi",
        native: "हिन्दी",
        libre: Some("hi"),
        ao3_names: &["Hindi", "हिन्दी"],
    },
    Language {
        bcp47: "hu",
        english: "Hungarian",
        native: "Magyar",
        libre: Some("hu"),
        ao3_names: &["Hungarian", "Magyar"],
    },
    Language {
        bcp47: "id",
        english: "Indonesian",
        native: "Bahasa Indonesia",
        libre: Some("id"),
        ao3_names: &["Indonesian", "Bahasa Indonesia"],
    },
    Language {
        bcp47: "it",
        english: "Italian",
        native: "Italiano",
        libre: Some("it"),
        ao3_names: &["Italian", "Italiano"],
    },
    Language {
        bcp47: "ja",
        english: "Japanese",
        native: "日本語",
        libre: Some("ja"),
        ao3_names: &["Japanese", "日本語"],
    },
    Language {
        bcp47: "ko",
        english: "Korean",
        native: "한국어",
        libre: Some("ko"),
        ao3_names: &["Korean", "한국어"],
    },
    Language {
        bcp47: "no",
        english: "Norwegian",
        native: "Norsk",
        libre: Some("nb"),
        ao3_names: &["Norwegian", "Norsk"],
    },
    Language {
        bcp47: "pl",
        english: "Polish",
        native: "Polski",
        libre: Some("pl"),
        ao3_names: &["Polish", "Polski"],
    },
    Language {
        bcp47: "pt-BR",
        english: "Portuguese (Brazil)",
        native: "Português (Brasil)",
        libre: Some("pb"),
        ao3_names: &[
            "Portuguese (Brazil)",
            "Brazilian Portuguese",
            "Português brasileiro",
            "Português (Brasil)",
        ],
    },
    Language {
        bcp47: "pt-PT",
        english: "Portuguese (Portugal)",
        native: "Português",
        libre: Some("pt"),
        ao3_names: &["Portuguese", "Portuguese (Portugal)", "Português"],
    },
    Language {
        bcp47: "ro",
        english: "Romanian",
        native: "Română",
        libre: Some("ro"),
        ao3_names: &["Romanian", "Română"],
    },
    Language {
        bcp47: "ru",
        english: "Russian",
        native: "Русский",
        libre: Some("ru"),
        ao3_names: &["Russian", "Русский"],
    },
    Language {
        bcp47: "es",
        english: "Spanish",
        native: "Español",
        libre: Some("es"),
        ao3_names: &["Spanish", "Español"],
    },
    Language {
        bcp47: "sv",
        english: "Swedish",
        native: "Svenska",
        libre: Some("sv"),
        ao3_names: &["Swedish", "Svenska"],
    },
    Language {
        bcp47: "th",
        english: "Thai",
        native: "ไทย",
        libre: Some("th"),
        ao3_names: &["Thai", "ไทย"],
    },
    Language {
        bcp47: "tr",
        english: "Turkish",
        native: "Türkçe",
        libre: Some("tr"),
        ao3_names: &["Turkish", "Türkçe"],
    },
    Language {
        bcp47: "uk",
        english: "Ukrainian",
        native: "Українська",
        libre: Some("uk"),
        ao3_names: &["Ukrainian", "Українська"],
    },
    Language {
        bcp47: "vi",
        english: "Vietnamese",
        native: "Tiếng Việt",
        libre: Some("vi"),
        ao3_names: &["Vietnamese", "Tiếng Việt"],
    },
];

pub fn by_code(code: &str) -> Option<&'static Language> {
    let code = code.trim();
    LANGUAGES
        .iter()
        .find(|l| l.bcp47.eq_ignore_ascii_case(code))
}

pub fn default_target() -> &'static Language {
    by_code(DEFAULT_TARGET).unwrap_or(&LANGUAGES[0])
}

pub fn from_declared(declared: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.matches_declared(declared))
}

fn normalise(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
