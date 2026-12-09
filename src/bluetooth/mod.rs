// SPDX-License-Identifier: Apache-2.0
//! Bluetooth client.
//!
//! The types here are shared by every platform. The backend is chosen at
//! compile time: BlueZ on Linux, IOBluetooth on macOS.

#[cfg(not(target_os = "macos"))]
mod bluez;
#[cfg(not(target_os = "macos"))]
pub use bluez::Bluetooth;
#[cfg(target_os = "macos")]
mod iobluetooth;
#[cfg(target_os = "macos")]
pub use iobluetooth::Bluetooth;

/// Service UUIDs of profiles that can play audio.
const AUDIO_UUIDS: &[&str] = &[
    "0000110b-0000-1000-8000-00805f9b34fb", // A2DP sink
    "0000110d-0000-1000-8000-00805f9b34fb", // A2DP
    "00001108-0000-1000-8000-00805f9b34fb", // Headset
    "0000111e-0000-1000-8000-00805f9b34fb", // Hands-free
    "0000184e-0000-1000-8000-00805f9b34fb", // LE Audio stream control
    "00001850-0000-1000-8000-00805f9b34fb", // LE Audio published capabilities
];
/// Major device class "Audio/Video" in the Class of Device field.
const MAJOR_CLASS_AUDIO: u32 = 0x04;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub path: String,
    pub adapter: String,
    pub address: String,
    pub name: String,
    pub icon: Option<String>,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub battery: Option<u8>,
    pub is_audio: bool,
    /// Discovered devices without a real name are hidden from the user.
    pub has_name: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    pub path: String,
    pub powered: bool,
    pub discovering: bool,
}

#[derive(Debug)]
pub enum BtEvent {
    /// The Bluetooth service is not running or the system bus is unreachable.
    #[allow(dead_code)] // Kept for debugging output.
    Unavailable(String),
    Adapter(Option<Adapter>),
    Device(Device),
    DeviceRemoved(String),
}

/// Whether a device looks like something that can play audio.
pub fn is_audio_device(icon: Option<&str>, class: Option<u32>, uuids: &[String]) -> bool {
    icon.is_some_and(|i| i.starts_with("audio-"))
        || class.is_some_and(|c| (c >> 8) & 0x1f == MAJOR_CLASS_AUDIO)
        || uuids
            .iter()
            .any(|u| AUDIO_UUIDS.contains(&u.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_audio_devices() {
        assert!(is_audio_device(Some("audio-headphones"), None, &[]));
        // Class 0x240414: major class Audio/Video, minor class loudspeaker.
        assert!(is_audio_device(None, Some(0x0024_0414), &[]));
        assert!(is_audio_device(
            None,
            None,
            &["0000110B-0000-1000-8000-00805F9B34FB".to_owned()]
        ));
        // A mouse (major class Peripheral).
        assert!(!is_audio_device(
            Some("input-mouse"),
            Some(0x0000_2580),
            &[]
        ));
    }
}
