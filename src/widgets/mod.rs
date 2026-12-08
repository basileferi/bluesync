// SPDX-License-Identifier: Apache-2.0

pub mod device_row;
pub mod group_card;
mod new_group_dialog;

pub use device_row::DeviceRow;
pub use group_card::GroupCard;
pub use new_group_dialog::NewGroupDialog;

/// Symbolic icon for a BlueZ device icon name.
pub fn device_icon(icon: Option<&str>) -> &'static str {
    match icon {
        Some("audio-headphones") => "audio-headphones-symbolic",
        Some("audio-headset") => "audio-headset-symbolic",
        _ => "audio-speakers-symbolic",
    }
}
