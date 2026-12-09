// SPDX-License-Identifier: Apache-2.0
//! Bluesync: play audio on several Bluetooth speakers at the same time.

mod audio;
mod bluetooth;
#[cfg(target_os = "macos")]
mod bundle;
mod config;
mod i18n;
mod logging;
mod store;
mod uninstall;
mod widgets;
mod window;

use std::os::unix::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

/// Set to start Bluesync again once it quits, to apply a new language.
static RESTART: AtomicBool = AtomicBool::new(false);

fn main() -> glib::ExitCode {
    logging::init();
    tracing::info!(
        "Bluesync {} on {} ({})",
        config::VERSION,
        os_name(),
        std::env::consts::ARCH
    );
    #[cfg(target_os = "macos")]
    bundle::setup();
    i18n::init(store::Store::load().language.as_deref());
    glib::set_application_name("Bluesync");

    let app = adw::Application::builder()
        .application_id(config::APP_ID)
        .build();
    app.connect_startup(setup_actions);
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => window::Window::new(app).present(),
    });
    let code = app.run();
    if RESTART.load(Ordering::Relaxed) {
        restart();
    }
    code
}

/// Replaces this process with a new Bluesync. Groups keep playing in the
/// sound server meanwhile.
fn restart() {
    // Inside an AppImage, start the image again rather than the binary
    // from its temporary mount point.
    let program = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    let Some(program) = program else {
        tracing::error!("cannot restart: unknown executable");
        return;
    };
    tracing::info!("restarting {}", program.display());
    let err = std::process::Command::new(&program)
        .args(std::env::args_os().skip(1))
        .exec();
    tracing::error!("could not restart {}: {err}", program.display());
}

fn setup_actions(app: &adw::Application) {
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &adw::Application, _, _| {
            for window in app.windows() {
                window.close();
            }
        })
        .build();
    let about = gio::ActionEntry::builder("about")
        .activate(|app: &adw::Application, _, _| show_about(app))
        .build();
    let restart = gio::ActionEntry::builder("restart")
        .activate(|app: &adw::Application, _, _| {
            RESTART.store(true, Ordering::Relaxed);
            app.activate_action("quit", None);
        })
        .build();
    app.add_action_entries([quit, about, restart]);

    app.set_accels_for_action("app.quit", &["<Primary>q"]);
    app.set_accels_for_action("window.close", &["<Primary>w"]);
    app.set_accels_for_action("win.new-group", &["<Primary>n"]);
    app.set_accels_for_action("win.preferences", &["<Primary>comma"]);
    app.set_accels_for_action("win.scan", &["<Primary>r", "F5"]);
}

fn show_about(app: &adw::Application) {
    let about = adw::AboutDialog::builder()
        .application_name("Bluesync")
        .application_icon(config::APP_ID)
        .developer_name("basileferi")
        .version(config::VERSION)
        .website(config::REPOSITORY)
        .issue_url(format!("{}/issues", config::REPOSITORY))
        .license_type(gtk::License::Apache20)
        .comments(gettext(
            "Play audio on several Bluetooth speakers at the same time",
        ))
        .translator_credits(gettext("translator-credits"))
        .debug_info(debug_info())
        .debug_info_filename("bluesync-debug-info.txt")
        .build();
    about.present(app.active_window().as_ref());
}

fn os_name() -> String {
    glib::os_info("PRETTY_NAME")
        .map(Into::into)
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

/// System details and recent log lines, to attach to bug reports.
fn debug_info() -> String {
    let mut info = format!(
        "Bluesync {}\nSystem: {} ({})\nGTK {}.{}.{}, libadwaita {}.{}.{}\nLanguages: {}\nSettings: {}\n\nRecent log:\n",
        config::VERSION,
        os_name(),
        std::env::consts::ARCH,
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
        adw::major_version(),
        adw::minor_version(),
        adw::micro_version(),
        glib::language_names().join(", "),
        store::Store::path().display(),
    );
    for line in logging::recent_lines() {
        info.push_str(&line);
        info.push('\n');
    }
    info
}
