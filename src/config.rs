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
///
/// Inside an AppImage the install prefix does not exist on the host, so the
/// translations bundled in the image are used instead.
pub fn localedir() -> String {
    if let Ok(dir) = std::env::var("BLUESYNC_LOCALEDIR") {
        return dir;
    }
    std::env::var_os("APPDIR")
        .map(|appdir| std::path::Path::new(&appdir).join("share/locale"))
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_else(|| LOCALEDIR.to_owned())
}
