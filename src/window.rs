// SPDX-License-Identifier: Apache-2.0
//! Main window and the logic that keeps groups, devices and the sound server
//! in step.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::audio::{Audio, AudioEvent, GROUP_SINK_PREFIX, Sink, Snapshot};
use crate::bluetooth::{Adapter, Bluetooth, BtEvent, Device};
use crate::i18n::gettext_f;
use crate::store::{Group, Member, Store};
use crate::widgets::group_card::{GroupActions, GroupStatus};
use crate::widgets::{DeviceRow, GroupCard, NewGroupDialog, device_row};

/// How long a scan runs before it stops by itself. Scanning reduces the
/// bandwidth available to audio, so it should not run forever.
const SCAN_DURATION: Duration = Duration::from_secs(30);
/// Time allowed for a freshly loaded group to show up in the sink list.
const LOAD_GRACE: Duration = Duration::from_secs(3);
const SAVE_DELAY: Duration = Duration::from_millis(500);

type PortKey = (String, String);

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
    empty_groups: adw::StatusPage,
    new_group_button: gtk::Button,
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
    cards: RefCell<Vec<Rc<GroupCard>>>,
    cards_signature: RefCell<Vec<String>>,
    loading: RefCell<HashSet<String>>,
    unloading: RefCell<HashSet<String>>,
    requested_offsets: RefCell<HashMap<PortKey, i64>>,
    managed_ports: RefCell<HashSet<PortKey>>,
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
            .build();

        let menu = gio::Menu::new();
        menu.append(Some(&gettext("_About Bluesync")), Some("app.about"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text(gettext("Main Menu"))
            .build();

        let header = adw::HeaderBar::new();
        header.pack_start(&scan_button);
        header.pack_end(&menu_button);

        let banner = adw::Banner::new("");

        // Groups.
        let groups_box = gtk::Box::new(gtk::Orientation::Vertical, 24);
        let empty_groups = adw::StatusPage::builder()
            .icon_name("audio-speakers-symbolic")
            .title(gettext("Play on Several Speakers"))
            .description(gettext(
                "Connect two or more speakers, then create a group to play your audio on all of them at once.",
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

        // Paired speakers.
        let speakers_list =
            device_list(&gettext("No speakers yet. Search for devices to add one."));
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
        let speakers_group = adw::PreferencesGroup::builder()
            .title(gettext("Speakers"))
            .header_suffix(&new_group_button)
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
        content.append(&groups_box);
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
        let forget_action = gio::SimpleAction::new("forget-device", Some(glib::VariantTy::STRING));
        scan_action.set_enabled(false);
        new_group_action.set_enabled(false);
        win.add_action(&scan_action);
        win.add_action(&new_group_action);
        win.add_action(&forget_action);

        let this = Rc::new(Self {
            win,
            toasts,
            banner,
            banner_kind: Cell::new(BannerKind::None),
            scan_button,
            scan_stack,
            groups_box,
            empty_groups,
            new_group_button,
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
            cards: RefCell::default(),
            cards_signature: RefCell::default(),
            loading: RefCell::default(),
            unloading: RefCell::default(),
            requested_offsets: RefCell::default(),
            managed_ports: RefCell::default(),
        });

        this.connect_signals(&forget_action);
        this.start_audio();
        this.start_bluetooth();
        this.refresh_groups_ui();
        this
    }

    pub fn present(&self) {
        self.win.present();
    }

    fn connect_signals(self: &Rc<Self>, forget_action: &gio::SimpleAction) {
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
                this.store.borrow().save();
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
                Some(gettext("_Turn On")),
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
                self.requested_offsets.borrow_mut().clear();
                self.update_banner();
            }
            AudioEvent::Updated(snapshot) => {
                self.snapshot.replace(snapshot);
                if !self.restored.replace(true) {
                    self.restore_on_launch();
                }
                self.reconcile();
                self.refresh_groups_ui();
            }
        }
    }

    /// Adopts groups still running from an earlier session and starts the
    /// ones marked to start automatically.
    fn restore_on_launch(self: &Rc<Self>) {
        let snapshot = self.snapshot.borrow();
        {
            let mut store = self.store.borrow_mut();
            for group in &mut store.groups {
                let running = snapshot.sink_by_name(&group_sink_name(&group.id)).is_some();
                group.enabled = running || group.auto_activate;
            }
        }
        // Remove leftovers of groups that no longer exist.
        let store = self.store.borrow();
        for sink in &snapshot.sinks {
            if let Some(id) = sink.group_id() {
                if store.group(id).is_none() {
                    if let Some(module) = sink.owner_module {
                        tracing::info!("removing stale output {}", sink.name);
                        self.audio().unload_module(module);
                    }
                }
            }
        }
    }

    /// Finds the current sink of a group member.
    fn member_sink<'a>(snapshot: &'a Snapshot, member: &Member) -> Option<&'a Sink> {
        member
            .address
            .as_deref()
            .and_then(|address| snapshot.sink_by_address(address))
            .or_else(|| snapshot.sink_by_name(&member.sink_name))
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
                .any(|m| Self::member_sink(&snapshot, m).is_some());
            match sink {
                None if group.enabled
                    && any_member
                    && !self.loading.borrow().contains(&group.id) =>
                {
                    self.start_group(group, &snapshot);
                }
                Some(sink) if !group.enabled && !self.unloading.borrow().contains(&group.id) => {
                    if let Some(module) = sink.owner_module {
                        self.unloading.borrow_mut().insert(group.id.clone());
                        self.audio().unload_module(module);
                    }
                }
                _ => {}
            }
        }
        self.sync_latency_offsets(&snapshot, &groups);
    }

    fn start_group(self: &Rc<Self>, group: &Group, snapshot: &Snapshot) {
        let sinks: Vec<String> = group
            .members
            .iter()
            .map(|m| {
                Self::member_sink(snapshot, m)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| m.sink_name.clone())
            })
            .collect();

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

    /// Applies the per-speaker delays of running groups and clears them on
    /// speakers that no longer need one.
    fn sync_latency_offsets(&self, snapshot: &Snapshot, groups: &[Group]) {
        let mut desired: HashMap<PortKey, i64> = self
            .managed_ports
            .borrow()
            .iter()
            .map(|key| (key.clone(), 0))
            .collect();
        for group in groups {
            let running = snapshot.sink_by_name(&group_sink_name(&group.id)).is_some();
            for (member, offset) in group.members.iter().zip(group.latency_offsets_usec()) {
                let Some(key) = Self::member_sink(snapshot, member)
                    .and_then(|sink| snapshot.port_for_sink(sink))
                else {
                    continue;
                };
                let entry = desired.entry(key).or_insert(0);
                if running {
                    *entry = (*entry).max(offset);
                }
            }
        }

        let mut requested = self.requested_offsets.borrow_mut();
        for (key, want) in desired {
            let current = snapshot
                .cards
                .values()
                .find(|c| c.name == key.0)
                .and_then(|c| c.output_ports.iter().find(|p| p.name == key.1))
                .map(|p| p.latency_offset_usec);
            let Some(current) = current else { continue };
            if current == want {
                requested.remove(&key);
                continue;
            }
            // Do not insist if the server keeps refusing a value.
            if requested.get(&key) == Some(&want) {
                continue;
            }
            tracing::debug!("latency offset {}:{} {current} -> {want} µs", key.0, key.1);
            self.audio().set_port_latency_offset(&key.0, &key.1, want);
            if want != 0 {
                self.managed_ports.borrow_mut().insert(key.clone());
            }
            requested.insert(key, want);
        }
    }

    fn refresh_groups_ui(self: &Rc<Self>) {
        let store = self.store.borrow();
        let snapshot = self.snapshot.borrow();

        let signature: Vec<String> = store
            .groups
            .iter()
            .map(|g| {
                let members: Vec<&str> = g.members.iter().map(|m| m.label.as_str()).collect();
                format!("{}\u{1f}{}", g.id, members.join("\u{1f}"))
            })
            .collect();
        if *self.cards_signature.borrow() != signature {
            while let Some(child) = self.groups_box.first_child() {
                self.groups_box.remove(&child);
            }
            let actions: Rc<dyn GroupActions> = self.clone();
            let actions: Weak<dyn GroupActions> = Rc::downgrade(&actions);
            let cards: Vec<Rc<GroupCard>> = store
                .groups
                .iter()
                .map(|g| GroupCard::new(g, actions.clone()))
                .collect();
            for card in &cards {
                self.groups_box.append(&card.root);
            }
            self.cards.replace(cards);
            self.cards_signature.replace(signature);
        }

        for (group, card) in store.groups.iter().zip(self.cards.borrow().iter()) {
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
                    member_sinks: group
                        .members
                        .iter()
                        .map(|m| Self::member_sink(&snapshot, m))
                        .collect(),
                },
            );
        }

        self.empty_groups.set_visible(store.groups.is_empty());
        self.groups_box.set_visible(!store.groups.is_empty());
        // The empty state has its own button.
        self.new_group_button.set_visible(!store.groups.is_empty());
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
        self.scan_action.set_enabled(powered);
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

    fn set_member_volume(self: Rc<Self>, id: &str, member: usize, value: f64) {
        let store = self.store.borrow();
        let snapshot = self.snapshot.borrow();
        let sink = store
            .group(id)
            .and_then(|g| g.members.get(member))
            .and_then(|m| Self::member_sink(&snapshot, m));
        if let Some(sink) = sink {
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
        let module = this
            .snapshot
            .borrow()
            .sink_by_name(&group_sink_name(id))
            .and_then(|s| s.owner_module);
        if let Some(module) = module {
            this.unloading.borrow_mut().insert(id.to_owned());
            this.audio().unload_module(module);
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
                "The speakers stay paired and can be used in other groups.",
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
            let module = this
                .snapshot
                .borrow()
                .sink_by_name(&group_sink_name(&id))
                .and_then(|s| s.owner_module);
            if let Some(module) = module {
                this.audio().unload_module(module);
            }
            this.refresh_groups_ui();
        });
        dialog.present(Some(&this.win));
    }
}

fn group_sink_name(id: &str) -> String {
    format!("{GROUP_SINK_PREFIX}{id}")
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
