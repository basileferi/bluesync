// SPDX-License-Identifier: Apache-2.0
//! A Bluetooth device in the device lists.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;

use crate::bluetooth::{Bluetooth, Device};
use crate::i18n::gettext_f;

/// Style class used to sort connected devices first.
pub const CONNECTED_CLASS: &str = "connected";

pub struct DeviceRow {
    pub row: adw::ActionRow,
    icon: gtk::Image,
    button: gtk::Button,
    spinner: adw::Spinner,
    menu: gtk::MenuButton,
    device: RefCell<Device>,
}

impl DeviceRow {
    pub fn new(device: &Device, on_action: impl Fn(&Device) + 'static) -> Rc<Self> {
        let icon = gtk::Image::from_icon_name(super::device_icon(device.icon.as_deref()));
        let button = gtk::Button::builder().valign(gtk::Align::Center).build();
        let spinner = adw::Spinner::builder().visible(false).build();
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text(gettext("More Options"))
            .css_classes(["flat"])
            .build();
        let model = gio::Menu::new();
        let item = gio::MenuItem::new(Some(&gettext("_Forget Device")), None);
        item.set_action_and_target_value(
            Some("win.forget-device"),
            Some(&device.path.to_variant()),
        );
        model.append_item(&item);
        menu.set_menu_model(Some(&model));

        let row = adw::ActionRow::builder().use_markup(false).build();
        row.add_prefix(&icon);
        row.add_suffix(&spinner);
        row.add_suffix(&button);
        row.add_suffix(&menu);

        let this = Rc::new(Self {
            row,
            icon,
            button,
            spinner,
            menu,
            device: RefCell::new(device.clone()),
        });
        let weak = Rc::downgrade(&this);
        this.button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                let device = this.device.borrow().clone();
                on_action(&device);
            }
        });
        this.update(device, false);
        this
    }

    pub fn update(&self, device: &Device, busy: bool) {
        self.device.replace(device.clone());
        self.row.set_title(&device.name);
        self.icon
            .set_icon_name(Some(super::device_icon(device.icon.as_deref())));

        let (label, subtitle) = if device.connected {
            let status = match device.battery {
                Some(level) => gettext_f("Connected · {}% battery", &[&level.to_string()]),
                None => gettext("Connected"),
            };
            (gettext("Disconnect"), status)
        } else if device.paired {
            (gettext("Connect"), gettext("Not connected"))
        } else {
            (gettext("Pair"), gettext("Not paired"))
        };
        self.row.set_subtitle(&subtitle);
        self.button.set_label(&label);
        if device.paired && !device.connected {
            self.button.add_css_class("suggested-action");
        } else {
            self.button.remove_css_class("suggested-action");
        }
        if device.connected {
            self.row.add_css_class(CONNECTED_CLASS);
        } else {
            self.row.remove_css_class(CONNECTED_CLASS);
        }

        self.button.set_visible(!busy);
        self.spinner.set_visible(busy);

        self.menu
            .set_visible(device.paired && Bluetooth::CAN_FORGET);
    }
}
