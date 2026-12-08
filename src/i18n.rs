// SPDX-License-Identifier: Apache-2.0
//! Translation helpers.

use gettextrs::{LocaleCategory, gettext, ngettext};

use crate::config;

pub fn init() {
    // SAFETY: called once at startup, before any other thread exists.
    unsafe {
        gettextrs::setlocale(LocaleCategory::LcAll, "");
    }
    if let Err(err) = gettextrs::bindtextdomain(config::GETTEXT_PACKAGE, config::localedir()) {
        tracing::warn!("translations unavailable: {err}");
    }
    let _ = gettextrs::bind_textdomain_codeset(config::GETTEXT_PACKAGE, "UTF-8");
    let _ = gettextrs::textdomain(config::GETTEXT_PACKAGE);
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
    fn fills_placeholders_in_order() {
        assert_eq!(super::fill("{} of {}".into(), &["1", "2"]), "1 of 2");
        assert_eq!(super::fill("none".into(), &["x"]), "none");
    }
}
