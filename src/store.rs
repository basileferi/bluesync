// SPDX-License-Identifier: Apache-2.0
//! Saved speaker groups and window state, stored as JSON in the user's
//! configuration directory.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::glib;
use serde::{Deserialize, Serialize};

/// Highest delay the user can set on a speaker, in milliseconds.
pub const MAX_DELAY_MS: u32 = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    /// Sink name, e.g. `bluez_output.58_18_62_18_B4_25.1`.
    pub sink_name: String,
    /// Name shown in the interface.
    pub label: String,
    /// Bluetooth address, used to find the sink again if its name changes.
    #[serde(default)]
    pub address: Option<String>,
    /// Extra delay applied to this speaker to keep the group in sync.
    #[serde(default)]
    pub delay_ms: u32,
}

impl Member {
    /// Whether both stand for the same output: same Bluetooth address, or
    /// same name.
    pub fn same_output(&self, other: &Member) -> bool {
        match (&self.address, &other.address) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => self.sink_name == other.sink_name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
    /// Whether the user wants the group to be playing.
    #[serde(default)]
    pub enabled: bool,
    /// Make the group the default output when it starts.
    #[serde(default = "default_true")]
    pub make_default: bool,
    /// Start the group when Bluesync opens.
    #[serde(default = "default_true")]
    pub auto_activate: bool,
}

impl Group {
    pub fn new(name: String, members: Vec<Member>) -> Self {
        Self {
            id: new_group_id(),
            name,
            members,
            enabled: true,
            make_default: true,
            auto_activate: true,
        }
    }

    /// Latency offsets (in microseconds) that delay each member by its
    /// `delay_ms` relative to the others.
    ///
    /// PipeWire's latency compensation delays every stream of a combined
    /// output to match the slowest one. Giving a member a *smaller* latency
    /// offset therefore makes it play *later*, so the offset of each member
    /// is `max_delay - delay`.
    pub fn latency_offsets_usec(&self) -> Vec<i64> {
        let max = self.members.iter().map(|m| m.delay_ms).max().unwrap_or(0);
        self.members
            .iter()
            .map(|m| i64::from(max - m.delay_ms.min(max)) * 1000)
            .collect()
    }
}

fn default_true() -> bool {
    true
}

fn new_group_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{:x}", nanos & 0xffff_ffff_ffff)
}

/// An application that always plays on a given output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppRule {
    /// Identifies the application, see [`crate::audio::Stream::app_key`].
    pub app_key: String,
    /// Name shown in the interface.
    pub app_name: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// The output: a device, or a group (`bluesync_<id>`).
    pub target: Member,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 560,
            height: 720,
            maximized: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub window: WindowState,
    /// Interface language (`en`, `fr`…), or `None` to follow the system.
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub app_rules: Vec<AppRule>,
}

impl Store {
    pub fn path() -> PathBuf {
        glib::user_config_dir().join("bluesync").join("groups.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                tracing::warn!("ignoring unreadable {}: {err}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let path = Self::path();
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
            // Write to a temporary file first so a crash never leaves a
            // truncated configuration behind.
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &path)
        })();
        if let Err(err) = result {
            tracing::error!("failed to save {}: {err}", path.display());
        }
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: &str) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn app_rule(&self, app_key: &str) -> Option<&AppRule> {
        self.app_rules.iter().find(|r| r.app_key == app_key)
    }

    /// Sends `rule.app_key` to `rule.target` from now on, replacing any
    /// earlier rule for that application.
    pub fn set_app_rule(&mut self, rule: AppRule) {
        match self
            .app_rules
            .iter_mut()
            .find(|r| r.app_key == rule.app_key)
        {
            Some(existing) => *existing = rule,
            None => self.app_rules.push(rule),
        }
    }

    pub fn remove_app_rule(&mut self, app_key: &str) {
        self.app_rules.retain(|r| r.app_key != app_key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(delay_ms: u32) -> Member {
        Member {
            sink_name: String::new(),
            label: String::new(),
            address: None,
            delay_ms,
        }
    }

    #[test]
    fn offsets_delay_the_right_speaker() {
        let mut group = Group::new("Test".into(), vec![member(0), member(120), member(40)]);
        assert_eq!(group.latency_offsets_usec(), vec![120_000, 0, 80_000]);
        group.members.iter_mut().for_each(|m| m.delay_ms = 0);
        assert_eq!(group.latency_offsets_usec(), vec![0, 0, 0]);
    }

    #[test]
    fn matches_outputs_by_address_then_name() {
        let output = |name: &str, address: Option<&str>| Member {
            sink_name: name.into(),
            label: String::new(),
            address: address.map(Into::into),
            delay_ms: 0,
        };
        let speaker = output("bluez_output.AA.1", Some("AA:BB:CC:DD:EE:FF"));
        // The Bluetooth address wins over a renamed output.
        assert!(speaker.same_output(&output("bluez_output.AA.2", Some("aa:bb:cc:dd:ee:ff"))));
        assert!(!speaker.same_output(&output("bluez_output.AA.1", Some("11:22:33:44:55:66"))));
        assert!(output("bluesync_1", None).same_output(&output("bluesync_1", None)));
        assert!(!output("bluesync_1", None).same_output(&output("bluesync_2", None)));
    }

    #[test]
    fn app_rules_replace_each_other() {
        let rule = |target: &str| AppRule {
            app_key: "fluxer".into(),
            app_name: "Fluxer".into(),
            icon: None,
            target: Member {
                sink_name: target.into(),
                label: target.into(),
                address: None,
                delay_ms: 0,
            },
        };
        let mut store = Store::default();
        store.set_app_rule(rule("headset"));
        store.set_app_rule(rule("speaker"));
        assert_eq!(store.app_rules.len(), 1);
        assert_eq!(
            store.app_rule("fluxer").unwrap().target.sink_name,
            "speaker"
        );
        store.remove_app_rule("fluxer");
        assert!(store.app_rule("fluxer").is_none());
    }

    #[test]
    fn old_files_get_defaults() {
        let json = r#"{"groups":[{"id":"a","name":"Salon","members":[
            {"sink_name":"bluez_output.X.1","label":"X"}]}]}"#;
        let store: Store = serde_json::from_str(json).unwrap();
        let group = &store.groups[0];
        assert!(!group.enabled);
        assert!(group.make_default && group.auto_activate);
        assert_eq!(group.members[0].delay_ms, 0);
        assert_eq!(store.window, WindowState::default());
        assert_eq!(store.language, None);
        assert!(store.app_rules.is_empty());
    }
}
