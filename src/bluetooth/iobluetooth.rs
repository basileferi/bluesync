// SPDX-License-Identifier: Apache-2.0
//! macOS Bluetooth backend (IOBluetooth).
//!
//! Not implemented yet: the window reports that Bluetooth is unavailable.

use super::{BtEvent, Device};

const UNAVAILABLE: &str = "Bluetooth support for macOS is not implemented yet";

/// Handle to the Bluetooth service. Cheap to clone.
#[derive(Clone)]
pub struct Bluetooth;

impl Bluetooth {
    /// Pairing new devices happens in System Settings for now.
    pub const CAN_DISCOVER: bool = false;
    pub const CAN_POWER_ON: bool = false;
    pub const CAN_FORGET: bool = false;

    pub async fn connect() -> Result<Self, String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn watch(&self, _sender: async_channel::Sender<BtEvent>) {}

    pub async fn power_on(&self, _adapter: &str) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn start_discovery(&self, _adapter: &str) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn stop_discovery(&self, _adapter: &str) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn pair_and_connect(&self, _device: &Device) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn disconnect(&self, _device: &Device) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }

    pub async fn forget(&self, _device: &Device) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }
}
