// SPDX-License-Identifier: Apache-2.0
//! macOS Bluetooth backend (IOBluetooth).
//!
//! Lists the paired audio devices and connects or disconnects them. New
//! devices are paired in System Settings, which Bluesync can open. The list
//! is polled, which is simple and catches changes made anywhere.

use std::collections::HashMap;
use std::time::Duration;

use objc2::rc::Retained;
use objc2_foundation::NSString;
use objc2_io_bluetooth::{BluetoothHCIPowerState, IOBluetoothDevice, IOBluetoothHostController};

use super::{Adapter, BtEvent, Device, is_audio_device};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// There is a single controller on macOS; this stands for its path.
const ADAPTER: &str = "default";

/// Handle to the Bluetooth service. Cheap to clone.
#[derive(Clone)]
pub struct Bluetooth;

impl Bluetooth {
    /// Pairing new devices happens in System Settings.
    pub const CAN_DISCOVER: bool = false;
    pub const CAN_POWER_ON: bool = false;
    pub const CAN_FORGET: bool = false;
    /// Where to pair new devices.
    pub const SETTINGS_URI: Option<&str> =
        Some("x-apple.systempreferences:com.apple.Bluetooth-Settings.extension");

    pub async fn connect() -> Result<Self, String> {
        Ok(Self)
    }

    /// Reports the adapter and the paired audio devices, then every change,
    /// until the receiver is dropped.
    pub async fn watch(&self, sender: async_channel::Sender<BtEvent>) {
        let mut adapter: Option<Option<Adapter>> = None;
        let mut devices: HashMap<String, Device> = HashMap::new();
        loop {
            let current = read_adapter();
            if adapter.as_ref() != Some(&current) {
                tracing::info!("Bluetooth adapter: {current:?}");
                if sender
                    .send(BtEvent::Adapter(current.clone()))
                    .await
                    .is_err()
                {
                    return;
                }
                adapter = Some(current);
            }

            let found = read_devices();
            for (address, device) in &found {
                if devices.get(address) != Some(device) {
                    tracing::debug!("Bluetooth device: {device:?}");
                    if sender.send(BtEvent::Device(device.clone())).await.is_err() {
                        return;
                    }
                }
            }
            for address in devices.keys().filter(|a| !found.contains_key(*a)) {
                if sender
                    .send(BtEvent::DeviceRemoved(address.clone()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            devices = found;

            gtk::glib::timeout_future(POLL_INTERVAL).await;
        }
    }

    pub async fn power_on(&self, _adapter: &str) -> Result<(), String> {
        Err(unsupported())
    }

    pub async fn start_discovery(&self, _adapter: &str) -> Result<(), String> {
        Err(unsupported())
    }

    pub async fn stop_discovery(&self, _adapter: &str) -> Result<(), String> {
        Err(unsupported())
    }

    /// Connects a paired device. macOS then connects its audio profiles.
    pub async fn pair_and_connect(&self, device: &Device) -> Result<(), String> {
        let native = find(device)?;
        tracing::info!("connecting {}", device.address);
        // SAFETY: plain method call; synchronous, returns an IOReturn.
        let status = unsafe { native.openConnection() };
        check(status, device)
    }

    pub async fn disconnect(&self, device: &Device) -> Result<(), String> {
        let native = find(device)?;
        tracing::info!("disconnecting {}", device.address);
        // SAFETY: plain method call; returns an IOReturn.
        let status = unsafe { native.closeConnection() };
        check(status, device)
    }

    pub async fn forget(&self, _device: &Device) -> Result<(), String> {
        Err(unsupported())
    }
}

fn unsupported() -> String {
    gettextrs::gettext("This device does not support this operation")
}

fn check(status: i32, device: &Device) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        tracing::warn!(
            "Bluetooth operation on {} failed: {status:#x}",
            device.address
        );
        Err(gettextrs::gettext(
            "The device did not respond. Make sure it is on and nearby",
        ))
    }
}

fn find(device: &Device) -> Result<Retained<IOBluetoothDevice>, String> {
    let address = NSString::from_str(&device.address.replace(':', "-"));
    // SAFETY: plain class method call.
    unsafe { IOBluetoothDevice::deviceWithAddressString(Some(&address)) }
        .ok_or_else(|| format!("unknown device {}", device.address))
}

fn read_adapter() -> Option<Adapter> {
    // SAFETY: plain method calls.
    let controller = unsafe { IOBluetoothHostController::defaultController() }?;
    let powered = unsafe { controller.powerState() } == BluetoothHCIPowerState::ON;
    Some(Adapter {
        path: ADAPTER.to_owned(),
        powered,
        discovering: false,
    })
}

fn read_devices() -> HashMap<String, Device> {
    // SAFETY: plain class method call.
    let Some(paired) = (unsafe { IOBluetoothDevice::pairedDevices() }) else {
        return HashMap::new();
    };
    paired
        .iter()
        .filter_map(|object| object.downcast::<IOBluetoothDevice>().ok())
        .filter_map(|native| {
            let device = device_from_native(&native)?;
            Some((device.path.clone(), device))
        })
        .collect()
}

fn device_from_native(native: &IOBluetoothDevice) -> Option<Device> {
    // SAFETY: plain method calls on a valid device.
    let (address, name, class, connected) = unsafe {
        (
            native.addressString()?.to_string(),
            native.nameOrAddress().map(|n| n.to_string()),
            native.classOfDevice(),
            native.isConnected(),
        )
    };
    let address = address.replace('-', ":").to_ascii_uppercase();
    Some(Device {
        path: address.clone(),
        adapter: ADAPTER.to_owned(),
        name: name.unwrap_or_else(|| address.clone()),
        icon: icon_for_class(class).map(str::to_owned),
        paired: true,
        trusted: true,
        connected,
        battery: None,
        is_audio: is_audio_device(None, Some(class), &[]),
        has_name: true,
        address,
    })
}

/// Icon name for the minor class of an audio device, like BlueZ reports it.
fn icon_for_class(class: u32) -> Option<&'static str> {
    const MAJOR_AUDIO: u32 = 0x04;
    if (class >> 8) & 0x1f != MAJOR_AUDIO {
        return None;
    }
    Some(match (class >> 2) & 0x3f {
        0x01 | 0x02 => "audio-headset",
        0x06 => "audio-headphones",
        _ => "audio-speakers",
    })
}

#[cfg(test)]
mod tests {
    use super::icon_for_class;

    #[test]
    fn icons_follow_the_device_class() {
        // Class 0x240404: Audio/Video, wearable headset.
        assert_eq!(icon_for_class(0x0024_0404), Some("audio-headset"));
        // Class 0x240418: Audio/Video, headphones.
        assert_eq!(icon_for_class(0x0024_0418), Some("audio-headphones"));
        // Class 0x240414: Audio/Video, loudspeaker.
        assert_eq!(icon_for_class(0x0024_0414), Some("audio-speakers"));
        // A mouse.
        assert_eq!(icon_for_class(0x0000_2580), None);
    }
}
