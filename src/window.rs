// SPDX-License-Identifier: Apache-2.0
//! Main window and the logic that keeps groups, devices and the sound server
//! in step.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::audio::{Audio, AudioEvent, Sink, Snapshot, group_sink_name};
use crate::bluetooth::{Adapter, Bluetooth, BtEvent, Device};
use crate::i18n::gettext_f;
use crate::store::{AppRule, Group, Member, Store};
use crate::uninstall::{self, InstallKind};
use crate::widgets::group_card::{GroupActions, GroupOutput, GroupStatus};
use crate::widgets::{DeviceRow, GroupCard, NewGroupDialog, device_row};

/// How long a scan runs before it stops by itself. Scanning reduces the
/// bandwidth available to audio, so it should not run forever.
const SCAN_DURATION: Duration = Duration::from_secs(30);
/// Time allowed for a freshly loaded group to show up in the sink list.
const LOAD_GRACE: Duration = Duration::from_secs(3);
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Longest time streams stay muted while a group restarts.
const HOLD_LIMIT: Duration = Duration::from_secs(5);

/// Interface languages: code and name, written in that language.
const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("fr", "Français")];

#[derive(Clone, Copy, PartialEq)]
enum BannerKind {
    None,
    AudioUnavailable,
    BluetoothUnavailable,
    NoAdapter,
    PoweredOff,
}

pub struct Window {
    win: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    banner_kind: Cell<BannerKind>,
    scan_button: gtk::Button,
    scan_stack: gtk::Stack,
    groups_box: gtk::Box,
    groups_header: adw::PreferencesGroup,
    empty_groups: adw::StatusPage,
    apps_list: gtk::ListBox,
    speakers_list: gtk::ListBox,
    nearby_group: adw::PreferencesGroup,
    nearby_spinner: adw::Spinner,
    nearby_list: gtk::ListBox,
    scan_action: gio::SimpleAction,
    new_group_action: gio::SimpleAction,

    audio: OnceCell<Audio>,
    audio_state: Cell<Option<bool>>,
    snapshot: RefCell<Snapshot>,
    restored: Cell<bool>,

    bluetooth: RefCell<Option<Bluetooth>>,
    bluetooth_state: Cell<Option<bool>>,
    adapter: RefCell<Option<Adapter>>,
    devices: RefCell<HashMap<String, Device>>,
    device_rows: RefCell<HashMap<String, Rc<DeviceRow>>>,
    busy_devices: RefCell<HashSet<String>>,
    scan_timeout: RefCell<Option<glib::SourceId>>,

    store: RefCell<Store>,
    save_source: RefCell<Option<glib::SourceId>>,
    /// The user erased all data: nothing must be saved again.
    erased: Cell<bool>,
    cards: RefCell<Vec<Rc<GroupCard>>>,
    cards_signature: RefCell<Vec<String>>,
    loading: RefCell<HashSet<String>>,
    unloading: RefCell<HashSet<String>>,
    /// Outputs each running group was started with, by group id.
    loaded_members: RefCell<HashMap<String, Vec<String>>>,
    /// Streams muted while their group restarts, by group id.
    held_streams: RefCell<HashMap<String, (Vec<HeldStream>, Instant)>>,

    app_rows: RefCell<Vec<AppRow>>,
    apps_signature: RefCell<Vec<String>>,
    /// Output each entry of the application menus stands for, `None` being
    /// the default output.
    app_targets: RefCell<Vec<Option<Member>>>,
    /// Streams asked to move to their saved output, and where.
    rule_moves: RefCell<HashSet<(u32, String)>>,
}

/// A stream muted while its group restarts.
struct HeldStream {
    id: u32,
    /// The stream plays on the default output rather than on the group by
    /// name. The sound server brings it back by itself, and moving it by
    /// hand could tie it to the group for good.
    follows_default: bool,
}

/// An application, as listed in the Applications section.
#[derive(Clone)]
struct AppInfo {
    key: String,
    name: String,
    icon: Option<String>,
}

/// Menu to choose where an application plays.
struct AppRow {
    app: AppInfo,
    row: adw::ComboRow,
    handler: glib::SignalHandlerId,
    forget: gtk::Button,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let store = Store::load();

        let scan_stack = gtk::Stack::new();
        scan_stack.add_named(
            &gtk::Image::from_icon_name("system-search-symbolic"),
            Some("idle"),
        );
        scan_stack.add_named(&adw::Spinner::new(), Some("scanning"));
        let scan_button = gtk::Button::builder()
            .child(&scan_stack)
            .action_name("win.scan")
            .tooltip_text(gettext("Search for Devices"))
            .visible(Bluetooth::CAN_DISCOVER)
            .build();

