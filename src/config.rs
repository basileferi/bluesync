// SPDX-License-Identifier: Apache-2.0
//! Build-time constants. Meson passes the install paths through environment
//! variables; plain `cargo build` falls back to standard locations.

pub const APP_ID: &str = "io.github.basileferi.Bluesync";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GETTEXT_PACKAGE: &str = "bluesync";
pub const REPOSITORY: &str = "https://github.com/basileferi/bluesync";

const LOCALEDIR: &str = match option_env!("BLUESYNC_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/share/locale",
};

/// Translation directory, overridable at run time for development.
pub fn localedir() -> String {
    std::env::var("BLUESYNC_LOCALEDIR").unwrap_or_else(|_| LOCALEDIR.to_owned())
}
