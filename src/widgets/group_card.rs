// SPDX-License-Identifier: Apache-2.0
//! A speaker group: on/off switch, volumes and advanced options.

use std::rc::{Rc, Weak};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;

use crate::audio::Sink;
use crate::i18n::ngettext_f;
use crate::store::{Group, MAX_DELAY_MS};

/// Operations a group card asks its owner to perform.
pub trait GroupActions {
    fn set_group_enabled(self: Rc<Self>, id: &str, enabled: bool);
    fn set_group_volume(self: Rc<Self>, id: &str, value: f64);
    fn set_member_volume(self: Rc<Self>, id: &str, member: usize, value: f64);
    fn set_member_delay(self: Rc<Self>, id: &str, member: usize, delay_ms: u32);
    fn set_make_default(self: Rc<Self>, id: &str, value: bool);
    fn set_auto_activate(self: Rc<Self>, id: &str, value: bool);
    fn rename_group(self: Rc<Self>, id: &str, name: String);
    fn delete_group(self: Rc<Self>, id: &str);
}

/// Live state of a group, computed from the sound server.
pub struct GroupStatus<'a> {
    pub active: bool,
    pub busy: bool,
    pub is_default: bool,
    pub group_sink: Option<&'a Sink>,
    pub member_sinks: Vec<Option<&'a Sink>>,
}

struct VolumeRow {
    row: adw::ActionRow,
    scale: gtk::Scale,
    handler: glib::SignalHandlerId,
}

pub struct GroupCard {
    pub root: adw::PreferencesGroup,
    switch: gtk::Switch,
    switch_handler: glib::SignalHandlerId,
    master: VolumeRow,
    members: Vec<VolumeRow>,
}

impl GroupCard {
    pub fn new(group: &Group, actions: Weak<dyn GroupActions>) -> Rc<Self> {
        let id = group.id.clone();
        let root = adw::PreferencesGroup::builder().title(&group.name).build();

        let switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .active(group.enabled)
            .tooltip_text(gettext("Play on this group"))
            .build();
        let switch_handler =
            switch.connect_active_notify(with_actions(&actions, &id, |a, id, s: &gtk::Switch| {
                a.set_group_enabled(id, s.is_active());
            }));
        root.set_header_suffix(Some(&switch));

        let master = volume_row(
            &gettext("Volume"),
            "audio-volume-high-symbolic",
            with_actions(&actions, &id, |a, id, s: &gtk::Scale| {
                a.set_group_volume(id, s.value());
            }),
        );
        root.add(&master.row);

        let mut members = Vec::with_capacity(group.members.len());
        for (index, member) in group.members.iter().enumerate() {
            let row = volume_row(
                &member.label,
                "audio-speakers-symbolic",
                with_actions(&actions, &id, move |a, id, s: &gtk::Scale| {
                    a.set_member_volume(id, index, s.value());
                }),
            );
            root.add(&row.row);
            members.push(row);
        }

        root.add(&advanced_options(group, &actions));

        Rc::new(Self {
            root,
            switch,
            switch_handler,
            master,
            members,
        })
    }

    pub fn update(&self, group: &Group, status: &GroupStatus<'_>) {
        self.root.set_title(&group.name);

        self.switch.block_signal(&self.switch_handler);
        self.switch.set_active(group.enabled);
        self.switch.unblock_signal(&self.switch_handler);
        self.switch.set_sensitive(!status.busy);

        let present = status.member_sinks.iter().flatten().count() as u32;
        let description = if status.busy {
            gettext("Starting…")
        } else if status.active {
            let text = ngettext_f(
                "Playing on {} speaker",
                "Playing on {} speakers",
                present,
                &[&present.to_string()],
            );
            if status.is_default {
                text
            } else {
                format!("{text} · {}", gettext("Not the default output"))
            }
        } else if group.enabled && present == 0 {
            gettext("Waiting for the speakers to connect")
        } else {
            gettext("Off")
        };
        self.root.set_description(Some(&description));

        set_volume(
            &self.master,
            status.active.then_some(status.group_sink).flatten(),
        );
        for (row, sink) in self.members.iter().zip(&status.member_sinks) {
            set_volume(row, *sink);
            let subtitle = match sink {
                Some(sink) => sink
                    .codec
                    .as_deref()
                    .map(|codec| format!("{} · {codec}", gettext("Connected")))
                    .unwrap_or_else(|| gettext("Connected")),
                None => gettext("Not connected"),
            };
            row.row.set_subtitle(&subtitle);
        }
    }
}