        let menu = gio::Menu::new();
        menu.append(Some(&gettext("_Preferences")), Some("win.preferences"));
        menu.append(Some(&gettext("_About Bluesync")), Some("app.about"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text(gettext("Main Menu"))
            .build();

        let header = adw::HeaderBar::new();
        header.pack_start(&scan_button);
        if let Some(uri) = Bluetooth::SETTINGS_URI {
            header.pack_start(&bluetooth_settings_button(uri));
        }
        header.pack_end(&menu_button);

        let banner = adw::Banner::new("");

        // Groups.
        let groups_box = gtk::Box::new(gtk::Orientation::Vertical, 24);
        let empty_groups = adw::StatusPage::builder()
            .icon_name("audio-speakers-symbolic")
            .title(gettext("Play on Several Outputs"))
            .description(gettext(
                "Create a group to play your audio on several outputs at once: Bluetooth speakers, headphones, USB or HDMI.",
            ))
            .css_classes(["compact"])
            .child(
                &gtk::Button::builder()
                    .label(gettext("_New Group"))
                    .use_underline(true)
                    .action_name("win.new-group")
                    .halign(gtk::Align::Center)
                    .css_classes(["pill", "suggested-action"])
                    .build(),
            )
            .build();

        let new_group_button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("list-add-symbolic")
                    .label(gettext("New Group"))
                    .build(),
            )
            .action_name("win.new-group")
            .css_classes(["flat"])
            .build();
        let groups_header = adw::PreferencesGroup::builder()
            .title(gettext("Groups"))
            .header_suffix(&new_group_button)
            .build();

        // Where each application plays.
        let apps_list = device_list(&gettext("Apps that play sound appear here"));
        let apps_group = adw::PreferencesGroup::builder()
            .title(gettext("Applications"))
            .description(gettext("Choose where each app plays its sound"))
            .visible(Audio::CAN_ROUTE_APPS)
            .build();
        apps_group.add(&apps_list);

        // Paired speakers.
        let speakers_list = device_list(&if Bluetooth::CAN_DISCOVER {
            gettext("No speakers yet. Search for devices to add one.")
        } else {
            gettext("No speakers yet. Pair one in Bluetooth Settings.")
        });
        let speakers_group = adw::PreferencesGroup::builder()
            .title(gettext("Bluetooth Devices"))
            .build();
        speakers_group.add(&speakers_list);

        // Devices found by a scan.
        let nearby_list = device_list(&gettext("Searching…"));
        let nearby_spinner = adw::Spinner::new();
        let nearby_group = adw::PreferencesGroup::builder()
            .title(gettext("Nearby Devices"))
            .description(gettext("Put your speaker in pairing mode to see it here"))
            .header_suffix(&nearby_spinner)
            .visible(false)
            .build();
        nearby_group.add(&nearby_list);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&empty_groups);
        content.append(&groups_header);
        content.append(&groups_box);
        content.append(&apps_group);
        content.append(&speakers_group);
        content.append(&nearby_group);

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(
                &adw::Clamp::builder()
                    .maximum_size(640)
                    .child(&content)
                    .build(),
            )
            .build();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&scrolled));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&banner);
        toolbar.set_content(Some(&toasts));

        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("Bluesync")
            .default_width(store.window.width)
            .default_height(store.window.height)
            .maximized(store.window.maximized)
            .width_request(360)
            .height_request(294)
            .content(&toolbar)
            .build();

        let scan_action = gio::SimpleAction::new("scan", None);
        let new_group_action = gio::SimpleAction::new("new-group", None);
        let preferences_action = gio::SimpleAction::new("preferences", None);
        let forget_action = gio::SimpleAction::new("forget-device", Some(glib::VariantTy::STRING));
        scan_action.set_enabled(false);
        new_group_action.set_enabled(false);
        win.add_action(&scan_action);
        win.add_action(&new_group_action);
        win.add_action(&forget_action);
        win.add_action(&preferences_action);

        let this = Rc::new(Self {
            win,
            toasts,
            banner,
            banner_kind: Cell::new(BannerKind::None),
            scan_button,
            scan_stack,
            groups_box,
            groups_header,
            empty_groups,
            apps_list,
            speakers_list,
            nearby_group,
            nearby_spinner,
            nearby_list,
            scan_action,
            new_group_action,
            audio: OnceCell::new(),
            audio_state: Cell::new(None),
            snapshot: RefCell::default(),
            restored: Cell::new(false),
            bluetooth: RefCell::new(None),
            bluetooth_state: Cell::new(None),
            adapter: RefCell::new(None),
            devices: RefCell::default(),
            device_rows: RefCell::default(),
            busy_devices: RefCell::default(),
            scan_timeout: RefCell::new(None),
            store: RefCell::new(store),
            save_source: RefCell::new(None),
            erased: Cell::new(false),
            cards: RefCell::default(),
            cards_signature: RefCell::default(),
            loading: RefCell::default(),
            unloading: RefCell::default(),
            loaded_members: RefCell::default(),
            held_streams: RefCell::default(),
            app_rows: RefCell::default(),
            apps_signature: RefCell::default(),
            app_targets: RefCell::default(),
            rule_moves: RefCell::default(),
        });

        this.connect_signals(&forget_action, &preferences_action);
        this.start_audio();
        this.start_bluetooth();
        this.refresh_groups_ui();
        this
    }

    pub fn present(&self) {
        self.win.present();
    }

    fn connect_signals(
        self: &Rc<Self>,
        forget_action: &gio::SimpleAction,
        preferences_action: &gio::SimpleAction,
    ) {
        let weak = Rc::downgrade(self);
        preferences_action.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.show_preferences();
            }
        });

        let weak = Rc::downgrade(self);
        self.scan_action.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.toggle_scan();
            }
        });

        let weak = Rc::downgrade(self);
        self.new_group_action.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.show_new_group_dialog();
            }
        });

        let weak = Rc::downgrade(self);
        forget_action.connect_activate(move |_, param| {
            let (Some(this), Some(path)) = (weak.upgrade(), param.and_then(|p| p.str())) else {
                return;
            };
            this.forget_device(path);
        });

        let weak = Rc::downgrade(self);
        self.banner.connect_button_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.on_banner_button();
            }
        });

        // The window owns the controller until it is closed.
        let strong = RefCell::new(Some(self.clone()));
        self.win.connect_close_request(move |win| {
            if let Some(this) = strong.borrow_mut().take() {
                this.on_close(win);
            }
            glib::Propagation::Proceed
        });
    }

    fn on_close(&self, win: &adw::ApplicationWindow) {
        if self.scan_timeout.borrow().is_some() {
            self.stop_scan();
        }
        if let Some(id) = self.save_source.take() {
            id.remove();
        }
        if self.erased.get() {
            return;
        }
        let mut store = self.store.borrow_mut();
        let (width, height) = win.default_size();
        store.window.width = width;
        store.window.height = height;
        store.window.maximized = win.is_maximized();
        store.save();
    }

    fn toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        toast.set_use_markup(false);
        self.toasts.add_toast(toast);
    }

    fn schedule_save(self: &Rc<Self>) {
        if let Some(id) = self.save_source.take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SAVE_DELAY, move || {
            if let Some(this) = weak.upgrade() {
                this.save_source.take();
                if !this.erased.get() {
                    this.store.borrow().save();
                }
            }
        });
        self.save_source.replace(Some(id));
    }

    // ----- Status banner -----

    fn update_banner(&self) {
        let adapter = self.adapter.borrow();
        let kind = if self.audio_state.get() == Some(false) {
            BannerKind::AudioUnavailable
        } else if self.bluetooth_state.get() == Some(false) {
            BannerKind::BluetoothUnavailable
        } else if self.bluetooth_state.get() == Some(true) && adapter.is_none() {
            BannerKind::NoAdapter
        } else if adapter.as_ref().is_some_and(|a| !a.powered) {
            BannerKind::PoweredOff
        } else {
            BannerKind::None
        };
        if kind == self.banner_kind.replace(kind) && kind != BannerKind::None {
            return;
        }
        let (title, button) = match kind {
            BannerKind::None => {
                self.banner.set_revealed(false);
                return;
            }
            BannerKind::AudioUnavailable => (gettext("Not connected to the sound server"), None),
            BannerKind::BluetoothUnavailable => {
                (gettext("The Bluetooth service is not running"), None)
            }
            BannerKind::NoAdapter => (gettext("No Bluetooth adapter found"), None),
            BannerKind::PoweredOff => (
                gettext("Bluetooth is turned off"),
                Bluetooth::CAN_POWER_ON.then(|| gettext("_Turn On")),
            ),
        };
        self.banner.set_title(&title);
        self.banner.set_button_label(button.as_deref());
        self.banner.set_revealed(true);
    }

    fn on_banner_button(self: &Rc<Self>) {
        if self.banner_kind.get() != BannerKind::PoweredOff {
            return;
        }
        let (Some(bt), Some(adapter)) = (
            self.bluetooth.borrow().clone(),
            self.adapter.borrow().clone(),
        ) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(err) = bt.power_on(&adapter.path).await {
                if let Some(this) = weak.upgrade() {
                    this.toast(&gettext_f("Could not turn on Bluetooth: {}", &[&err]));
                }
            }
        });
    }

    // ----- Sound server -----

    fn start_audio(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let audio = Audio::new(move |event| {
            if let Some(this) = weak.upgrade() {
                this.on_audio_event(event);
            }
        });
        let _ = self.audio.set(audio);

        // Only complain if the connection takes unusually long.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(this) = weak.upgrade() {
                if this.audio_state.get().is_none() {
                    this.audio_state.set(Some(false));
                    this.update_banner();
                }
            }
        });
    }

    fn audio(&self) -> &Audio {
        self.audio
            .get()
            .expect("audio is initialized in Window::new")
    }

    fn on_audio_event(self: &Rc<Self>, event: AudioEvent) {
        match event {
            AudioEvent::Connected => {
                self.audio_state.set(Some(true));
                self.update_banner();
            }
            AudioEvent::Disconnected => {
                self.audio_state.set(Some(false));
                self.loading.borrow_mut().clear();
                self.unloading.borrow_mut().clear();
                self.held_streams.borrow_mut().clear();
                self.update_banner();
            }
            AudioEvent::Updated(snapshot) => {
                self.snapshot.replace(snapshot);
                if !self.restored.replace(true) {
                    self.restore_on_launch();
                }
                self.reconcile();
                self.release_held_streams(false);
                self.apply_app_rules();
                self.refresh_groups_ui();
                self.refresh_apps_ui();
            }
        }
    }

    /// Adopts groups still running from an earlier session and starts the
    /// ones marked to start automatically.
    fn restore_on_launch(self: &Rc<Self>) {
        let snapshot = self.snapshot.borrow();
        {
            let mut store = self.store.borrow_mut();
            let mut loaded = self.loaded_members.borrow_mut();
            for group in &mut store.groups {
                let running = snapshot.sink_by_name(&group_sink_name(&group.id)).is_some();
                group.enabled = running || group.auto_activate;
                if running {
                    loaded.insert(group.id.clone(), member_sink_names(group, &snapshot));
                }
            }
        }
        // Remove leftovers of groups that no longer exist.
        let store = self.store.borrow();
        for sink in &snapshot.sinks {
            if let Some(id) = sink.group_id() {
                if store.group(id).is_none() {
                    tracing::info!("removing stale output {}", sink.name);
                    self.audio().unload_group(sink);
                }
            }
        }
    }

    /// Brings the sound server in line with what the user asked for.
    fn reconcile(self: &Rc<Self>) {
        if !self.audio().is_connected() {
            return;
        }
        let snapshot = self.snapshot.borrow().clone();
        let groups = self.store.borrow().groups.clone();
        for group in &groups {
            let sink = snapshot.sink_by_name(&group_sink_name(&group.id));
            if sink.is_some() {
                self.loading.borrow_mut().remove(&group.id);
            } else {
                self.unloading.borrow_mut().remove(&group.id);
            }
            let any_member = group
                .members
                .iter()
                .any(|m| snapshot.member_sink(m).is_some());
            match sink {
                None if group.enabled
                    && any_member
                    && !self.loading.borrow().contains(&group.id) =>
                {
                    self.start_group(group, &snapshot);
                }
                Some(sink) if !group.enabled && !self.unloading.borrow().contains(&group.id) => {
                    let requested = self.audio().unload_group(sink);
                    if requested {
                        self.unloading.borrow_mut().insert(group.id.clone());
                    }
                }
                Some(sink)
                    if group.enabled
                        && !self.loading.borrow().contains(&group.id)
                        && !self.unloading.borrow().contains(&group.id)
                        && self
                            .loaded_members
                            .borrow()
                            .get(&group.id)
                            .is_some_and(|loaded| {
                                *loaded != member_sink_names(group, &snapshot)
                            }) =>
                {
                    // Outputs were added or removed, or one was renamed.
                    tracing::info!("restarting group {} with its new outputs", group.name);
                    self.restart_group(&group.id, sink);
                }
                _ => {}
            }
        }
        self.audio().apply_delays(&snapshot, &groups);
    }

    /// Stops a running group so that `reconcile` starts it again with its
    /// current settings. Its streams are muted meanwhile, so they do not
    /// play on another output for a moment.
    fn restart_group(self: &Rc<Self>, id: &str, sink: &Sink) {
        let held: Vec<HeldStream> = {
            let snapshot = self.snapshot.borrow();
            let is_default = snapshot.default_sink.as_deref() == Some(sink.name.as_str());
            snapshot
                .streams_on(&sink.name)
                .filter(|s| !s.muted)
                .map(|s| HeldStream {
                    id: s.id,
                    follows_default: is_default,
                })
                .collect()
        };
        for stream in &held {
            self.audio().set_stream_muted(stream.id, true);
        }
        if !held.is_empty() {
            self.held_streams
                .borrow_mut()
                .insert(id.to_owned(), (held, Instant::now()));
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(HOLD_LIMIT, move || {
                if let Some(this) = weak.upgrade() {
                    this.release_held_streams(true);
                }
            });
        }
        if self.audio().unload_group(sink) {
            self.unloading.borrow_mut().insert(id.to_owned());
        }
    }

    /// Unmutes the streams of restarted groups once they play on the group
    /// again, moving back the ones that were sent to it by name. With
    /// `expired`, also gives up on groups that took too long.
    fn release_held_streams(&self, expired: bool) {
        let snapshot = self.snapshot.borrow();
        let store = self.store.borrow();
        self.held_streams
            .borrow_mut()
            .retain(|id, (streams, since)| {
                let sink_name = group_sink_name(id);
                let back = snapshot.sink_by_name(&sink_name).is_some()
                    && !self.unloading.borrow().contains(id);
                let give_up = store.group(id).is_none_or(|g| !g.enabled)
                    || (expired && since.elapsed() >= HOLD_LIMIT);
                streams.retain(|held| {
                    let Some(stream) = snapshot.streams.iter().find(|s| s.id == held.id) else {
                        return false; // The application stopped playing.
                    };
                    let on_group = stream.sink.as_deref() == Some(sink_name.as_str());
                    if back && !on_group && !held.follows_default {
                        self.audio().move_stream(stream.id, &sink_name);
                    } else if !(on_group || give_up) {
                        return true;
                    }
                    self.audio().set_stream_muted(stream.id, false);
                    false
                });
                !streams.is_empty()
            });
    }

    fn start_group(self: &Rc<Self>, group: &Group, snapshot: &Snapshot) {
        let sinks = member_sink_names(group, snapshot);
        self.loaded_members
            .borrow_mut()
            .insert(group.id.clone(), sinks.clone());

        // Remember renamed sinks (for example after a profile change).
        if let Some(stored) = self.store.borrow_mut().group_mut(&group.id) {
            for (member, name) in stored.members.iter_mut().zip(&sinks) {
                member.sink_name.clone_from(name);
            }
        }

        self.loading.borrow_mut().insert(group.id.clone());
        let weak = Rc::downgrade(self);
        let id = group.id.clone();
        let name = group.name.clone();
        let make_default = group.make_default;
        self.audio()
            .load_group(&group.id, &group.name, &sinks, move |module| {
                let Some(this) = weak.upgrade() else { return };
                if module.is_some() {
                    tracing::info!("started group {name}");
                    if make_default {
                        this.audio().set_default_sink(&group_sink_name(&id));
                    }
                    let weak = Rc::downgrade(&this);
                    glib::timeout_add_local_once(LOAD_GRACE, move || {
                        if let Some(this) = weak.upgrade() {
                            this.loading.borrow_mut().remove(&id);
                            this.refresh_groups_ui();
                        }
                    });
                } else {
                    this.loading.borrow_mut().remove(&id);
                    if let Some(group) = this.store.borrow_mut().group_mut(&id) {
                        group.enabled = false;
                    }
                    this.schedule_save();
                    this.toast(&gettext_f("Could not start “{}”", &[&name]));
                    this.refresh_groups_ui();
                }
            });
    }

    fn refresh_groups_ui(self: &Rc<Self>) {
        let store = self.store.borrow();
        let snapshot = self.snapshot.borrow();

        let outputs: Vec<Vec<GroupOutput<'_>>> = store
            .groups
            .iter()
            .map(|g| group_outputs(g, &snapshot))
            .collect();
        let signature: Vec<String> = store
            .groups
            .iter()
            .zip(&outputs)
            .map(|(g, outputs)| {
                let outputs: Vec<String> = outputs.iter().map(GroupOutput::signature).collect();
                format!("{}\u{1e}{}", g.id, outputs.join("\u{1e}"))
            })
            .collect();
        if *self.cards_signature.borrow() != signature {
            // Keep the advanced options of each group open or closed.
            let expanded: HashMap<String, bool> = self
                .cards
                .borrow()
                .iter()
                .map(|card| (card.id.clone(), card.is_expanded()))
                .collect();
            while let Some(child) = self.groups_box.first_child() {
                self.groups_box.remove(&child);
            }
            let actions: Rc<dyn GroupActions> = self.clone();
            let actions: Weak<dyn GroupActions> = Rc::downgrade(&actions);
            let cards: Vec<Rc<GroupCard>> = store
                .groups
                .iter()
                .zip(&outputs)
                .map(|(g, outputs)| {
                    let card = GroupCard::new(g, outputs, actions.clone());
                    card.set_expanded(expanded.get(&g.id).copied().unwrap_or(false));
                    card
                })
                .collect();
            for card in &cards {
                self.groups_box.append(&card.root);
            }
            self.cards.replace(cards);
            self.cards_signature.replace(signature);
        }

        for ((group, card), outputs) in store
            .groups
            .iter()
            .zip(self.cards.borrow().iter())
            .zip(outputs)
        {
            let sink_name = group_sink_name(&group.id);
            let group_sink = snapshot.sink_by_name(&sink_name);
            card.update(
                group,
                &GroupStatus {
                    active: group_sink.is_some(),
                    busy: self.loading.borrow().contains(&group.id)
                        || self.unloading.borrow().contains(&group.id),
                    is_default: snapshot.default_sink.as_deref() == Some(sink_name.as_str()),
                    group_sink,
                    outputs,
                },
            );
        }

        self.empty_groups.set_visible(store.groups.is_empty());
        self.groups_box.set_visible(!store.groups.is_empty());
        // The empty state has its own button.
        self.groups_header.set_visible(!store.groups.is_empty());
        let can_group = snapshot.groupable_sinks().count() >= 2;
        self.new_group_action.set_enabled(can_group);
    }

    fn show_new_group_dialog(self: &Rc<Self>) {
        let sinks: Vec<Sink> = self.snapshot.borrow().groupable_sinks().cloned().collect();
        let weak = Rc::downgrade(self);
        NewGroupDialog::present(&self.win, &sinks, move |name, members| {
            let Some(this) = weak.upgrade() else { return };
            let group = Group::new(name, members);
            // Only one group can be the default output; prefer the new one.
            this.store.borrow_mut().groups.push(group);
            this.schedule_save();
            this.reconcile();
            this.refresh_groups_ui();
        });
    }

    // ----- Applications -----

    /// Lists the applications playing sound and the ones with a saved
    /// output, each with a menu to choose the output it plays on.
    fn refresh_apps_ui(self: &Rc<Self>) {
        if !Audio::CAN_ROUTE_APPS {
            return;
        }
        let snapshot = self.snapshot.borrow();
        let store = self.store.borrow();

        // One entry per application, even when it plays several streams.
        let mut apps: Vec<AppInfo> = store
            .app_rules
            .iter()
            .map(|rule| AppInfo {
                key: rule.app_key.clone(),
                name: rule.app_name.clone(),
                icon: rule.icon.clone(),
            })
            .collect();
        for stream in &snapshot.streams {
            if !apps.iter().any(|app| app.key == stream.app_key) {
                apps.push(AppInfo {
                    key: stream.app_key.clone(),
                    name: stream.app.clone(),
                    icon: stream.icon.clone(),
                });
            }
        }
        apps.sort_by_key(|app| app.name.to_lowercase());

        // Groups first, then the other outputs, then saved outputs that are
        // not connected.
        let mut targets: Vec<(Option<Member>, String)> = vec![(None, gettext("Default Output"))];
        let mut sinks: Vec<&Sink> = snapshot.sinks.iter().collect();
        sinks.sort_by_key(|s| (s.group_id().is_none(), s.description.to_lowercase()));
        for sink in sinks {
            let mut member = sink.to_member();
            if let Some(group) = sink.group_id().and_then(|id| store.group(id)) {
                member.label.clone_from(&group.name);
            }
            let label = member.label.clone();
            targets.push((Some(member), label));
        }
        for rule in &store.app_rules {
            let known = targets
                .iter()
                .any(|(t, _)| t.as_ref().is_some_and(|t| t.same_output(&rule.target)));
            if !known {
                let label = gettext_f("{} (not connected)", &[&rule.target.label]);
                targets.push((Some(rule.target.clone()), label));
            }
        }

        let signature: Vec<String> = apps
            .iter()
            .map(|app| format!("{}\u{1f}{}", app.key, app.name))
            .chain(targets.iter().map(|(_, label)| label.clone()))
            .collect();
        if *self.apps_signature.borrow() != signature {
            let labels: Vec<&str> = targets.iter().map(|(_, label)| label.as_str()).collect();
            let mut rows = self.app_rows.borrow_mut();
            for old in rows.drain(..) {
                self.apps_list.remove(&old.row);
            }
            for app in apps {
                rows.push(self.app_row(app, &labels));
            }
            self.app_targets
                .replace(targets.into_iter().map(|(target, _)| target).collect());
            self.apps_signature.replace(signature);
        }

        let targets = self.app_targets.borrow();
        for row in self.app_rows.borrow().iter() {
            let rule = store.app_rule(&row.app.key);
            let current = snapshot
                .streams
                .iter()
                .find(|s| s.app_key == row.app.key)
                .and_then(|s| s.sink.as_deref());
            let selected = match (rule, current) {
                (Some(rule), _) => targets
                    .iter()
                    .position(|t| t.as_ref().is_some_and(|t| t.same_output(&rule.target))),
                (None, Some(sink)) if snapshot.default_sink.as_deref() != Some(sink) => targets
                    .iter()
                    .position(|t| t.as_ref().is_some_and(|t| t.sink_name == sink)),
                _ => None,
            };
            row.row.block_signal(&row.handler);
            row.row.set_selected(selected.unwrap_or(0) as u32);
            row.row.unblock_signal(&row.handler);
            row.forget.set_visible(rule.is_some());
            row.row.set_subtitle(&if current.is_some() {
                String::new()
            } else {
                gettext("Not playing")
            });
        }
    }

    fn app_row(self: &Rc<Self>, app: AppInfo, labels: &[&str]) -> AppRow {
        let row = adw::ComboRow::builder()
            .title(&app.name)
            .use_markup(false)
            .model(&gtk::StringList::new(labels))
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(
            app.icon
                .as_deref()
                .unwrap_or("application-x-executable-symbolic"),
        ));
        let forget = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text(gettext("Forget the Output of This App"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        row.add_suffix(&forget);

        let weak = Rc::downgrade(self);
        let info = app.clone();
        let handler = row.connect_selected_notify(move |row| {
            if let Some(this) = weak.upgrade() {
                this.route_app(&info, row.selected() as usize);
            }
        });
        let weak = Rc::downgrade(self);
        let info = app.clone();
        forget.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.route_app(&info, 0);
            }
        });
        self.apps_list.append(&row);
        AppRow {
            app,
            row,
            handler,
            forget,
        }
    }

    /// Sends an application to the output of menu entry `index` from now
    /// on, or back to the default output for the first entry.
    fn route_app(self: &Rc<Self>, app: &AppInfo, index: usize) {
        let Some(target) = self.app_targets.borrow().get(index).cloned() else {
            return;
        };
        match target {
            Some(member) => {
                tracing::info!("sending {} to {}", app.name, member.label);
                self.store.borrow_mut().set_app_rule(AppRule {
                    app_key: app.key.clone(),
                    app_name: app.name.clone(),
                    icon: app.icon.clone(),
                    target: member,
                });
                self.apply_app_rules();
            }
            None => {
                tracing::info!("sending {} to the default output", app.name);
                self.store.borrow_mut().remove_app_rule(&app.key);
                // Moving a stream to the default output makes it follow the
                // default again.
                let snapshot = self.snapshot.borrow();
                if let Some(default) = &snapshot.default_sink {
                    for stream in snapshot.streams.iter().filter(|s| s.app_key == app.key) {
                        self.audio().move_stream(stream.id, default);
                    }
                }
            }
        }
        self.schedule_save();
        // This may run from a menu of the list, which must not be rebuilt
        // while it reports the change.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_apps_ui();
            }
        });
    }

    /// Moves the streams of applications with a saved output to it, when it
    /// is connected.
    fn apply_app_rules(&self) {
        let snapshot = self.snapshot.borrow();
        let store = self.store.borrow();
        let mut pending = HashSet::new();
        for stream in &snapshot.streams {
            let Some(sink) = store
                .app_rule(&stream.app_key)
                .and_then(|rule| snapshot.member_sink(&rule.target))
            else {
                continue;
            };
            if stream.sink.as_deref() == Some(sink.name.as_str()) {
                continue;
            }
            let key = (stream.id, sink.name.clone());
            // Ask once; the next snapshot shows whether it worked.
            if !self.rule_moves.borrow().contains(&key) {
                self.audio().move_stream(stream.id, &sink.name);
            }
            pending.insert(key);
        }
        self.rule_moves.replace(pending);
    }

    // ----- Preferences -----

    fn show_preferences(self: &Rc<Self>) {
        let mut names = vec![gettext("Follow System")];
        names.extend(LANGUAGES.iter().map(|(_, name)| (*name).to_owned()));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let current = self.store.borrow().language.clone();
        let selected = LANGUAGES
            .iter()
            .position(|(code, _)| current.as_deref() == Some(*code))
            .map_or(0, |i| i + 1);

        let language = adw::ComboRow::builder()
            .title(gettext("Language"))
            .subtitle(gettext("Takes effect when Bluesync restarts"))
            .model(&gtk::StringList::new(&names))
            .selected(selected as u32)
            .build();
        let weak = Rc::downgrade(self);
        language.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let code = (row.selected() as usize)
                .checked_sub(1)
                .and_then(|i| LANGUAGES.get(i))
                .map(|(code, _)| (*code).to_owned());
            this.store.borrow_mut().language = code;
            if let Some(id) = this.save_source.take() {
                id.remove();
            }
            this.store.borrow().save();
            let toast = adw::Toast::builder()
                .title(gettext("Restart Bluesync to change the language"))
                .button_label(gettext("_Restart"))
                .action_name("app.restart")
                .build();
            this.toasts.add_toast(toast);
        });

        let group = adw::PreferencesGroup::new();
        group.add(&language);

        let erase = adw::ButtonRow::builder()
            .title(gettext("Erase All Data…"))
            .css_classes(["destructive-action"])
            .build();
        let uninstall = adw::ButtonRow::builder()
            .title(gettext("Uninstall Bluesync…"))
            .css_classes(["destructive-action"])
            .build();
        let reset = adw::PreferencesGroup::builder()
            .title(gettext("Reset"))
            .description(gettext(
                "Stops and deletes your groups, the outputs chosen for apps and all settings",
            ))
            .build();
        reset.add(&erase);
        reset.add(&uninstall);

        let page = adw::PreferencesPage::new();
        page.add(&group);
        page.add(&reset);
        let dialog = adw::PreferencesDialog::new();
        dialog.add(&page);

        let weak = Rc::downgrade(self);
        let prefs = dialog.downgrade();
        erase.connect_activated(move |_| {
            if let (Some(this), Some(prefs)) = (weak.upgrade(), prefs.upgrade()) {
                this.confirm_erase(&prefs);
            }
        });
        let weak = Rc::downgrade(self);
        let prefs = dialog.downgrade();
        uninstall.connect_activated(move |_| {
            if let (Some(this), Some(prefs)) = (weak.upgrade(), prefs.upgrade()) {
                this.confirm_uninstall(&prefs);
            }
        });
        dialog.present(Some(&self.win));
    }

    // ----- Erasing data and uninstalling -----

    fn confirm_erase(self: &Rc<Self>, prefs: &adw::PreferencesDialog) {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Erase All Data?"))
            .body(gettext(
                "Your groups stop and are deleted, with the outputs chosen for apps and all settings. Bluesync then starts again from scratch.",
            ))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("erase", &gettext("_Erase")),
        ]);
        dialog.set_response_appearance("erase", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(self);
        let prefs_weak = prefs.downgrade();
        dialog.connect_response(Some("erase"), move |_, _| {
            let Some(this) = weak.upgrade() else { return };
            if let Some(prefs) = prefs_weak.upgrade() {
                prefs.close();
            }
            this.erase_data(|this| {
                if let Some(app) = this.win.application() {
                    app.activate_action("restart", None);
                }
            });
        });
        dialog.present(Some(prefs));
    }

    fn confirm_uninstall(self: &Rc<Self>, prefs: &adw::PreferencesDialog) {
        let kind = uninstall::install_kind();
        tracing::info!("installed as {kind:?}");
        let body = match kind {
            InstallKind::Flatpak => gettext(
                "Your groups stop and are deleted, with the outputs chosen for apps and all settings. Your software center then opens to remove the app.",
            ),
            InstallKind::System => gettext(
                "Your groups stop and are deleted, with the outputs chosen for apps and all settings. The app itself must then be removed with your package manager.",
            ),
            InstallKind::AppImage(_) | InstallKind::MacApp(_) => gettext(
                "Your groups stop and are deleted, with the outputs chosen for apps and all settings, and Bluesync moves to the trash.",
            ),
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Uninstall Bluesync?"))
            .body(body)
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("uninstall", &gettext("_Uninstall")),
        ]);
        dialog.set_response_appearance("uninstall", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(self);
        let prefs_weak = prefs.downgrade();
        dialog.connect_response(Some("uninstall"), move |_, _| {
            let Some(this) = weak.upgrade() else { return };
            if let Some(prefs) = prefs_weak.upgrade() {
                prefs.close();
            }
            let kind = kind.clone();
            this.erase_data(move |this| this.finish_uninstall(&kind));
        });
        dialog.present(Some(prefs));
    }

    /// Stops the groups, resets the speaker delays, sends apps back to the
    /// default output and deletes every file Bluesync saved. Calls `then`
    /// once the sound server removed the groups.
    fn erase_data(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        tracing::info!("erasing all data");
        self.erased.set(true);
        if let Some(id) = self.save_source.take() {
            id.remove();
        }
        let old = self.store.replace(Store::default());
        {
            let snapshot = self.snapshot.borrow();
            if let Some(default) = &snapshot.default_sink {
                for stream in &snapshot.streams {
                    if old.app_rule(&stream.app_key).is_some() {
                        self.audio().move_stream(stream.id, default);
                    }
                }
            }
            self.audio().clear_delays(&snapshot, &old.groups);
            for sink in snapshot.sinks.iter().filter(|s| s.group_id().is_some()) {
                self.audio().unload_group(sink);
            }
        }
        uninstall::erase_files();
        self.refresh_groups_ui();
        self.refresh_apps_ui();

        // Leave the sound server time to apply all that before going on.
        let started = Instant::now();
        let then = RefCell::new(Some(then));
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let groups_left = this
                .snapshot
                .borrow()
                .sinks
                .iter()
                .any(|s| s.group_id().is_some());
            if groups_left && started.elapsed() < Duration::from_secs(3) {
                return glib::ControlFlow::Continue;
            }
            if let Some(then) = then.borrow_mut().take() {
                then(&this);
            }
            glib::ControlFlow::Break
        });
    }

    fn finish_uninstall(self: &Rc<Self>, kind: &InstallKind) {
        match kind {
            InstallKind::AppImage(path) | InstallKind::MacApp(path) => {
                match uninstall::remove_app(kind) {
                    Ok(()) => self.quit(),
                    Err(err) => self.uninstall_notice(
                        &gettext("Could Not Remove Bluesync"),
                        &gettext_f(
                            "Your data is deleted, but the app could not be moved to the trash ({}). Delete this file yourself:",
                            &[&err],
                        ),
                        &path.display().to_string(),
                    ),
                }
            }
            InstallKind::Flatpak => {
                let uri = format!("appstream://{}", crate::config::APP_ID);
                gtk::UriLauncher::new(&uri).launch(
                    Some(&self.win),
                    gio::Cancellable::NONE,
                    move |result| {
                        if let Err(err) = result {
                            tracing::warn!("could not open {uri}: {err}");
                        }
                    },
                );
                self.uninstall_notice(
                    &gettext("Finish in Your Software Center"),
                    &gettext(
                        "Your data is deleted. A Flatpak app cannot remove itself: click Uninstall on its page in your software center, or run this command:",
                    ),
                    &format!("flatpak uninstall {}", crate::config::APP_ID),
                );
            }
            InstallKind::System => self.uninstall_notice(
                &gettext("Remove Bluesync With Your Package Manager"),
                &gettext(
                    "Your data is deleted. Bluesync was installed for the whole system, so remove its package with your package manager. If you built it yourself, run this in the source folder:",
                ),
                "sudo ninja -C _build uninstall",
            ),
        }
    }

    /// Explains the last step of uninstalling, with something to copy, then
    /// quits.
    fn uninstall_notice(self: &Rc<Self>, heading: &str, body: &str, copy: &str) {
        let text = gtk::Label::builder()
            .label(copy)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .hexpand(true)
            .xalign(0.0)
            .css_classes(["monospace"])
            .build();
        let copy_button = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(gettext("Copy"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let value = copy.to_owned();
        copy_button.connect_clicked(move |button| button.clipboard().set_text(&value));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&text);
        row.append(&copy_button);

        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(body)
            .extra_child(&row)
            .close_response("close")
            .default_response("close")
            .build();
        dialog.add_response("close", &gettext("_Close"));
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.quit();
            }
        });
        dialog.present(Some(&self.win));
    }

    fn quit(&self) {
        if let Some(app) = self.win.application() {
            app.activate_action("quit", None);
        }
    }

    // ----- Bluetooth -----

    fn start_bluetooth(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let bt = match Bluetooth::connect().await {
                Ok(bt) => bt,
                Err(err) => {
                    if let Some(this) = weak.upgrade() {
                        this.on_bt_event(BtEvent::Unavailable(err.to_string()));
                    }
                    return;
                }
            };
            let (sender, receiver) = async_channel::unbounded();
            let watcher = bt.clone();
            glib::spawn_future_local(async move { watcher.watch(sender).await });
            match weak.upgrade() {
                Some(this) => this.bluetooth.replace(Some(bt)),
                None => return,
            };
            while let Ok(event) = receiver.recv().await {
                let Some(this) = weak.upgrade() else { break };
                this.on_bt_event(event);
            }
        });
    }

    fn on_bt_event(self: &Rc<Self>, event: BtEvent) {
        match event {
            BtEvent::Unavailable(_) => {
                self.bluetooth_state.set(Some(false));
                self.adapter.replace(None);
            }
            BtEvent::Adapter(adapter) => {
                self.bluetooth_state.set(Some(true));
                self.adapter.replace(adapter);
            }
            BtEvent::Device(device) => {
                self.update_device_row(&device);
                self.devices
                    .borrow_mut()
                    .insert(device.path.clone(), device);
            }
            BtEvent::DeviceRemoved(path) => {
                self.devices.borrow_mut().remove(&path);
                if let Some(row) = self.device_rows.borrow_mut().remove(&path) {
                    if let Some(list) = row.row.parent().and_downcast::<gtk::ListBox>() {
                        list.remove(&row.row);
                    }
                }
            }
        }
        self.update_scan_ui();
        self.update_banner();
    }

    fn update_device_row(self: &Rc<Self>, device: &Device) {
        let visible = device.is_audio && (device.paired || device.has_name);
        let mut rows = self.device_rows.borrow_mut();
        if !visible {
            if let Some(row) = rows.remove(&device.path) {
                if let Some(list) = row.row.parent().and_downcast::<gtk::ListBox>() {
                    list.remove(&row.row);
                }
            }
            return;
        }

        let target = if device.paired {
            &self.speakers_list
        } else {
            &self.nearby_list
        };
        let busy = self.busy_devices.borrow().contains(&device.path);
        let row = rows.entry(device.path.clone()).or_insert_with(|| {
            let weak = Rc::downgrade(self);
            DeviceRow::new(device, move |device| {
                if let Some(this) = weak.upgrade() {
                    this.on_device_action(device);
                }
            })
        });
        row.update(device, busy);
        let parent = row.row.parent().and_downcast::<gtk::ListBox>();
        if parent.as_ref() != Some(target) {
            if let Some(parent) = parent {
                parent.remove(&row.row);
            }
            target.append(&row.row);
        }
        target.invalidate_sort();
    }

    fn set_device_busy(self: &Rc<Self>, path: &str, busy: bool) {
        if busy {
            self.busy_devices.borrow_mut().insert(path.to_owned());
        } else {
            self.busy_devices.borrow_mut().remove(path);
        }
        let device = self.devices.borrow().get(path).cloned();
        if let Some(device) = device {
            self.update_device_row(&device);
        }
    }

    fn on_device_action(self: &Rc<Self>, device: &Device) {
        let Some(bt) = self.bluetooth.borrow().clone() else {
            return;
        };
        // Scanning makes pairing and connecting less reliable.
        if !device.connected && self.scan_timeout.borrow().is_some() {
            self.stop_scan();
        }
        self.set_device_busy(&device.path, true);
        let weak = Rc::downgrade(self);
        let device = device.clone();
        glib::spawn_future_local(async move {
            let result = if device.connected {
                bt.disconnect(&device).await
            } else {
                bt.pair_and_connect(&device).await
            };
            let Some(this) = weak.upgrade() else { return };
            this.set_device_busy(&device.path, false);
            if let Err(err) = result {
                this.toast(&format!("{}: {err}", device.name));
            }
        });
    }

    fn forget_device(self: &Rc<Self>, path: &str) {
        let (Some(bt), Some(device)) = (
            self.bluetooth.borrow().clone(),
            self.devices.borrow().get(path).cloned(),
        ) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(err) = bt.forget(&device).await {
                if let Some(this) = weak.upgrade() {
                    this.toast(&format!("{}: {err}", device.name));
                }
            }
        });
    }

    fn update_scan_ui(&self) {
        let adapter = self.adapter.borrow();
        let powered = adapter.as_ref().is_some_and(|a| a.powered);
        let discovering = adapter.as_ref().is_some_and(|a| a.discovering);
        self.scan_action
            .set_enabled(powered && Bluetooth::CAN_DISCOVER);
        self.scan_stack
            .set_visible_child_name(if discovering { "scanning" } else { "idle" });
        self.scan_button.set_tooltip_text(Some(&if discovering {
            gettext("Stop Searching")
        } else {
            gettext("Search for Devices")
        }));
        self.nearby_spinner.set_visible(discovering);
        let has_nearby = self
            .nearby_list
            .first_child()
            .is_some_and(|c| c.is::<gtk::ListBoxRow>());
        self.nearby_group.set_visible(discovering || has_nearby);
    }

    fn toggle_scan(self: &Rc<Self>) {
        let discovering = self
            .adapter
            .borrow()
            .as_ref()
            .is_some_and(|a| a.discovering);
        if discovering {
            self.stop_scan();
        } else {
            self.start_scan();
        }
    }

    fn start_scan(self: &Rc<Self>) {
        let (Some(bt), Some(adapter)) = (
            self.bluetooth.borrow().clone(),
            self.adapter.borrow().clone(),
        ) else {
            return;
        };
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SCAN_DURATION, move || {
            if let Some(this) = weak.upgrade() {
                this.scan_timeout.take();
                this.stop_scan();
            }
        });
        if let Some(old) = self.scan_timeout.replace(Some(id)) {
            old.remove();
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(err) = bt.start_discovery(&adapter.path).await {
                if let Some(this) = weak.upgrade() {
                    this.toast(&gettext_f("Could not search for devices: {}", &[&err]));
                }
            }
        });
    }

    fn stop_scan(&self) {
        if let Some(id) = self.scan_timeout.take() {
            id.remove();
        }
        let (Some(bt), Some(adapter)) = (
            self.bluetooth.borrow().clone(),
            self.adapter.borrow().clone(),
        ) else {
            return;
        };
        glib::spawn_future_local(async move {
            // Fails harmlessly when another application started the scan.
            let _ = bt.stop_discovery(&adapter.path).await;
        });
    }
}

