// SPDX-License-Identifier: Apache-2.0
//! Linux sound server backend.
//!
//! Bluesync talks to PipeWire through its PulseAudio-compatible protocol
//! (`pipewire-pulse`). Combined outputs are created with
//! `module-combine-sink`, which PipeWire implements on top of
//! `libpipewire-module-combine-stream`. Modules loaded this way live inside
//! the sound server, so a group keeps playing after the window is closed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use libpulse_binding as pulse;
use libpulse_glib_binding as pulse_glib;
use pulse::callbacks::ListResult;
use pulse::context::subscribe::InterestMaskSet;
use pulse::context::{Context, FlagSet as ContextFlags, State};
use pulse::proplist::{Proplist, properties};
use pulse::volume::{ChannelVolumes, Volume};

use super::{
    AudioEvent, GROUP_SINK_PREFIX, OutputHints, Sink, Snapshot, Stream, classify, group_sink_name,
};
use crate::config;
use crate::store::Group;

const INVALID_INDEX: u32 = u32::MAX;
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(40);

/// PulseAudio details of an output.
#[derive(Clone, Debug, PartialEq)]
pub struct SinkInfo {
    index: u32,
    card: Option<u32>,
    active_port: Option<String>,
    volume: ChannelVolumes,
    owner_module: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
struct CardPort {
    name: String,
    priority: u32,
    latency_offset_usec: i64,
}

#[derive(Clone, Debug, PartialEq)]
struct Card {
    index: u32,
    name: String,
    output_ports: Vec<CardPort>,
}

/// PulseAudio details of the whole server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotInfo {
    cards: HashMap<u32, Card>,
}

/// Card name and output port, the unit latency offsets apply to.
type PortKey = (String, String);

/// Card name and output port used by `sink`, for latency offsets.
fn port_for_sink(snapshot: &Snapshot, sink: &Sink) -> Option<PortKey> {
    let card = snapshot.native.cards.get(&sink.native.card?)?;
    let port = sink.native.active_port.clone().or_else(|| {
        card.output_ports
            .iter()
            .max_by_key(|p| p.priority)
            .map(|p| p.name.clone())
    })?;
    Some((card.name.clone(), port))
}

/// Handle to the sound server connection. Cheap to clone.
#[derive(Clone)]
pub struct Audio(Rc<Inner>);

struct Inner {
    mainloop: pulse_glib::Mainloop,
    context: RefCell<Option<Context>>,
    connected: Cell<bool>,
    last_state: Cell<Option<State>>,
    refresh_source: RefCell<Option<glib::SourceId>>,
    /// Latency offsets sent to the server and not confirmed yet.
    requested_offsets: RefCell<HashMap<PortKey, i64>>,
    /// Ports whose latency offset Bluesync changed, to reset them later.
    managed_ports: RefCell<HashSet<PortKey>>,
    on_event: Box<dyn Fn(AudioEvent)>,
}

impl Audio {
    /// Applications can be sent to a given output.
    pub const CAN_ROUTE_APPS: bool = true;

    pub fn new(on_event: impl Fn(AudioEvent) + 'static) -> Self {
        let mainloop =
            pulse_glib::Mainloop::new(None).expect("failed to create the PulseAudio GLib mainloop");
        let audio = Self(Rc::new(Inner {
            mainloop,
            context: RefCell::new(None),
            connected: Cell::new(false),
            last_state: Cell::new(None),
            refresh_source: RefCell::new(None),
            requested_offsets: RefCell::default(),
            managed_ports: RefCell::default(),
            on_event: Box::new(on_event),
        }));
        audio.connect();
        audio
    }

    pub fn is_connected(&self) -> bool {
        self.0.connected.get()
    }

