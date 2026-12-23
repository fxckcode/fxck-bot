//! The language of each Discord user. GitHub always gets English.

/// Discord locales that get the Spanish command descriptions.
pub const SPANISH_LOCALES: [&str; 2] = ["es-ES", "es-419"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    /// From the locale Discord sends with each interaction. Unknown ones get English.
    pub fn of(locale: &str) -> Self {
        let base = locale.split(['-', '_']).next().unwrap_or_default();
        if base.eq_ignore_ascii_case("es") {
            Self::Es
        } else {
            Self::En
        }
    }

    pub fn pick<T>(self, en: T, es: T) -> T {
        match self {
            Self::En => en,
            Self::Es => es,
        }
    }
}

/// Text in every language, for something written before knowing who will read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub en: String,
    pub es: String,
}

impl Text {
    pub fn new(en: impl Into<String>, es: impl Into<String>) -> Self {
        Self {
            en: en.into(),
            es: es.into(),
        }
    }

    pub fn get(&self, lang: Lang) -> &str {
        lang.pick(&self.en, &self.es)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_locales_get_spanish_and_the_rest_english() {
        for locale in ["es-ES", "es-419", "es", "ES"] {
            assert_eq!(Lang::of(locale), Lang::Es, "{locale}");
        }
        for locale in ["en-US", "en-GB", "pt-BR", "fr", "", "est"] {
            assert_eq!(Lang::of(locale), Lang::En, "{locale}");
        }
    }
}
