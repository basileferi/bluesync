// SPDX-License-Identifier: Apache-2.0
//! Running from `Bluesync.app` on macOS.
//!
//! The bundle carries everything GTK needs in `Contents/Resources`: icons,
//! GSettings schemas, translations and the image loader for SVG icons. The
//! paths GTK was built with point to Homebrew, which most Macs do not have,
//! so they are replaced at startup.

use std::path::{Path, PathBuf};

/// Placeholder for the resources path in the bundled loader cache.
const RESOURCES_TOKEN: &str = "@RESOURCES@";
const LOADERS_DIR: &str = "lib/gdk-pixbuf-2.0/2.10.0";

/// `Contents/Resources` of the running bundle, if Bluesync runs from one.
pub fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    if macos.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    let resources = contents.join("Resources");
    resources.is_dir().then_some(resources)
}

/// Points GTK at the bundled files. Must run before GTK starts.
pub fn setup() {
    let Some(resources) = resources() else {
        return;
    };
    tracing::info!("running from the app bundle in {}", resources.display());
    let share = resources.join("share");
    let loaders = loader_cache(&resources);
    // SAFETY: called once at startup, before any other thread exists.
    unsafe {
        std::env::set_var("XDG_DATA_DIRS", &share);
        std::env::set_var("GSETTINGS_SCHEMA_DIR", share.join("glib-2.0/schemas"));
        if let Some(loaders) = loaders {
            std::env::set_var("GDK_PIXBUF_MODULE_FILE", loaders);
        }
    }
}

/// The image loader cache lists loaders by absolute path, which depends on
/// where the app was copied. Fill in the bundled template and write it to
/// the user's cache directory.
fn loader_cache(resources: &Path) -> Option<PathBuf> {
    let template = resources.join(LOADERS_DIR).join("loaders.cache.in");
    let text = std::fs::read_to_string(&template).ok()?;
    let text = text.replace(RESOURCES_TOKEN, &resources.to_string_lossy());
    let path = gtk::glib::user_cache_dir()
        .join("bluesync")
        .join("loaders.cache");
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, text));
    match written {
        Ok(()) => Some(path),
        Err(err) => {
            tracing::warn!("could not write {}: {err}", path.display());
            None
        }
    }
}
