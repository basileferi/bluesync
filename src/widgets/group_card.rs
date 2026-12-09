// SPDX-License-Identifier: Apache-2.0
//! A group of outputs: on/off switch, the outputs it plays on with their
//! volumes, and advanced options.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;

use crate::audio::Sink;
use crate::i18n::{gettext_f, ngettext_f};
use crate::store::{Group, MAX_DELAY_MS, Member};

/// Operations a group card asks its owner to perform.
pub trait GroupActions {
    fn set_group_enabled(self: Rc<Self>, id: &str, enabled: bool);
    fn set_group_volume(self: Rc<Self>, id: &str, value: f64);
    /// Adds the output `member` stands for to the group, or removes it.
    fn set_output_selected(self: Rc<Self>, id: &str, member: Member, selected: bool);
    fn set_output_volume(self: Rc<Self>, sink_name: &str, value: f64);
    fn set_member_delay(self: Rc<Self>, id: &str, member: usize, delay_ms: u32);
    fn set_make_default(self: Rc<Self>, id: &str, value: bool);
    /// Makes the running group the default output right now.
    fn use_as_output(self: Rc<Self>, id: &str);
    fn set_auto_activate(self: Rc<Self>, id: &str, value: bool);
    fn rename_group(self: Rc<Self>, id: &str, name: String);
    fn delete_group(self: Rc<Self>, id: &str);
}

/// An output shown in a group card: one of its members, or an output that
/// can be added to it.
pub struct GroupOutput<'a> {
    /// The stored member, or a new one for an output not in the group.
    pub member: Member,
    pub selected: bool,
    /// The output itself, when it is connected.
    pub sink: Option<&'a Sink>,
}

impl GroupOutput<'_> {
    /// Changes whenever the card must be built again for this output.
    pub fn signature(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            self.selected,
            self.member
                .address
                .as_deref()
                .unwrap_or(&self.member.sink_name),
            self.member.label,
            self.sink.is_some_and(|s| !s.other_ports.is_empty()),
        )
    }
}

/// Live state of a group, computed from the sound server.
pub struct GroupStatus<'a> {
    pub active: bool,
    pub busy: bool,
    pub is_default: bool,
    pub group_sink: Option<&'a Sink>,
    pub outputs: Vec<GroupOutput<'a>>,
}

struct VolumeRow {
    row: adw::ActionRow,
    scale: gtk::Scale,
    handler: glib::SignalHandlerId,
}

struct OutputRow {
    volume: VolumeRow,
    icon: gtk::Image,
    check: gtk::CheckButton,
    check_handler: glib::SignalHandlerId,
    sink_name: Rc<RefCell<Option<String>>>,
}

pub struct GroupCard {
    pub id: String,
    pub root: adw::PreferencesGroup,
    use_button: gtk::Button,
    switch: gtk::Switch,
    switch_handler: glib::SignalHandlerId,
    master: VolumeRow,
    outputs: Vec<OutputRow>,
    advanced: adw::ExpanderRow,
}

