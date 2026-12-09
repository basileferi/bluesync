// SPDX-License-Identifier: Apache-2.0
//! Erasing Bluesync's data and removing the app itself.
//!
//! How the app can be removed depends on how it was installed: an AppImage
//! or a macOS app bundle is a file the user owns and can be moved to the
//! trash, while a Flatpak or a system package can only be removed by the
//! tool that installed it.

use std::path::{Path, PathBuf};

use gtk::gio::prelude::*;
use gtk::{gio, glib};

/// How Bluesync was installed.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallKind {
    /// The AppImage file.
    AppImage(PathBuf),
    Flatpak,
    /// The `.app` bundle.
    MacApp(PathBuf),
    /// A distribution package or a build installed with Meson.
    System,
}

pub fn install_kind() -> InstallKind {
    detect(
        std::env::var_os("APPIMAGE").map(PathBuf::from),
        std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists(),
        std::env::current_exe().ok(),
    )
}

fn detect(appimage: Option<PathBuf>, flatpak: bool, exe: Option<PathBuf>) -> InstallKind {
    if let Some(path) = appimage.filter(|p| p.is_absolute()) {
        return InstallKind::AppImage(path);
    }
    if flatpak {
        return InstallKind::Flatpak;
    }
    match exe.as_deref().and_then(mac_bundle) {
        Some(app) => InstallKind::MacApp(app),
        None => InstallKind::System,
    }
}

/// The `.app` bundle of an executable in `Bluesync.app/Contents/MacOS/`.
fn mac_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_bundle = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app";
    is_bundle.then(|| app.to_path_buf())
}

/// Deletes the groups, settings and cached files.
pub fn erase_files() {
    for dir in [glib::user_config_dir(), glib::user_cache_dir()] {
        let dir = dir.join("bluesync");
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => tracing::info!("deleted {}", dir.display()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => tracing::warn!("could not delete {}: {err}", dir.display()),
        }
    }
}

/// Moves the app to the trash, with the menu entries that start it. Only
/// for the kinds of installation that are files the user owns.
pub fn remove_app(kind: &InstallKind) -> Result<(), String> {
    match kind {
        InstallKind::AppImage(path) => {
            trash(path)?;
            // Menu entries made by tools such as Gear Lever.
            let entries = glib::user_data_dir().join("applications");
            for entry in std::fs::read_dir(&entries).into_iter().flatten().flatten() {
                let file = entry.path();
                if file.extension().is_some_and(|e| e == "desktop")
                    && std::fs::read_to_string(&file)
                        .is_ok_and(|text| desktop_entry_runs(&text, path))
                {
                    if let Err(err) = trash(&file) {
                        tracing::warn!("could not remove {}: {err}", file.display());
                    }
                }
            }
            Ok(())
        }
        InstallKind::MacApp(path) => trash(path),
        InstallKind::Flatpak | InstallKind::System => Ok(()),
    }
}

/// Whether the `Exec` line of a desktop entry starts `program`.
fn desktop_entry_runs(text: &str, program: &Path) -> bool {
    text.lines()
        .filter_map(|line| line.strip_prefix("Exec="))
        .any(|exec| {
            let exec = exec.trim_start();
            let first = match exec.strip_prefix('"') {
                Some(rest) => rest.split('"').next(),
                None => exec.split_whitespace().next(),
            };
            first.is_some_and(|first| Path::new(first) == program)
        })
}

fn trash(path: &Path) -> Result<(), String> {
    tracing::info!("moving {} to the trash", path.display());
    let result = gio::File::for_path(path).trash(gio::Cancellable::NONE);
    #[cfg(target_os = "macos")]
    if result.is_err() {
        return trash_on_mac(path);
    }
    result.map_err(|err| err.to_string())
}

/// Moves `path` into the user's Trash folder, for GLib versions that cannot
/// trash files on macOS.
#[cfg(target_os = "macos")]
fn trash_on_mac(path: &Path) -> Result<(), String> {
    let trash = glib::home_dir().join(".Trash");
    let name = path.file_name().ok_or("no file name")?;
    let mut target = trash.join(name);
    let mut n = 2;
    while target.exists() {
        target = trash.join(format!("{} {n}", name.to_string_lossy()));
        n += 1;
    }
    std::fs::rename(path, &target).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_how_bluesync_was_installed() {
        let image = PathBuf::from("/home/me/Apps/Bluesync-x86_64.AppImage");
        assert_eq!(
            detect(Some(image.clone()), false, None),
            InstallKind::AppImage(image)
        );
        assert_eq!(detect(None, true, None), InstallKind::Flatpak);
        assert_eq!(
            detect(
                None,
                false,
                Some("/Applications/Bluesync.app/Contents/MacOS/bluesync".into())
            ),
            InstallKind::MacApp("/Applications/Bluesync.app".into())
        );
        assert_eq!(
            detect(None, false, Some("/usr/bin/bluesync".into())),
            InstallKind::System
        );
        // A relative APPIMAGE is not trusted.
        assert_eq!(
            detect(Some("Bluesync.AppImage".into()), false, None),
            InstallKind::System
        );
    }

    #[test]
    fn finds_desktop_entries_of_the_appimage() {
        let image = Path::new("/home/me/AppImages/bluesync.appimage");
        let quoted =
            "[Desktop Entry]\nName=Bluesync\nExec=\"/home/me/AppImages/bluesync.appimage\" %U\n";
        let plain = "[Desktop Entry]\nExec=/home/me/AppImages/bluesync.appimage\n";
        let other = "[Desktop Entry]\nExec=/usr/bin/bluesync\n";
        assert!(desktop_entry_runs(quoted, image));
        assert!(desktop_entry_runs(plain, image));
        assert!(!desktop_entry_runs(other, image));
    }
}