    fn downgrade(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    fn upgrade(weak: &Weak<Inner>) -> Option<Self> {
        weak.upgrade().map(Self)
    }

    fn connect(&self) {
        let mut proplist = Proplist::new().expect("failed to create a proplist");
        let _ = proplist.set_str(properties::APPLICATION_NAME, "Bluesync");
        let _ = proplist.set_str(properties::APPLICATION_ID, config::APP_ID);
        let _ = proplist.set_str(properties::APPLICATION_ICON_NAME, config::APP_ID);

        let Some(mut context) = Context::new_with_proplist(&self.0.mainloop, "Bluesync", &proplist)
        else {
            tracing::error!("failed to create the PulseAudio context");
            return;
        };

        let weak = self.downgrade();
        context.set_state_callback(Some(Box::new(move || {
            // The callback may run while the context is borrowed, so defer.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(audio) = Self::upgrade(&weak) {
                    audio.on_state_changed();
                }
            });
        })));

        if let Err(err) =
            context.connect(None, ContextFlags::NOFAIL | ContextFlags::NOAUTOSPAWN, None)
        {
            tracing::warn!("could not connect to the sound server: {err}");
        }
        self.0.context.replace(Some(context));
    }

    fn on_state_changed(&self) {
        let state = match self.0.context.borrow().as_ref() {
            Some(ctx) => ctx.get_state(),
            None => return,
        };
        // Several deferred callbacks can observe the same final state.
        if self.0.last_state.replace(Some(state)) == Some(state) {
            return;
        }
        match state {
            State::Ready => {
                tracing::info!("connected to the sound server");
                self.0.connected.set(true);
                self.subscribe();
                (self.0.on_event)(AudioEvent::Connected);
                self.refresh_now();
            }
            State::Failed | State::Terminated => {
                tracing::warn!("sound server connection lost, retrying");
                let was_connected = self.0.connected.replace(false);
                self.0.last_state.set(None);
                self.0.requested_offsets.borrow_mut().clear();
                if let Some(mut ctx) = self.0.context.take() {
                    ctx.set_state_callback(None);
                    ctx.set_subscribe_callback(None);
                    ctx.disconnect();
                }
                if was_connected {
                    (self.0.on_event)(AudioEvent::Disconnected);
                }
                let weak = self.downgrade();
                glib::timeout_add_local_once(RECONNECT_DELAY, move || {
                    if let Some(audio) = Self::upgrade(&weak) {
                        audio.connect();
                    }
                });
            }
            _ => {}
        }
    }

    fn subscribe(&self) {
        let mut guard = self.0.context.borrow_mut();
        let Some(ctx) = guard.as_mut() else { return };
        let weak = self.downgrade();
        ctx.set_subscribe_callback(Some(Box::new(move |_, _, _| {
            if let Some(audio) = Self::upgrade(&weak) {
                audio.schedule_refresh();
            }
        })));
        ctx.subscribe(
            InterestMaskSet::SINK
                | InterestMaskSet::SINK_INPUT
                | InterestMaskSet::CARD
                | InterestMaskSet::SERVER,
            |_| {},
        );
    }

    /// Coalesces bursts of server events into a single refresh.
    fn schedule_refresh(&self) {
        if self.0.refresh_source.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(REFRESH_DEBOUNCE, move || {
            if let Some(audio) = Self::upgrade(&weak) {
                audio.0.refresh_source.take();
                audio.refresh_now();
            }
        });
        self.0.refresh_source.replace(Some(id));
    }

    fn refresh_now(&self) {
        let guard = self.0.context.borrow();
        let Some(ctx) = guard.as_ref() else { return };
        let introspect = ctx.introspect();

        struct Pending {
            snapshot: RefCell<Snapshot>,
            /// Streams with the index of their output.
            streams: RefCell<Vec<(Stream, u32)>>,
            remaining: Cell<u8>,
            audio: Weak<Inner>,
        }
        impl Pending {
            fn done(&self) {
                self.remaining.set(self.remaining.get() - 1);
                if self.remaining.get() > 0 {
                    return;
                }
                let mut snapshot = self.snapshot.take();
                snapshot.streams = self
                    .streams
                    .take()
                    .into_iter()
                    .map(|(mut stream, index)| {
                        stream.sink = snapshot
                            .sinks
                            .iter()
                            .find(|s| s.native.index == index)
                            .map(|s| s.name.clone());
                        stream
                    })
                    .collect();
                if let Some(audio) = Audio::upgrade(&self.audio) {
                    (audio.0.on_event)(AudioEvent::Updated(snapshot));
                }
            }
        }
        let pending = Rc::new(Pending {
            snapshot: RefCell::default(),
            streams: RefCell::default(),
            remaining: Cell::new(4),
            audio: self.downgrade(),
        });

        let p = pending.clone();
        introspect.get_sink_input_info_list(move |result| match result {
            ListResult::Item(info) => {
                if let Some(stream) = stream_from_info(info) {
                    p.streams.borrow_mut().push((stream, info.sink));
                }
            }
            ListResult::End | ListResult::Error => p.done(),
        });

        let p = pending.clone();
        introspect.get_sink_info_list(move |result| match result {
            ListResult::Item(info) => p.snapshot.borrow_mut().sinks.push(sink_from_info(info)),
            ListResult::End | ListResult::Error => p.done(),
        });

        let p = pending.clone();
        introspect.get_card_info_list(move |result| match result {
            ListResult::Item(info) => {
                let card = Card {
                    index: info.index,
                    name: info.name.as_deref().unwrap_or_default().to_owned(),
                    output_ports: info
                        .ports
                        .iter()
                        .filter(|p| p.direction.contains(pulse::direction::FlagSet::OUTPUT))
                        .map(|p| CardPort {
                            name: p.name.as_deref().unwrap_or_default().to_owned(),
                            priority: p.priority,
                            latency_offset_usec: p.latency_offset,
                        })
                        .collect(),
                };
                p.snapshot
                    .borrow_mut()
                    .native
                    .cards
                    .insert(card.index, card);
            }
            ListResult::End | ListResult::Error => p.done(),
        });

        let p = pending;
        introspect.get_server_info(move |info| {
            p.snapshot.borrow_mut().default_sink =
                info.default_sink_name.as_deref().map(str::to_owned);
            p.done();
        });
    }

    /// Creates a combined output. `callback` receives the module index, or
    /// `None` when the server refused to load the module.
    pub fn load_group(
        &self,
        group_id: &str,
        description: &str,
        sinks: &[String],
        callback: impl FnOnce(Option<u32>) + 'static,
    ) {
        let args = combine_sink_args(group_id, description, sinks);
        tracing::info!("loading module-combine-sink {args}");
        let mut guard = self.0.context.borrow_mut();
        let Some(ctx) = guard.as_mut() else {
            callback(None);
            return;
        };
        let mut callback = Some(callback);
        ctx.introspect()
            .load_module("module-combine-sink", &args, move |index| {
                if let Some(cb) = callback.take() {
                    cb((index != INVALID_INDEX).then_some(index));
                }
            });
    }

    /// Removes the combined output of a group. Returns `false` when there
    /// was nothing to remove.
    pub fn unload_group(&self, sink: &Sink) -> bool {
        let Some(index) = sink.native.owner_module else {
            return false;
        };
        let mut guard = self.0.context.borrow_mut();
        let Some(ctx) = guard.as_mut() else {
            return false;
        };
        tracing::info!("unloading {} (module {index})", sink.name);
        ctx.introspect().unload_module(index, move |ok| {
            if !ok {
                tracing::warn!("failed to unload module {index}");
            }
        });
        true
    }

    pub fn set_default_sink(&self, name: &str) {
        if let Some(ctx) = self.0.context.borrow_mut().as_mut() {
            ctx.set_default_sink(name, |_| {});
        }
    }

    /// Sends a stream to the output called `sink`. Moving it to the default
    /// output makes it follow the default again.
    pub fn move_stream(&self, id: u32, sink: &str) {
        tracing::info!("moving stream {id} to {sink}");
        if let Some(ctx) = self.0.context.borrow_mut().as_mut() {
            ctx.introspect().move_sink_input_by_name(
                id,
                sink,
                Some(Box::new(move |ok| {
                    if !ok {
                        tracing::warn!("could not move stream {id}");
                    }
                })),
            );
        }
    }

    pub fn set_stream_muted(&self, id: u32, muted: bool) {
        if let Some(ctx) = self.0.context.borrow_mut().as_mut() {
            ctx.introspect().set_sink_input_mute(id, muted, None);
        }
    }

    pub fn set_sink_volume(&self, sink: &Sink, fraction: f64) {
        let mut volumes = sink.native.volume;
        let target = (fraction.clamp(0.0, 1.0) * f64::from(Volume::NORMAL.0)).round() as u32;
        volumes.scale(Volume(target));
        if let Some(ctx) = self.0.context.borrow_mut().as_mut() {
            ctx.introspect()
                .set_sink_volume_by_index(sink.native.index, &volumes, None);
        }
    }

    /// Resets the delays of every member of `groups`, including ones set
    /// by an earlier session.
    pub fn clear_delays(&self, snapshot: &Snapshot, groups: &[Group]) {
        {
            let mut managed = self.0.managed_ports.borrow_mut();
            for member in groups.iter().flat_map(|g| &g.members) {
                if let Some(key) = snapshot
                    .member_sink(member)
                    .and_then(|sink| port_for_sink(snapshot, sink))
                {
                    managed.insert(key);
                }
            }
        }
        self.apply_delays(snapshot, &[]);
    }

    /// Applies the per-speaker delays of running groups and clears them on
    /// speakers that no longer need one.
    ///
    /// Delays are set as the latency offset of each speaker's card port, see
    /// [`Group::latency_offsets_usec`].
    pub fn apply_delays(&self, snapshot: &Snapshot, groups: &[Group]) {
        let mut desired: HashMap<PortKey, i64> = self
            .0
            .managed_ports
            .borrow()
            .iter()
            .map(|key| (key.clone(), 0))
            .collect();
        for group in groups {
            let running = snapshot.sink_by_name(&group_sink_name(&group.id)).is_some();
            for (member, offset) in group.members.iter().zip(group.latency_offsets_usec()) {
                let Some(key) = snapshot
                    .member_sink(member)
                    .and_then(|sink| port_for_sink(snapshot, sink))
                else {
                    continue;
                };
                let entry = desired.entry(key).or_insert(0);
                if running {
                    *entry = (*entry).max(offset);
                }
            }
        }

        let mut requested = self.0.requested_offsets.borrow_mut();
        for (key, want) in desired {
            let current = snapshot
                .native
                .cards
                .values()
                .find(|c| c.name == key.0)
                .and_then(|c| c.output_ports.iter().find(|p| p.name == key.1))
                .map(|p| p.latency_offset_usec);
            let Some(current) = current else { continue };
            if current == want {
                requested.remove(&key);
                continue;
            }
            // Do not insist if the server keeps refusing a value.
            if requested.get(&key) == Some(&want) {
                continue;
            }
            tracing::debug!("latency offset {}:{} {current} -> {want} µs", key.0, key.1);
            if let Some(ctx) = self.0.context.borrow_mut().as_mut() {
                ctx.introspect()
                    .set_port_latency_offset(&key.0, &key.1, want, None);
            }
            if want != 0 {
                self.0.managed_ports.borrow_mut().insert(key.clone());
            }
            requested.insert(key, want);
        }
    }
}