fn with_actions<W: 'static>(
    actions: &Weak<dyn GroupActions>,
    id: &str,
    f: impl Fn(Rc<dyn GroupActions>, &str, &W) + 'static,
) -> impl Fn(&W) + 'static {
    let actions = actions.clone();
    let id = id.to_owned();
    move |widget| {
        if let Some(actions) = actions.upgrade() {
            f(actions, &id, widget);
        }
    }
}

fn volume_row(title: &str, icon: &str, on_change: impl Fn(&gtk::Scale) + 'static) -> VolumeRow {
    let scale = gtk::Scale::builder()
        .orientation(gtk::Orientation::Horizontal)
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 1.0, 0.02, 0.1, 0.0))
        .draw_value(false)
        .width_request(180)
        .valign(gtk::Align::Center)
        .build();
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let handler = scale.connect_value_changed(on_change);
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row.add_suffix(&scale);
    VolumeRow {
        row,
        scale,
        handler,
    }
}

fn set_volume(row: &VolumeRow, sink: Option<&Sink>) {
    row.row.set_sensitive(sink.is_some());
    let Some(sink) = sink else { return };
    let value = sink.volume_fraction().min(1.0);
    // Ignore echoes of the change the user is making right now.
    if (row.scale.value() - value).abs() > 0.005 {
        row.scale.block_signal(&row.handler);
        row.scale.set_value(value);
        row.scale.unblock_signal(&row.handler);
    }
}

/// Settings most people never need, collapsed by default.
fn advanced_options(group: &Group, actions: &Weak<dyn GroupActions>) -> adw::ExpanderRow {
    let id = &group.id;
    let expander = adw::ExpanderRow::builder()
        .title(gettext("Advanced Options"))
        .subtitle(gettext("Speaker delay and behavior"))
        .build();
    expander.add_prefix(&gtk::Image::from_icon_name("preferences-other-symbolic"));

    for (index, member) in group.members.iter().enumerate() {
        let row = adw::SpinRow::with_range(0.0, f64::from(MAX_DELAY_MS), 10.0);
        row.set_title(&crate::i18n::gettext_f("Delay for {}", &[&member.label]));
        row.set_subtitle(&gettext(
            "Milliseconds. Increase if this speaker plays too early",
        ));
        row.set_value(f64::from(member.delay_ms));
        row.connect_value_notify(with_actions(actions, id, move |a, id, r: &adw::SpinRow| {
            a.set_member_delay(id, index, r.value().round() as u32);
        }));
        expander.add_row(&row);
    }

    let make_default = adw::SwitchRow::builder()
        .title(gettext("Use as Default Output"))
        .subtitle(gettext("Switch all sound to this group when it starts"))
        .active(group.make_default)
        .build();
    make_default.connect_active_notify(with_actions(actions, id, |a, id, r: &adw::SwitchRow| {
        a.set_make_default(id, r.is_active());
    }));
    expander.add_row(&make_default);

    let auto = adw::SwitchRow::builder()
        .title(gettext("Start Automatically"))
        .subtitle(gettext("Start this group when Bluesync opens"))
        .active(group.auto_activate)
        .build();
    auto.connect_active_notify(with_actions(actions, id, |a, id, r: &adw::SwitchRow| {
        a.set_auto_activate(id, r.is_active());
    }));
    expander.add_row(&auto);

    let rename = adw::EntryRow::builder()
        .title(gettext("Name"))
        .text(&group.name)
        .show_apply_button(true)
        .build();
    rename.connect_apply(with_actions(actions, id, |a, id, r: &adw::EntryRow| {
        let name = r.text().trim().to_owned();
        if !name.is_empty() {
            a.rename_group(id, name);
        }
    }));
    expander.add_row(&rename);

    let delete = adw::ButtonRow::builder()
        .title(gettext("Delete Group"))
        .css_classes(["destructive-action"])
        .build();
    delete.connect_activated(with_actions(actions, id, |a, id, _: &adw::ButtonRow| {
        a.delete_group(id);
    }));
    expander.add_row(&delete);

    expander
}