impl GroupCard {
    pub fn new(
        group: &Group,
        outputs: &[GroupOutput<'_>],
        actions: Weak<dyn GroupActions>,
    ) -> Rc<Self> {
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
        // Shown when another output took over, for example after picking
        // one in the system's sound settings.
        let use_button = gtk::Button::builder()
            .label(gettext("Use as Output"))
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["suggested-action"])
            .build();
        use_button.connect_clicked(with_actions(&actions, &id, |a, id, _: &gtk::Button| {
            a.use_as_output(id);
        }));
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(gettext("Delete Group"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        delete.connect_clicked(with_actions(&actions, &id, |a, id, _: &gtk::Button| {
            a.delete_group(id);
        }));
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.append(&use_button);
        header.append(&delete);
        header.append(&switch);
        root.set_header_suffix(Some(&header));

        let master = volume_row(
            &gettext("Volume"),
            with_actions(&actions, &id, |a, id, s: &gtk::Scale| {
                a.set_group_volume(id, s.value());
            }),
        );
        master
            .row
            .add_prefix(&gtk::Image::from_icon_name("audio-volume-high-symbolic"));
        master.row.add_suffix(&master.scale);
        root.add(&master.row);

        let outputs = outputs
            .iter()
            .map(|output| {
                let row = output_row(&id, output, &actions);
                root.add(&row.volume.row);
                row
            })
            .collect();

        let advanced = advanced_options(group, &actions);
        root.add(&advanced);

        Rc::new(Self {
            id,
            root,
            use_button,
            switch,
            switch_handler,
            master,
            outputs,
            advanced,
        })
    }

    pub fn is_expanded(&self) -> bool {
        self.advanced.is_expanded()
    }

    pub fn set_expanded(&self, expanded: bool) {
        self.advanced.set_expanded(expanded);
    }

    pub fn update(&self, group: &Group, status: &GroupStatus<'_>) {
        self.root.set_title(&group.name);

        self.switch.block_signal(&self.switch_handler);
        self.switch.set_active(group.enabled);
        self.switch.unblock_signal(&self.switch_handler);
        self.switch.set_sensitive(!status.busy);
        self.use_button
            .set_visible(status.active && !status.busy && !status.is_default);

        let selected = status.outputs.iter().filter(|o| o.selected).count();
        let present = status
            .outputs
            .iter()
            .filter(|o| o.selected && o.sink.is_some())
            .count() as u32;
        let description = if status.busy {
            gettext("Starting…")
        } else if status.active {
            let text = ngettext_f(
                "Playing on {} output",
                "Playing on {} outputs",
                present,
                &[&present.to_string()],
            );
            if status.is_default {
                text
            } else {
                format!("{text} · {}", gettext("Not the default output"))
            }
        } else if group.enabled && present == 0 {
            gettext("Waiting for the outputs to connect")
        } else {
            gettext("Off")
        };
        self.root.set_description(Some(&description));

        set_volume(
            &self.master,
            status.active.then_some(status.group_sink).flatten(),
        );
        for (row, output) in self.outputs.iter().zip(&status.outputs) {
            row.sink_name
                .replace(output.sink.map(|sink| sink.name.clone()));
            set_volume(&row.volume, output.sink);
            if let Some(sink) = output.sink {
                row.icon.set_icon_name(Some(sink.icon));
            }
            row.volume.row.set_subtitle(&output_subtitle(output));

            row.check.block_signal(&row.check_handler);
            row.check.set_active(output.selected);
            row.check.unblock_signal(&row.check_handler);
            // A group always keeps at least one output.
            row.check.set_sensitive(!(output.selected && selected <= 1));
        }
    }
}

fn output_subtitle(output: &GroupOutput<'_>) -> String {
    let Some(sink) = output.sink else {
        return gettext("Not connected");
    };
    let kind = super::kind_label(sink.kind);
    match (&sink.codec, output.selected) {
        (Some(codec), true) => format!("{kind} · {codec}"),
        _ => kind,
    }
}

fn output_row(id: &str, output: &GroupOutput<'_>, actions: &Weak<dyn GroupActions>) -> OutputRow {
    let sink_name = Rc::new(RefCell::new(output.sink.map(|s| s.name.clone())));
    let volume = {
        let sink_name = sink_name.clone();
        let actions = actions.clone();
        volume_row(&output.member.label, move |scale: &gtk::Scale| {
            let (Some(actions), Some(name)) = (actions.upgrade(), sink_name.borrow().clone())
            else {
                return;
            };
            actions.set_output_volume(&name, scale.value());
        })
    };

    let check = gtk::CheckButton::builder()
        .active(output.selected)
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("Play on this output"))
        .build();
    check.update_property(&[gtk::accessible::Property::Label(&output.member.label)]);
    let member = output.member.clone();
    let check_handler = check.connect_toggled(with_actions(
        actions,
        id,
        move |a, id, c: &gtk::CheckButton| {
            a.set_output_selected(id, member.clone(), c.is_active());
        },
    ));
    let icon = gtk::Image::from_icon_name(
        output
            .sink
            .map_or("audio-speakers-symbolic", |sink| sink.icon),
    );
    volume.row.add_prefix(&check);
    volume.row.add_prefix(&icon);

    if let Some(sink) = output.sink.filter(|s| !s.other_ports.is_empty()) {
        volume.row.add_suffix(&shared_card_info(sink));
    }
    volume.row.add_suffix(&volume.scale);

    OutputRow {
        volume,
        icon,
        check,
        check_handler,
        sink_name,
    }
}

/// Explains why an output cannot play together with its other connectors,
/// such as built-in speakers and the headphone jack.
fn shared_card_info(sink: &Sink) -> gtk::MenuButton {
    let label = gtk::Label::builder()
        .label(gettext_f(
            "Also on this sound card: {}. Only one of them plays at a time, so they cannot be used together.",
            &[&sink.other_ports.join(", ")],
        ))
        .wrap(true)
        .max_width_chars(36)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    gtk::MenuButton::builder()
        .icon_name("dialog-information-symbolic")
        .tooltip_text(gettext("Shared Sound Card"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .popover(&gtk::Popover::builder().child(&label).build())
        .build()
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

fn volume_row(title: &str, on_change: impl Fn(&gtk::Scale) + 'static) -> VolumeRow {
    let scale = gtk::Scale::builder()
        .orientation(gtk::Orientation::Horizontal)
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 1.0, 0.02, 0.1, 0.0))
        .draw_value(false)
        .width_request(160)
        .valign(gtk::Align::Center)
        .build();
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let handler = scale.connect_value_changed(on_change);
    // The caller adds the slider, after any other suffix.
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    VolumeRow {
        row,
        scale,
        handler,
    }
}

fn set_volume(row: &VolumeRow, sink: Option<&Sink>) {
    row.scale.set_sensitive(sink.is_some());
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
        .subtitle(gettext("Delay and behavior"))
        .build();
    expander.add_prefix(&gtk::Image::from_icon_name("preferences-other-symbolic"));

    for (index, member) in group.members.iter().enumerate() {
        let row = adw::SpinRow::with_range(0.0, f64::from(MAX_DELAY_MS), 10.0);
        row.set_title(&gettext_f("Delay for {}", &[&member.label]));
        row.set_subtitle(&gettext(
            "Milliseconds. Increase if this output plays too early",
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

    expander
}
