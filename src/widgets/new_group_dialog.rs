// SPDX-License-Identifier: Apache-2.0
//! Dialog to pick a name and the speakers of a new group.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;

use crate::audio::Sink;
use crate::store::Member;

pub struct NewGroupDialog {
    dialog: adw::Dialog,
    name: adw::EntryRow,
    create: gtk::Button,
    choices: RefCell<Vec<(gtk::CheckButton, Member)>>,
}

impl NewGroupDialog {
    /// `on_create` receives the group name and its members.
    pub fn present(
        parent: &impl IsA<gtk::Widget>,
        sinks: &[Sink],
        on_create: impl Fn(String, Vec<Member>) + 'static,
    ) {
        let cancel = gtk::Button::with_mnemonic(&gettext("_Cancel"));
        let create = gtk::Button::builder()
            .label(gettext("C_reate"))
            .use_underline(true)
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&create);

        let name = adw::EntryRow::builder()
            .title(gettext("Group Name"))
            .text(gettext("Speaker Group"))
            .activates_default(true)
            .build();
        let name_group = adw::PreferencesGroup::new();
        name_group.add(&name);

        let speakers = adw::PreferencesGroup::builder()
            .title(gettext("Speakers"))
            .description(gettext("Choose at least two outputs to play on"))
            .build();

        let page = adw::PreferencesPage::new();
        page.add(&name_group);
        page.add(&speakers);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page));

        let dialog = adw::Dialog::builder()
            .title(gettext("New Group"))
            .content_width(460)
            .content_height(560)
            .child(&toolbar)
            .default_widget(&create)
            .build();

        let this = Rc::new(Self {
            dialog,
            name,
            create,
            choices: RefCell::default(),
        });

        // Bluetooth speakers first, preselected; wired outputs after.
        let mut sorted: Vec<&Sink> = sinks.iter().collect();
        sorted.sort_by_key(|s| (!s.is_bluetooth(), s.description.to_lowercase()));
        for sink in sorted {
            let check = gtk::CheckButton::builder()
                .active(sink.is_bluetooth())
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .title(&sink.description)
                .subtitle(if sink.is_bluetooth() {
                    gettext("Bluetooth")
                } else {
                    gettext("Wired or built-in")
                })
                .use_markup(false)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            speakers.add(&row);

            let weak = Rc::downgrade(&this);
            check.connect_toggled(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.validate();
                }
            });
            this.choices.borrow_mut().push((
                check,
                Member {
                    sink_name: sink.name.clone(),
                    label: sink.description.clone(),
                    address: sink.bluetooth_address.clone(),
                    delay_ms: 0,
                },
            ));
        }

        let weak = Rc::downgrade(&this);
        this.name.connect_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.validate();
            }
        });

        let weak = Rc::downgrade(&this);
        cancel.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.dialog.close();
            }
        });

        let weak = Rc::downgrade(&this);
        this.create.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            if !this.is_valid() {
                return;
            }
            let members = this
                .choices
                .borrow()
                .iter()
                .filter(|(check, _)| check.is_active())
                .map(|(_, member)| member.clone())
                .collect();
            on_create(this.name.text().trim().to_owned(), members);
            this.dialog.close();
        });

        this.validate();
        this.dialog.present(Some(parent));
        // Keep the state alive while the dialog is open, then release it.
        let keep = RefCell::new(Some(this.clone()));
        this.dialog.connect_closed(move |_| {
            keep.borrow_mut().take();
        });
    }

    fn is_valid(&self) -> bool {
        let selected = self
            .choices
            .borrow()
            .iter()
            .filter(|(check, _)| check.is_active())
            .count();
        selected >= 2 && !self.name.text().trim().is_empty()
    }

    fn validate(&self) {
        self.create.set_sensitive(self.is_valid());
    }
}
