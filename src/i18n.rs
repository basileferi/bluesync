// SPDX-License-Identifier: Apache-2.0
//! Translation helpers.

use gettextrs::{LocaleCategory, gettext, ngettext};

use crate::config;

/// Sets up translations. `language` is the one chosen in the preferences,
/// or `None` to follow the system.
pub fn init(language: Option<&str>) {
    #[cfg(target_os = "macos")]
    if language.is_none() {
        use_system_languages();
    }
    // SAFETY: called once at startup, before any other thread exists.
    let locale = unsafe { gettextrs::setlocale(LocaleCategory::LcAll, "") };
    if let Some(language) = language {
        use_language(language, locale.as_deref());
    }
    if let Err(err) = gettextrs::bindtextdomain(config::GETTEXT_PACKAGE, config::localedir()) {
        tracing::warn!("translations unavailable: {err}");
    }
    let _ = gettextrs::bind_textdomain_codeset(config::GETTEXT_PACKAGE, "UTF-8");
    let _ = gettextrs::textdomain(config::GETTEXT_PACKAGE);
    // GTK and libadwaita look for their translations where Homebrew
    // installed them; the app bundle carries its own copies.
    #[cfg(target_os = "macos")]
    if crate::bundle::resources().is_some() {
        for domain in ["gtk40", "libadwaita"] {
            let _ = gettextrs::bindtextdomain(domain, config::localedir());
        }
    }
}

/// Makes `language` the interface language, whatever the system uses.
/// `locale` is the locale the C library picked from the environment.
fn use_language(language: &str, locale: Option<&[u8]>) {
    tracing::info!("interface language: {language}");
    // SAFETY: called once at startup, before any other thread exists.
    unsafe {
        std::env::set_var("LANGUAGE", language);
    }
    // gettext ignores LANGUAGE in the "C" locale, which is what apps get
    // when no locale is set. Fall back to a UTF-8 locale for messages.
    let plain = locale.is_none_or(|l| l == b"C" || l == b"POSIX");
    if plain {
        for candidate in [
            format!("{}.UTF-8", posix_default(language)),
            "C.UTF-8".into(),
        ] {
            // SAFETY: as above.
            if unsafe { gettextrs::setlocale(LocaleCategory::LcMessages, candidate) }.is_some() {
                break;
            }
        }
    }
}

/// Most common locale for a language code, e.g. `fr_FR` for `fr`.
fn posix_default(language: &str) -> String {
    match language {
        "en" => "en_US".to_owned(),
        other => format!("{other}_{}", other.to_ascii_uppercase()),
    }
}

/// Apps opened from the Finder get no locale environment variables, so take
/// the languages from the system settings.
#[cfg(target_os = "macos")]
fn use_system_languages() {
    use objc2_core_foundation::{CFLocale, CFString};

    let set = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"];
    if set.iter().any(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let Some(languages) = CFLocale::preferred_languages() else {
        return;
    };
    // SAFETY: the preferred languages are strings.
    let languages: Vec<String> = unsafe { languages.cast_unchecked::<CFString>() }
        .iter()
        .map(|tag| posix_locale(&tag.to_string()))
        .collect();
    let Some(first) = languages.first() else {
        return;
    };
    tracing::info!("system languages: {languages:?}");
    // SAFETY: called once at startup, before any other thread exists.
    unsafe {
        std::env::set_var("LANG", format!("{first}.UTF-8"));
        std::env::set_var("LANGUAGE", languages.join(":"));
    }
}

/// Turns a language tag like `fr-FR` or `zh-Hans-CN` into a POSIX locale
/// name like `fr_FR` or `zh_CN`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn posix_locale(tag: &str) -> String {
    let mut parts = tag.split(['-', '_']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    let region = parts.find(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()));
    match region {
        Some(region) => format!("{language}_{}", region.to_ascii_uppercase()),
        None => language,
    }
}

/// Translates `msgid` and replaces each `{}` with the next argument.
pub fn gettext_f(msgid: &str, args: &[&str]) -> String {
    fill(gettext(msgid), args)
}

/// Plural-aware variant of [`gettext_f`].
pub fn ngettext_f(singular: &str, plural: &str, n: u32, args: &[&str]) -> String {
    fill(ngettext(singular, plural, n), args)
}

fn fill(mut text: String, args: &[&str]) -> String {
    for arg in args {
        text = text.replacen("{}", arg, 1);
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts_language_tags() {
        assert_eq!(super::posix_locale("fr-FR"), "fr_FR");
        assert_eq!(super::posix_locale("fr"), "fr");
        assert_eq!(super::posix_locale("zh-Hans-CN"), "zh_CN");
        assert_eq!(super::posix_locale("en_GB"), "en_GB");
    }

    #[test]
    fn picks_default_locales() {
        assert_eq!(super::posix_default("fr"), "fr_FR");
        assert_eq!(super::posix_default("en"), "en_US");
    }

    #[test]
    fn fills_placeholders_in_order() {
        assert_eq!(super::fill("{} of {}".into(), &["1", "2"]), "1 of 2");
        assert_eq!(super::fill("none".into(), &["x"]), "none");
    }
}