impl GroupActions for Window {
    fn set_group_enabled(self: Rc<Self>, id: &str, enabled: bool) {
        let this = self;
        if let Some(group) = this.store.borrow_mut().group_mut(id) {
            group.enabled = enabled;
        }
        this.schedule_save();
        this.reconcile();
        this.refresh_groups_ui();
    }

    fn set_group_volume(self: Rc<Self>, id: &str, value: f64) {
        let snapshot = self.snapshot.borrow();
        if let Some(sink) = snapshot.sink_by_name(&group_sink_name(id)) {
            self.audio().set_sink_volume(sink, value);
        }
    }

    fn set_output_selected(self: Rc<Self>, id: &str, member: Member, selected: bool) {
        let this = self;
        {
            let snapshot = this.snapshot.borrow();
            let mut store = this.store.borrow_mut();
            let Some(group) = store.group_mut(id) else {
                return;
            };
            let same = |m: &Member| {
                m.sink_name == member.sink_name
                    || matches!((&m.address, &member.address), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
                    || snapshot.member_sink(m).is_some_and(|sink| sink.is(&member))
            };
            if selected {
                if !group.members.iter().any(same) {
                    group.members.push(member);
                }
            } else if group.members.len() > 1 {
                group.members.retain(|m| !same(m));
            }
        }
        this.schedule_save();
        this.reconcile();
        this.refresh_groups_ui();
    }

    fn set_output_volume(self: Rc<Self>, sink_name: &str, value: f64) {
        if let Some(sink) = self.snapshot.borrow().sink_by_name(sink_name) {
            self.audio().set_sink_volume(sink, value);
        }
    }

    fn set_member_delay(self: Rc<Self>, id: &str, member: usize, delay_ms: u32) {
        let this = self;
        if let Some(m) = this
            .store
            .borrow_mut()
            .group_mut(id)
            .and_then(|g| g.members.get_mut(member))
        {
            m.delay_ms = delay_ms;
        }
        this.schedule_save();
        this.reconcile();
    }

    fn set_make_default(self: Rc<Self>, id: &str, value: bool) {
        let this = self;
        if let Some(group) = this.store.borrow_mut().group_mut(id) {
            group.make_default = value;
        }
        this.schedule_save();
        let sink_name = group_sink_name(id);
        if value && this.snapshot.borrow().sink_by_name(&sink_name).is_some() {
            this.audio().set_default_sink(&sink_name);
        }
    }

    fn use_as_output(self: Rc<Self>, id: &str) {
        self.audio().set_default_sink(&group_sink_name(id));
    }

    fn set_auto_activate(self: Rc<Self>, id: &str, value: bool) {
        let this = self;
        if let Some(group) = this.store.borrow_mut().group_mut(id) {
            group.auto_activate = value;
        }
        this.schedule_save();
    }

    fn rename_group(self: Rc<Self>, id: &str, name: String) {
        let this = self;
        if let Some(group) = this.store.borrow_mut().group_mut(id) {
            if group.name == name {
                return;
            }
            group.name = name;
        }
        this.schedule_save();
        // The name is part of the output; restart a running group to apply it.
        let sink = this
            .snapshot
            .borrow()
            .sink_by_name(&group_sink_name(id))
            .cloned();
        if let Some(sink) = sink {
            this.restart_group(id, &sink);
        }
        this.refresh_groups_ui();
    }

    fn delete_group(self: Rc<Self>, id: &str) {
        let this = self;
        let Some(name) = this.store.borrow().group(id).map(|g| g.name.clone()) else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext_f("Delete “{}”?", &[&name]))
            .body(gettext(
                "Its outputs stay available and can be used in other groups.",
            ))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("delete", &gettext("_Delete")),
        ]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(&this);
        let id = id.to_owned();
        dialog.connect_response(Some("delete"), move |_, _| {
            let Some(this) = weak.upgrade() else { return };
            this.store.borrow_mut().groups.retain(|g| g.id != id);
            this.schedule_save();
            let sink = this
                .snapshot
                .borrow()
                .sink_by_name(&group_sink_name(&id))
                .cloned();
            if let Some(sink) = sink {
                this.audio().unload_group(&sink);
            }
            this.refresh_groups_ui();
        });
        dialog.present(Some(&this.win));
    }
}

