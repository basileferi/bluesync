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

/// What an output is, for its icon and label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Bluetooth,
    Usb,
    Hdmi,
    Headphones,
    Speakers,
    Other,
}

/// What the sound server says about an output, to tell its kind.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutputHints<'a> {
    pub bluetooth: bool,
    /// Output name, e.g. `alsa_output.pci-0000_00_1f.3.hdmi-stereo`.
    pub name: &'a str,
    /// Bus the device is on: `pci`, `usb`, `bluetooth`…
    pub bus: Option<&'a str>,
    /// Shape of the device: `headphone`, `headset`, `speaker`, `internal`…
    pub form_factor: Option<&'a str>,
    /// Name of the active port, e.g. `analog-output-headphones`.
    pub port: Option<&'a str>,
}

/// Kind and symbolic icon of an output.
pub fn classify(hints: &OutputHints<'_>) -> (OutputKind, &'static str) {
    let lower = |s: Option<&str>| s.unwrap_or_default().to_ascii_lowercase();
    let name = hints.name.to_ascii_lowercase();
    let port = lower(hints.port);
    let form = lower(hints.form_factor);
    let headset = matches!(form.as_str(), "headset" | "hands-free" | "handset");
    let headphones = form == "headphone" || port.contains("headphone");
    let head_icon = if headset || port.contains("headset") {
        "audio-headset-symbolic"
    } else {
        "audio-headphones-symbolic"
    };
    let on_head = headset || headphones || port.contains("headset");

    if hints.bluetooth {
        let icon = if on_head {
            head_icon
        } else {
            "audio-speakers-symbolic"
        };
        return (OutputKind::Bluetooth, icon);
    }
    if ["hdmi", "displayport"]
        .iter()
        .any(|k| name.contains(k) || port.contains(k))
    {
        return (OutputKind::Hdmi, "video-display-symbolic");
    }
    if hints.bus == Some("usb") {
        let icon = if on_head {
            head_icon
        } else {
            "audio-card-symbolic"
        };
        return (OutputKind::Usb, icon);
    }
    if on_head {
        return (OutputKind::Headphones, head_icon);
    }
    if port.contains("speaker") || matches!(form.as_str(), "speaker" | "internal") {
        return (OutputKind::Speakers, "audio-speakers-symbolic");
    }
    (OutputKind::Other, "audio-card-symbolic")
}

/// An audio output: a speaker, a wired output or a Bluesync group.
#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    /// Stable identifier, e.g. `bluez_output.58_18_62_18_B4_25.1`.
    pub name: String,
    /// Name shown in the interface.
    pub description: String,
    /// Bluetooth address (`AA:BB:CC:DD:EE:FF`) when the output is a Bluetooth device.
    pub bluetooth_address: Option<String>,
    pub kind: OutputKind,
    /// Symbolic icon name.
    pub icon: &'static str,
    /// Other connectors of the same output, such as the headphone jack of
    /// built-in speakers. Only one of them plays at a time.
    pub other_ports: Vec<String>,
    /// Average volume, where `1.0` is 100 %.
    pub volume: f64,
    pub codec: Option<String>,
    /// Details only the backend needs.
    pub(crate) native: backend::SinkInfo,
}

/// Sound an application is playing.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    /// Backend identifier of the stream.
    pub id: u32,
    /// Name of the application, e.g. `Firefox`.
    pub app: String,
    /// Identifies the application across its streams.
    pub app_key: String,
    pub icon: Option<String>,
    /// Name of the output it plays on.
    pub sink: Option<String>,
    pub muted: bool,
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

    /// Whether `member` stands for this output: same Bluetooth address, or
    /// same name.
    pub fn is(&self, member: &Member) -> bool {
        match (&member.address, &self.bluetooth_address) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => member.sink_name == self.name,
        }
    }

    /// A new group member for this output.
    pub fn to_member(&self) -> Member {
        Member {
            sink_name: self.name.clone(),
            label: self.description.clone(),
            address: self.bluetooth_address.clone(),
            delay_ms: 0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub sinks: Vec<Sink>,
    /// Sound applications are playing. Always empty where Bluesync cannot
    /// route applications, see [`Audio::CAN_ROUTE_APPS`].
    pub streams: Vec<Stream>,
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

    /// Streams playing on the output called `sink`.
    pub fn streams_on<'a>(&'a self, sink: &'a str) -> impl Iterator<Item = &'a Stream> {
        self.streams
            .iter()
            .filter(move |s| s.sink.as_deref() == Some(sink))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(hints: OutputHints<'_>) -> (OutputKind, &'static str) {
        classify(&hints)
    }

    #[test]
    fn classifies_outputs() {
        let analog = "alsa_output.pci-0000_63_00.6.analog-stereo";
        assert_eq!(
            kind(OutputHints {
                name: analog,
                bus: Some("pci"),
                port: Some("analog-output-speaker"),
                ..Default::default()
            }),
            (OutputKind::Speakers, "audio-speakers-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                name: analog,
                port: Some("[Out] Headphones"),
                ..Default::default()
            }),
            (OutputKind::Headphones, "audio-headphones-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                name: "alsa_output.pci-0000_00_1f.3.hdmi-stereo",
                port: Some("hdmi-output-0"),
                ..Default::default()
            })
            .0,
            OutputKind::Hdmi
        );
        assert_eq!(
            kind(OutputHints {
                name: "alsa_output.usb-Focusrite_Scarlett-00.analog-stereo",
                bus: Some("usb"),
                ..Default::default()
            }),
            (OutputKind::Usb, "audio-card-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                name: "alsa_output.usb-Logitech_G435-00.analog-stereo",
                bus: Some("usb"),
                form_factor: Some("headset"),
                ..Default::default()
            }),
            (OutputKind::Usb, "audio-headset-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                bluetooth: true,
                name: "bluez_output.58_18_62_18_B4_25.1",
                form_factor: Some("headphone"),
                ..Default::default()
            }),
            (OutputKind::Bluetooth, "audio-headphones-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                bluetooth: true,
                name: "bluez_output.E4_58_BC_3E_4B_8C.1",
                ..Default::default()
            }),
            (OutputKind::Bluetooth, "audio-speakers-symbolic")
        );
        assert_eq!(
            kind(OutputHints {
                name: "alsa_output.platform-snd_aloop.0.analog-stereo",
                ..Default::default()
            })
            .0,
            OutputKind::Other
        );
    }
}