fn sink_from_info(info: &pulse::context::introspect::SinkInfo<'_>) -> Sink {
    let name = info.name.as_deref().unwrap_or_default().to_owned();
    let bluetooth_address = info
        .proplist
        .get_str("api.bluez5.address")
        .or_else(|| address_from_sink_name(&name));
    let active_port = info
        .active_port
        .as_ref()
        .and_then(|p| p.name.as_deref().map(str::to_owned));
    let bus = info.proplist.get_str("device.bus");
    let form_factor = info.proplist.get_str("device.form_factor");
    let (kind, icon) = classify(&OutputHints {
        bluetooth: bluetooth_address.is_some(),
        name: &name,
        bus: bus.as_deref(),
        form_factor: form_factor.as_deref(),
        port: active_port.as_deref(),
    });
    let other_ports = info
        .ports
        .iter()
        .filter(|p| p.name.as_deref() != active_port.as_deref())
        .filter_map(|p| p.description.as_deref().map(str::to_owned))
        .collect();
    Sink {
        description: info
            .description
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| name.clone()),
        name,
        bluetooth_address,
        kind,
        icon,
        other_ports,
        volume: f64::from(info.volume.avg().0) / f64::from(Volume::NORMAL.0),
        codec: info.proplist.get_str("api.bluez5.codec"),
        native: SinkInfo {
            index: info.index,
            card: info.card,
            active_port,
            volume: info.volume,
            owner_module: info.owner_module,
        },
    }
}

