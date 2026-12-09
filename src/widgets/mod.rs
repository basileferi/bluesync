// SPDX-License-Identifier: Apache-2.0

pub mod device_row;
pub mod group_card;
mod new_group_dialog;

pub use device_row::DeviceRow;
pub use group_card::GroupCard;
pub use new_group_dialog::NewGroupDialog;

use gettextrs::gettext;

use crate::audio::OutputKind;

/// Short label for the kind of an output.
pub fn kind_label(kind: OutputKind) -> String {
    match kind {
        OutputKind::Bluetooth => gettext("Bluetooth"),
        OutputKind::Usb => gettext("USB"),
        OutputKind::Hdmi => gettext("HDMI"),
        OutputKind::Headphones => gettext("Headphones"),
        OutputKind::Speakers => gettext("Speakers"),
        OutputKind::Other => gettext("Wired or built-in"),
    }
}

/// Symbolic icon for a BlueZ device icon name.
pub fn device_icon(icon: Option<&str>) -> &'static str {
    match icon {
        Some("audio-headphones") => "audio-headphones-symbolic",
        Some("audio-headset") => "audio-headset-symbolic",
        _ => "audio-speakers-symbolic",
    }
}
