//! Italian / English. Texts are written as `tr!("italiano", "English")`, and
//! `trf!("formato {}", "format {}", args)` for formatted ones.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn set_english(v: bool) {
    ENGLISH.store(v, Ordering::Relaxed);
}

/// Italian when the system speaks Italian, English otherwise.
pub fn system_is_italian() -> bool {
    sys_locale::get_locale().map(|l| l.to_lowercase().starts_with("it")).unwrap_or(false)
}

/// Applies a saved choice ("it", "en") or, with none, the system language.
pub fn apply(choice: Option<&str>) {
    set_english(match choice {
        Some("en") => true,
        Some("it") => false,
        _ => !system_is_italian(),
    });
}

macro_rules! tr {
    ($it:literal, $en:literal) => {
        if $crate::i18n::en() {
            $en
        } else {
            $it
        }
    };
}

macro_rules! trf {
    ($it:literal, $en:literal $(, $a:expr)* $(,)?) => {
        if $crate::i18n::en() {
            format!($en $(, $a)*)
        } else {
            format!($it $(, $a)*)
        }
    };
}