/// An application's stream, or `None` for streams that are not an
/// application's: group internals, event sounds and Bluesync itself.
fn stream_from_info(info: &pulse::context::introspect::SinkInputInfo<'_>) -> Option<Stream> {
    let props = &info.proplist;
    let node = props.get_str("node.name").unwrap_or_default();
    let internal = info.owner_module.is_some()
        || props.get_str("pulse.module.id").is_some()
        || node.contains(GROUP_SINK_PREFIX);
    let ours = props.get_str(properties::APPLICATION_ID).as_deref() == Some(config::APP_ID);
    let event = props.get_str(properties::MEDIA_ROLE).as_deref() == Some("event");
    if internal || ours || event {
        return None;
    }
    let binary = props.get_str(properties::APPLICATION_PROCESS_BINARY);
    let app = props
        .get_str(properties::APPLICATION_NAME)
        .or_else(|| binary.clone())
        .or_else(|| props.get_str(properties::MEDIA_NAME))
        .unwrap_or_else(|| info.name.as_deref().unwrap_or_default().to_owned());
    Some(Stream {
        id: info.index,
        app_key: binary.unwrap_or_else(|| app.clone()),
        app,
        icon: props.get_str(properties::APPLICATION_ICON_NAME),
        sink: None,
        muted: info.mute,
    })
}

