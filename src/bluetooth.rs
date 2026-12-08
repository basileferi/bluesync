// SPDX-License-Identifier: Apache-2.0
//! BlueZ client over the system D-Bus.
//!
//! Keeps a local mirror of the `org.bluez` object tree (adapters, devices and
//! batteries) and reports changes as [`BtEvent`]s.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream};

const BLUEZ: &str = "org.bluez";
const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const DEVICE_IFACE: &str = "org.bluez.Device1";
const BATTERY_IFACE: &str = "org.bluez.Battery1";
const RETRY_DELAY: Duration = Duration::from_secs(3);
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER_IFACE: &str = "org.freedesktop.DBus.ObjectManager";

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

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;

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

/// Handle to the BlueZ service. Cheap to clone.
#[derive(Clone)]
pub struct Bluetooth {
    conn: Connection,
}

impl Bluetooth {
    pub async fn connect() -> zbus::Result<Self> {
        Ok(Self {
            conn: Connection::system().await?,
        })
    }

    /// Streams the current state followed by every change, until the
    /// receiver is dropped.
    ///
    /// When the Bluetooth service is missing or stops, reports
    /// [`BtEvent::Unavailable`] and keeps retrying until it comes back.
    pub async fn watch(&self, sender: async_channel::Sender<BtEvent>) {
        let mut warned = false;
        loop {
            match self.watch_inner(&sender).await {
                Ok(()) => return,
                Err(err) => {
                    if !warned {
                        tracing::warn!("Bluetooth service unavailable: {err}");
                        warned = true;
                    }
                    if sender
                        .send(BtEvent::Unavailable(err.to_string()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            gtk::glib::timeout_future(RETRY_DELAY).await;
        }
    }

    async fn watch_inner(&self, sender: &async_channel::Sender<BtEvent>) -> zbus::Result<()> {
        let rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender(BLUEZ)?
            .build();
        let owner_rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .add_arg(BLUEZ)?
            .build();
        // Subscribe before the initial query so no change is missed.
        let mut stream = futures_util::stream::select(
            MessageStream::for_match_rule(rule, &self.conn, Some(256)).await?,
            MessageStream::for_match_rule(owner_rule, &self.conn, None).await?,
        );

        let reply = self
            .conn
            .call_method(
                Some(BLUEZ),
                "/",
                Some(OBJECT_MANAGER_IFACE),
                "GetManagedObjects",
                &(),
            )
            .await?;
        let mut tree: HashMap<OwnedObjectPath, Interfaces> = reply.body().deserialize()?;

        let mut mirror = Mirror::default();
        for (path, interfaces) in tree.drain() {
            mirror.objects.insert(path.to_string(), interfaces);
        }
        if sender
            .send(BtEvent::Adapter(mirror.adapter()))
            .await
            .is_err()
        {
            return Ok(());
        }
        for device in mirror.devices() {
            if sender.send(BtEvent::Device(device)).await.is_err() {
                return Ok(());
            }
        }

        while let Some(msg) = stream.next().await {
            let Ok(msg) = msg else { continue };
            let header = msg.header();
            let (Some(path), Some(iface), Some(member)) =
                (header.path(), header.interface(), header.member())
            else {
                continue;
            };
            let path = path.to_string();
            let events = match (iface.as_str(), member.as_str()) {
                ("org.freedesktop.DBus", "NameOwnerChanged") => {
                    let Ok((_, _, new_owner)) =
                        msg.body().deserialize::<(String, String, String)>()
                    else {
                        continue;
                    };
                    if !new_owner.is_empty() {
                        continue;
                    }
                    // The service stopped: forget everything and start over.
                    for device in mirror.devices() {
                        if sender
                            .send(BtEvent::DeviceRemoved(device.path))
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                    return Err(zbus::Error::Failure("the Bluetooth service stopped".into()));
                }
                (PROPERTIES_IFACE, "PropertiesChanged") => {
                    let Ok((iface, changed, invalidated)) =
                        msg.body()
                            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    else {
                        continue;
                    };
                    mirror.update_properties(&path, &iface, changed, &invalidated)
                }
                (OBJECT_MANAGER_IFACE, "InterfacesAdded") => {
                    let Ok((object, interfaces)) =
                        msg.body().deserialize::<(OwnedObjectPath, Interfaces)>()
                    else {
                        continue;
                    };
                    mirror.add_interfaces(object.as_str(), interfaces)
                }
                (OBJECT_MANAGER_IFACE, "InterfacesRemoved") => {
                    let Ok((object, interfaces)) =
                        msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>()
                    else {
                        continue;
                    };
                    mirror.remove_interfaces(object.as_str(), &interfaces)
                }
                _ => continue,
            };
            for event in events {
                if sender.send(event).await.is_err() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    async fn call(&self, path: &str, iface: &str, method: &str) -> Result<(), String> {
        self.conn
            .call_method(Some(BLUEZ), path, Some(iface), method, &())
            .await
            .map(drop)
            .or_else(ignore_harmless)
    }

    async fn set_property(
        &self,
        path: &str,
        iface: &str,
        name: &str,
        value: Value<'_>,
    ) -> Result<(), String> {
        self.conn
            .call_method(
                Some(BLUEZ),
                path,
                Some(PROPERTIES_IFACE),
                "Set",
                &(iface, name, value),
            )
            .await
            .map(drop)
            .map_err(|e| friendly_error(&e))
    }

    /// Turns the adapter on, lifting a software radio block if needed.
    pub async fn power_on(&self, adapter: &str) -> Result<(), String> {
        let first = self
            .set_property(adapter, ADAPTER_IFACE, "Powered", Value::from(true))
            .await;
        if first.is_ok() {
            return first;
        }
        // BlueZ refuses to power an adapter blocked by rfkill.
        if let Err(err) = unblock_bluetooth().await {
            tracing::warn!("could not unblock Bluetooth: {err}");
            return first;
        }
        // The kernel needs a moment to bring the radio back.
        gtk::glib::timeout_future(Duration::from_millis(800)).await;
        self.set_property(adapter, ADAPTER_IFACE, "Powered", Value::from(true))
            .await
    }

    pub async fn start_discovery(&self, adapter: &str) -> Result<(), String> {
        let filter: HashMap<&str, Value<'_>> =
            HashMap::from([("DuplicateData", Value::from(false))]);
        // A filter is optional; ignore adapters that refuse it.
        let _ = self
            .conn
            .call_method(
                Some(BLUEZ),
                adapter,
                Some(ADAPTER_IFACE),
                "SetDiscoveryFilter",
                &(filter,),
            )
            .await;
        self.call(adapter, ADAPTER_IFACE, "StartDiscovery").await
    }

    pub async fn stop_discovery(&self, adapter: &str) -> Result<(), String> {
        self.call(adapter, ADAPTER_IFACE, "StopDiscovery").await
    }

    /// Pairs (if needed), trusts and connects a device.
    pub async fn pair_and_connect(&self, device: &Device) -> Result<(), String> {
        if !device.paired {
            self.call(&device.path, DEVICE_IFACE, "Pair").await?;
        }
        if !device.trusted {
            // Trusted devices reconnect on their own; not fatal if refused.
            let _ = self
                .set_property(&device.path, DEVICE_IFACE, "Trusted", Value::from(true))
                .await;
        }
        // Some speakers need a moment between pairing and connecting.
        if !device.paired {
            gtk::glib::timeout_future(Duration::from_millis(500)).await;
        }
        self.call(&device.path, DEVICE_IFACE, "Connect").await
    }

    pub async fn disconnect(&self, device: &Device) -> Result<(), String> {
        self.call(&device.path, DEVICE_IFACE, "Disconnect").await
    }

    pub async fn forget(&self, device: &Device) -> Result<(), String> {
        let path = zbus::zvariant::ObjectPath::try_from(device.path.as_str())
            .map_err(|e| e.to_string())?;
        self.conn
            .call_method(
                Some(BLUEZ),
                device.adapter.as_str(),
                Some(ADAPTER_IFACE),
                "RemoveDevice",
                &(path,),
            )
            .await
            .map(drop)
            .map_err(|e| friendly_error(&e))
    }
}

/// Lifts the software block on Bluetooth radios.
///
/// Uses the GNOME settings daemon when available (it remembers the state and
/// works inside the Flatpak sandbox), and the kernel's `/dev/rfkill`
/// interface otherwise.
async fn unblock_bluetooth() -> std::io::Result<()> {
    if let Ok(session) = Connection::session().await {
        let gnome = session
            .call_method(
                Some("org.gnome.SettingsDaemon.Rfkill"),
                "/org/gnome/SettingsDaemon/Rfkill",
                Some(PROPERTIES_IFACE),
                "Set",
                &(
                    "org.gnome.SettingsDaemon.Rfkill",
                    "BluetoothAirplaneMode",
                    Value::from(false),
                ),
            )
            .await;
        if gnome.is_ok() {
            return Ok(());
        }
    }

    use std::io::Write;
    // struct rfkill_event { u32 idx; u8 type; u8 op; u8 soft; u8 hard; }
    const RFKILL_TYPE_BLUETOOTH: u8 = 2;
    const RFKILL_OP_CHANGE_ALL: u8 = 3;
    let event = [
        0,
        0,
        0,
        0,
        RFKILL_TYPE_BLUETOOTH,
        RFKILL_OP_CHANGE_ALL,
        0,
        0,
    ];
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/rfkill")?
        .write_all(&event)
}

/// Local copy of the BlueZ object tree.
#[derive(Default)]
struct Mirror {
    objects: HashMap<String, Interfaces>,
}

impl Mirror {
    fn adapter(&self) -> Option<Adapter> {
        let mut adapters: Vec<(&String, &HashMap<String, OwnedValue>)> = self
            .objects
            .iter()
            .filter_map(|(path, ifaces)| ifaces.get(ADAPTER_IFACE).map(|p| (path, p)))
            .collect();
        // Prefer a powered adapter, then the lowest path (hci0).
        adapters.sort_by_key(|(path, props)| (!get_bool(props, "Powered"), (*path).clone()));
        adapters.first().map(|(path, props)| Adapter {
            path: (*path).clone(),
            powered: get_bool(props, "Powered"),
            discovering: get_bool(props, "Discovering"),
        })
    }

    fn device(&self, path: &str) -> Option<Device> {
        let ifaces = self.objects.get(path)?;
        let props = ifaces.get(DEVICE_IFACE)?;
        let address = get_string(props, "Address").unwrap_or_default();
        let raw_name = get_string(props, "Name");
        let alias = get_string(props, "Alias");
        let name = alias
            .clone()
            .or_else(|| raw_name.clone())
            .unwrap_or_else(|| address.clone());
        let icon = get_string(props, "Icon");
        let class = props
            .get("Class")
            .and_then(|v| v.downcast_ref::<u32>().ok());
        let uuids: Vec<String> = props
            .get("UUIDs")
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| Vec::<String>::try_from(v).ok())
            .unwrap_or_default();
        Some(Device {
            path: path.to_owned(),
            adapter: get_object_path(props, "Adapter").unwrap_or_default(),
            is_audio: is_audio_device(icon.as_deref(), class, &uuids),
            has_name: raw_name.is_some() || alias.is_some_and(|a| a.replace('-', ":") != address),
            address,
            name,
            icon,
            paired: get_bool(props, "Paired") || get_bool(props, "Bonded"),
            trusted: get_bool(props, "Trusted"),
            connected: get_bool(props, "Connected"),
            battery: ifaces
                .get(BATTERY_IFACE)
                .and_then(|b| b.get("Percentage"))
                .and_then(|v| v.downcast_ref::<u8>().ok()),
        })
    }

    fn devices(&self) -> Vec<Device> {
        self.objects
            .keys()
            .filter_map(|path| self.device(path))
            .collect()
    }

    fn events_for(&self, path: &str, iface: &str) -> Vec<BtEvent> {
        match iface {
            ADAPTER_IFACE => vec![BtEvent::Adapter(self.adapter())],
            DEVICE_IFACE | BATTERY_IFACE => {
                self.device(path).map(BtEvent::Device).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn update_properties(
        &mut self,
        path: &str,
        iface: &str,
        changed: HashMap<String, OwnedValue>,
        invalidated: &[String],
    ) -> Vec<BtEvent> {
        let Some(props) = self
            .objects
            .get_mut(path)
            .and_then(|ifaces| ifaces.get_mut(iface))
        else {
            return Vec::new();
        };
        for key in invalidated {
            props.remove(key);
        }
        props.extend(changed);
        self.events_for(path, iface)
    }

    fn add_interfaces(&mut self, path: &str, interfaces: Interfaces) -> Vec<BtEvent> {
        let names: Vec<String> = interfaces.keys().cloned().collect();
        self.objects
            .entry(path.to_owned())
            .or_default()
            .extend(interfaces);
        let mut events = Vec::new();
        if names.iter().any(|n| n == ADAPTER_IFACE) {
            events.extend(self.events_for(path, ADAPTER_IFACE));
        }
        if names
            .iter()
            .any(|n| n == DEVICE_IFACE || n == BATTERY_IFACE)
        {
            events.extend(self.events_for(path, DEVICE_IFACE));
        }
        events
    }

    fn remove_interfaces(&mut self, path: &str, interfaces: &[String]) -> Vec<BtEvent> {
        let Some(ifaces) = self.objects.get_mut(path) else {
            return Vec::new();
        };
        for name in interfaces {
            ifaces.remove(name);
        }
        if ifaces.is_empty() {
            self.objects.remove(path);
        }
        let mut events = Vec::new();
        if interfaces.iter().any(|n| n == DEVICE_IFACE) {
            events.push(BtEvent::DeviceRemoved(path.to_owned()));
        } else if interfaces.iter().any(|n| n == BATTERY_IFACE) {
            events.extend(self.events_for(path, DEVICE_IFACE));
        }
        if interfaces.iter().any(|n| n == ADAPTER_IFACE) {
            events.push(BtEvent::Adapter(self.adapter()));
        }
        events
    }
}

fn get_bool(props: &HashMap<String, OwnedValue>, key: &str) -> bool {
    props
        .get(key)
        .and_then(|v| v.downcast_ref::<bool>().ok())
        .unwrap_or(false)
}

fn get_string(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|v| v.downcast_ref::<&str>().ok())
        .map(str::to_owned)
}

fn get_object_path(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|v| v.downcast_ref::<zbus::zvariant::ObjectPath<'_>>().ok())
        .map(|p| p.to_string())
}

/// Whether a device looks like something that can play audio.
pub fn is_audio_device(icon: Option<&str>, class: Option<u32>, uuids: &[String]) -> bool {
    icon.is_some_and(|i| i.starts_with("audio-"))
        || class.is_some_and(|c| (c >> 8) & 0x1f == MAJOR_CLASS_AUDIO)
        || uuids
            .iter()
            .any(|u| AUDIO_UUIDS.contains(&u.to_ascii_lowercase().as_str()))
}

/// "Already connected" and similar errors mean the goal is reached.
fn ignore_harmless(err: zbus::Error) -> Result<(), String> {
    match friendly_error(&err) {
        message if message.is_empty() => Ok(()),
        message => Err(message),
    }
}

fn friendly_error(err: &zbus::Error) -> String {
    if let zbus::Error::MethodError(name, detail, _) = err {
        let short = name.as_str().rsplit('.').next().unwrap_or_default();
        let message = match short {
            "AuthenticationFailed" | "AuthenticationRejected" | "AuthenticationCanceled" => {
                gettextrs::gettext("Pairing was rejected by the device")
            }
            "AuthenticationTimeout" | "ConnectionAttemptFailed" | "Timeout" | "NoReply" => {
                gettextrs::gettext("The device did not respond. Make sure it is on and nearby")
            }
            "AlreadyExists" | "AlreadyConnected" => return String::new(),
            "InProgress" => gettextrs::gettext("The operation is already in progress"),
            "NotReady" => gettextrs::gettext("Bluetooth is not ready"),
            "NotAvailable" | "NotSupported" => {
                gettextrs::gettext("This device does not support this operation")
            }
            _ => detail.clone().unwrap_or_else(|| short.to_owned()),
        };
        return message;
    }
    err.to_string()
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
