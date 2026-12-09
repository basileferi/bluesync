// SPDX-License-Identifier: Apache-2.0
//! Bluesync: play audio on several Bluetooth speakers at the same time.

mod audio;
mod bluetooth;
mod config;
mod i18n;
mod store;
mod widgets;
mod window;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use tracing_subscriber::EnvFilter;

fn main() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("BLUESYNC_LOG").unwrap_or_else(|_| "bluesync=info".into()),
        )
        .init();
    i18n::init();
    glib::set_application_name("Bluesync");

    let app = adw::Application::builder()
        .application_id(config::APP_ID)
        .build();
    app.connect_startup(setup_actions);
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => window::Window::new(app).present(),
    });
    app.run()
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
    app.add_action_entries([quit, about]);

    app.set_accels_for_action("app.quit", &["<Primary>q"]);
    app.set_accels_for_action("window.close", &["<Primary>w"]);
    app.set_accels_for_action("win.new-group", &["<Primary>n"]);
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
        .build();
    about.present(app.active_window().as_ref());
}