/// Extracts the address from names like `bluez_output.58_18_62_18_B4_25.1`.
pub fn address_from_sink_name(name: &str) -> Option<String> {
    let rest = name.strip_prefix("bluez_output.")?;
    let raw = rest.split('.').next()?;
    let parts: Vec<&str> = raw.split('_').collect();
    let valid = parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
    valid.then(|| parts.join(":").to_ascii_uppercase())
}

/// Builds the `module-combine-sink` argument string.
///
/// The description is quoted twice (outer double quotes for the module
/// argument, inner single quotes for the property list), so quote and
/// backslash characters are removed from user input.
///
/// `node.virtual=false` makes the group a regular output: KDE Plasma hides
/// virtual outputs from its sound settings unless asked to show them.
pub fn combine_sink_args(group_id: &str, description: &str, sinks: &[String]) -> String {
    let description: String = description
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\') && !c.is_control())
        .collect();
    format!(
        "sink_name={GROUP_SINK_PREFIX}{group_id} \
         sink_properties=\"device.description='{description}' device.icon_name='audio-speakers' \
         node.virtual=false\" \
         sinks={} latency_compensate=true",
        sinks.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bluetooth_sink_names() {
        assert_eq!(
            address_from_sink_name("bluez_output.58_18_62_18_B4_25.1").as_deref(),
            Some("58:18:62:18:B4:25")
        );
        assert_eq!(
            address_from_sink_name("bluez_output.e4_58_bc_3e_4b_8c.a2dp-sink").as_deref(),
            Some("E4:58:BC:3E:4B:8C")
        );
        assert_eq!(address_from_sink_name("alsa_output.pci-0000.hdmi"), None);
        assert_eq!(address_from_sink_name("bluez_output.zz.1"), None);
    }

    #[test]
    fn builds_combine_args_with_sanitized_description() {
        let args = combine_sink_args(
            "abc",
            "Salon \"côté\" l'été",
            &["a.1".to_owned(), "b.1".to_owned()],
        );
        assert_eq!(
            args,
            "sink_name=bluesync_abc \
             sink_properties=\"device.description='Salon côté lété' device.icon_name='audio-speakers' \
             node.virtual=false\" \
             sinks=a.1,b.1 latency_compensate=true"
        );
    }
}
