// SPDX-License-Identifier: Apache-2.0
//! macOS sound server backend (Core Audio).
//!
//! Not implemented yet: the window reports that the sound server is
//! unavailable.

use super::{AudioEvent, Sink, Snapshot};
use crate::store::Group;

/// Core Audio details of an output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SinkInfo;

/// Core Audio details of the whole system.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotInfo;

/// Handle to the sound server. Cheap to clone.
#[derive(Clone)]
pub struct Audio;

impl Audio {
    pub fn new(_on_event: impl Fn(AudioEvent) + 'static) -> Self {
        tracing::warn!("Core Audio support is not implemented yet");
        Self
    }

    pub fn is_connected(&self) -> bool {
        false
    }

    pub fn load_group(
        &self,
        _group_id: &str,
        _description: &str,
        _sinks: &[String],
        callback: impl FnOnce(Option<u32>) + 'static,
    ) {
        callback(None);
    }

    pub fn unload_group(&self, _sink: &Sink) -> bool {
        false
    }

    pub fn set_default_sink(&self, _name: &str) {}

    pub fn set_sink_volume(&self, _sink: &Sink, _fraction: f64) {}

    pub fn apply_delays(&self, _snapshot: &Snapshot, _groups: &[Group]) {}
}
