//! Interface language. English by default; Portuguese when `language = "pt"`.
//!
//! Every user-facing string goes through `tr!(english, portuguese, args…)`.

use serde::Deserialize;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Lang {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "pt", alias = "pt-br", alias = "pt-BR", alias = "pt_BR")]
    Pt,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// Set the language for the whole process.
pub fn set(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::Pt as u8 { Lang::Pt } else { Lang::En }
}

pub fn is_pt() -> bool {
    current() == Lang::Pt
}

/// `tr!("english", "português")` -> `&'static str`.
#[macro_export]
macro_rules! tr {
    ($en:literal, $pt:literal $(,)?) => {
        if $crate::i18n::is_pt() { $pt } else { $en }
    };
}

/// `trf!("created {name}", "criada {name}")` -> `String` (format! in the chosen language).
#[macro_export]
macro_rules! trf {
    ($en:literal, $pt:literal $(, $($arg:tt)*)?) => {
        if $crate::i18n::is_pt() { format!($pt $(, $($arg)*)?) } else { format!($en $(, $($arg)*)?) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codes() {
        #[derive(Deserialize)]
        struct C {
            l: Lang,
        }
        let p = |s: &str| toml::from_str::<C>(&format!("l = \"{s}\"")).unwrap().l;
        assert_eq!(p("en"), Lang::En);
        assert_eq!(p("pt"), Lang::Pt);
        assert_eq!(p("pt-BR"), Lang::Pt);
        assert!(toml::from_str::<C>("l = \"fr\"").is_err());
    }
}
