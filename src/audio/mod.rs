// SPDX-License-Identifier: Apache-2.0
//! Sound server client.
//!
//! The types here are shared by every platform. The backend that talks to the
//! sound server is chosen at compile time: PipeWire (through its PulseAudio
//! protocol) on Linux, Core Audio on macOS.

#[cfg(target_os = "macos")]
mod coreaudio;
#[cfg(target_os = "macos")]
use coreaudio as backend;
#[cfg(not(target_os = "macos"))]
mod pulse;
#[cfg(not(target_os = "macos"))]
use pulse as backend;

pub use backend::Audio;

use crate::store::Member;

/// Prefix of the output names Bluesync creates, followed by the group id.
pub const GROUP_SINK_PREFIX: &str = "bluesync_";

/// An audio output: a speaker, a wired output or a Bluesync group.
#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    /// Stable identifier, e.g. `bluez_output.58_18_62_18_B4_25.1`.
    pub name: String,
    /// Name shown in the interface.
    pub description: String,
    /// Bluetooth address (`AA:BB:CC:DD:EE:FF`) when the output is a Bluetooth device.
    pub bluetooth_address: Option<String>,
    /// Average volume, where `1.0` is 100 %.
    pub volume: f64,
    pub codec: Option<String>,
    /// Details only the backend needs.
    pub(crate) native: backend::SinkInfo,
}

impl Sink {
    pub fn volume_fraction(&self) -> f64 {
        self.volume
    }

    pub fn is_bluetooth(&self) -> bool {
        self.bluetooth_address.is_some()
    }

    /// Id of the Bluesync group this output implements, if any.
    pub fn group_id(&self) -> Option<&str> {
        self.name.strip_prefix(GROUP_SINK_PREFIX)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub sinks: Vec<Sink>,
    pub default_sink: Option<String>,
    /// Details only the backend needs.
    pub(crate) native: backend::SnapshotInfo,
}

impl Snapshot {
    pub fn sink_by_name(&self, name: &str) -> Option<&Sink> {
        self.sinks.iter().find(|s| s.name == name)
    }

    pub fn sink_by_address(&self, address: &str) -> Option<&Sink> {
        self.sinks.iter().find(|s| {
            s.bluetooth_address
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(address))
        })
    }

    /// Finds the current output of a group member: by Bluetooth address
    /// first, since output names can change, then by name.
    pub fn member_sink(&self, member: &Member) -> Option<&Sink> {
        member
            .address
            .as_deref()
            .and_then(|address| self.sink_by_address(address))
            .or_else(|| self.sink_by_name(&member.sink_name))
    }

    /// Physical outputs that can be added to a group.
    pub fn groupable_sinks(&self) -> impl Iterator<Item = &Sink> {
        self.sinks.iter().filter(|s| s.group_id().is_none())
    }
}

#[derive(Debug)]
pub enum AudioEvent {
    Connected,
    /// The sound server went away. Core Audio is always there.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Disconnected,
    Updated(Snapshot),
}

pub fn group_sink_name(id: &str) -> String {
    format!("{GROUP_SINK_PREFIX}{id}")
}