/// Names of the outputs a group plays on, as passed to the sound server.
/// Members that are not connected keep their last known name.
fn member_sink_names(group: &Group, snapshot: &Snapshot) -> Vec<String> {
    group
        .members
        .iter()
        .map(|m| {
            snapshot
                .member_sink(m)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| m.sink_name.clone())
        })
        .collect()
}

/// The members of a group, then the other outputs that could join it.
fn group_outputs<'a>(group: &Group, snapshot: &'a Snapshot) -> Vec<GroupOutput<'a>> {
    let mut outputs: Vec<GroupOutput<'a>> = group
        .members
        .iter()
        .map(|m| GroupOutput {
            member: m.clone(),
            selected: true,
            sink: snapshot.member_sink(m),
        })
        .collect();
    let mut others: Vec<&Sink> = snapshot
        .groupable_sinks()
        .filter(|sink| {
            !outputs
                .iter()
                .any(|o| o.sink.is_some_and(|s| s.name == sink.name) || sink.is(&o.member))
        })
        .collect();
    others.sort_by_key(|s| (!s.is_bluetooth(), s.description.to_lowercase()));
    outputs.extend(others.into_iter().map(|sink| GroupOutput {
        member: sink.to_member(),
        selected: false,
        sink: Some(sink),
    }));
    outputs
}

/// Opens the system's Bluetooth settings, where new devices are paired on
/// platforms where Bluesync cannot pair them itself.
fn bluetooth_settings_button(uri: &'static str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("bluetooth-symbolic")
        .tooltip_text(gettext("Bluetooth Settings"))
        .build();
    button.connect_clicked(move |button| {
        let window = button.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(uri).launch(window.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Err(err) = result {
                tracing::warn!("could not open {uri}: {err}");
            }
        });
    });
    button
}

fn device_list(placeholder: &str) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.set_placeholder(Some(
        &gtk::Label::builder()
            .label(placeholder)
            .wrap(true)
            .margin_top(18)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["dim-label"])
            .build(),
    ));
    list.set_sort_func(|a, b| sort_key(a).cmp(&sort_key(b)).into());
    list
}

fn sort_key(row: &gtk::ListBoxRow) -> (bool, String) {
    let title = row
        .downcast_ref::<adw::PreferencesRow>()
        .map(|r| r.title().to_lowercase())
        .unwrap_or_default();
    (!row.has_css_class(device_row::CONNECTED_CLASS), title)
}
