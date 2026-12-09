// SPDX-License-Identifier: Apache-2.0
//! macOS sound server backend (Core Audio).
//!
//! A group is a public multi-output device (a "stacked" aggregate device)
//! whose UID is the group's output name. Public aggregate devices are
//! persistent, so like on Linux a group keeps playing after Bluesync quits.
//!
//! Core Audio calls are synchronous and cheap, so they run on the main
//! thread. Change notifications arrive on a Core Audio thread and are
//! forwarded to the main loop through a channel.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_void};
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use objc2_core_audio::{
    AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice,
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
    AudioObjectHasProperty, AudioObjectID, AudioObjectIsPropertySettable,
    AudioObjectPropertyAddress, AudioObjectRemovePropertyListener, AudioObjectSetPropertyData,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
    kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceSubDeviceListKey, kAudioAggregateDeviceUIDKey,
    kAudioDevicePropertyDeviceUID, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertyStreams, kAudioDevicePropertyTransportType,
    kAudioDevicePropertyVolumeScalar, kAudioDeviceTransportTypeAggregate,
    kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
    kAudioDeviceTransportTypeBuiltIn, kAudioDeviceTransportTypeDisplayPort,
    kAudioDeviceTransportTypeHDMI, kAudioDeviceTransportTypeUSB,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyName, kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioSubDeviceClassID,
    kAudioSubDeviceDriftCompensationKey, kAudioSubDevicePropertyExtraLatency,
    kAudioSubDeviceUIDKey,
};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};

use super::{
    AudioEvent, GROUP_SINK_PREFIX, OutputHints, OutputKind, Sink, Snapshot, classify,
    group_sink_name,
};
use crate::store::Group;

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(40);
/// Extra latency changes smaller than this (in frames) are not worth applying.
const LATENCY_TOLERANCE: f64 = 0.5;

/// Core Audio details of an output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SinkInfo {
    id: AudioObjectID,
    sample_rate: f64,
    /// Members of a Bluesync group: device UID, sub-device object and its
    /// current extra latency in frames.
    sub_devices: Vec<SubDevice>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct SubDevice {
    uid: String,
    object: AudioObjectID,
    extra_latency: f64,
}

/// Core Audio details of the whole system.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotInfo;

/// Handle to the sound server. Cheap to clone.
#[derive(Clone)]
pub struct Audio(Rc<Inner>);

struct Inner {
    connected: Cell<bool>,
    refresh_source: RefCell<Option<glib::SourceId>>,
    /// Where Core Audio threads report changes. Boxed so its address stays
    /// valid as listener client data; freed after the listeners are removed.
    notifier: *mut async_channel::Sender<()>,
    /// Listeners to remove on drop.
    listeners: RefCell<Vec<(AudioObjectID, AudioObjectPropertyAddress)>>,
    /// Objects whose volume is already watched.
    watched_volumes: RefCell<HashSet<AudioObjectID>>,
    /// Extra latencies sent and not confirmed yet, by sub-device object.
    requested_latency: RefCell<HashMap<AudioObjectID, f64>>,
    on_event: Box<dyn Fn(AudioEvent)>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        for (object, address) in self.listeners.take() {
            let mut address = address;
            // SAFETY: removes the listener added with the same arguments.
            unsafe {
                AudioObjectRemovePropertyListener(
                    object,
                    NonNull::from(&mut address),
                    Some(on_property_changed),
                    self.notifier.cast(),
                );
            }
        }
        // SAFETY: no listener refers to the sender any more.
        drop(unsafe { Box::from_raw(self.notifier) });
    }
}

impl Audio {
    /// macOS sends every application to the default output; choosing one per
    /// application would need a virtual audio driver.
    pub const CAN_ROUTE_APPS: bool = false;

    pub fn new(on_event: impl Fn(AudioEvent) + 'static) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        let audio = Self(Rc::new(Inner {
            connected: Cell::new(false),
            refresh_source: RefCell::new(None),
            notifier: Box::into_raw(Box::new(sender)),
            listeners: RefCell::default(),
            watched_volumes: RefCell::default(),
            requested_latency: RefCell::default(),
            on_event: Box::new(on_event),
        }));

        let weak = Rc::downgrade(&audio.0);
        glib::spawn_future_local(async move {
            while receiver.recv().await.is_ok() {
                match weak.upgrade() {
                    Some(inner) => Audio(inner).schedule_refresh(),
                    None => break,
                }
            }
        });

        audio.listen(SYSTEM, global(kAudioHardwarePropertyDevices));
        audio.listen(SYSTEM, global(kAudioHardwarePropertyDefaultOutputDevice));

        // Report the connection from the main loop, like the Linux backend.
        let weak = Rc::downgrade(&audio.0);
        glib::idle_add_local_once(move || {
            if let Some(inner) = weak.upgrade() {
                let audio = Audio(inner);
                tracing::info!("using Core Audio");
                audio.0.connected.set(true);
                (audio.0.on_event)(AudioEvent::Connected);
                audio.refresh_now();
            }
        });
        audio
    }

    pub fn is_connected(&self) -> bool {
        self.0.connected.get()
    }

    fn listen(&self, object: AudioObjectID, address: AudioObjectPropertyAddress) {
        let mut addr = address;
        // SAFETY: the client data outlives the listener, see `Drop`.
        let status = unsafe {
            AudioObjectAddPropertyListener(
                object,
                NonNull::from(&mut addr),
                Some(on_property_changed),
                self.0.notifier.cast(),
            )
        };
        if status == 0 {
            self.0.listeners.borrow_mut().push((object, address));
        } else {
            tracing::warn!(
                "could not watch property {:#x} of object {object}: {status}",
                address.mSelector
            );
        }
    }

    /// Coalesces bursts of change notifications into a single refresh.
    fn schedule_refresh(&self) {
        if self.0.refresh_source.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(REFRESH_DEBOUNCE, move || {
            if let Some(inner) = weak.upgrade() {
                inner.refresh_source.take();
                Audio(inner).refresh_now();
            }
        });
        self.0.refresh_source.replace(Some(id));
    }

    fn refresh_now(&self) {
        let snapshot = read_snapshot();
        // Watch the volume of new outputs, so the sliders follow changes
        // made elsewhere (keyboard keys, Control Center).
        for sink in &snapshot.sinks {
            let id = sink.native.id;
            if self.0.watched_volumes.borrow_mut().insert(id) {
                for element in volume_elements(id) {
                    self.listen(id, output(kAudioDevicePropertyVolumeScalar, element));
                }
            }
        }
        (self.0.on_event)(AudioEvent::Updated(snapshot));
    }

    /// Creates a multi-output device. `callback` receives the device id, or
    /// `None` when Core Audio refused to create it.
    pub fn load_group(
        &self,
        group_id: &str,
        description: &str,
        sinks: &[String],
        callback: impl FnOnce(Option<u32>) + 'static,
    ) {
        let rates: Vec<f64> = sinks
            .iter()
            .map(|uid| {
                device_for_uid(uid)
                    .and_then(|id| get::<f64>(id, global(kAudioDevicePropertyNominalSampleRate)))
                    .unwrap_or(0.0)
            })
            .collect();
        let main = choose_main(&rates);
        let uid = group_sink_name(group_id);
        tracing::info!(
            "creating multi-output device {uid} ({description}) with {sinks:?}, rates {rates:?}, main {}",
            sinks.get(main).map(String::as_str).unwrap_or_default()
        );

        let description = aggregate_description(&uid, description, sinks, main);
        let mut device: AudioObjectID = 0;
        // SAFETY: valid dictionary and output pointer.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(description.as_opaque(), NonNull::from(&mut device))
        };
        if status == 0 && device != 0 {
            callback(Some(device));
        } else {
            tracing::warn!("could not create the multi-output device: {status}");
            callback(None);
        }
        self.schedule_refresh();
    }

    /// Removes the multi-output device of a group. Returns `false` when there
    /// was nothing to remove.
    pub fn unload_group(&self, sink: &Sink) -> bool {
        if sink.group_id().is_none() {
            return false;
        }
        tracing::info!("removing multi-output device {}", sink.name);
        // SAFETY: plain call with a device id.
        let status = unsafe { AudioHardwareDestroyAggregateDevice(sink.native.id) };
        if status != 0 {
            tracing::warn!("could not remove {}: {status}", sink.name);
            return false;
        }
        self.schedule_refresh();
        true
    }

    pub fn set_default_sink(&self, name: &str) {
        let Some(device) = device_for_uid(name) else {
            tracing::warn!("cannot make {name} the default output: not found");
            return;
        };
        if !set(
            SYSTEM,
            global(kAudioHardwarePropertyDefaultOutputDevice),
            device,
        ) {
            tracing::warn!("could not make {name} the default output");
        }
    }

    /// Sets the volume of an output. Multi-output devices have no volume of
    /// their own, so a group's volume is applied to each of its members.
    /// Delays live in the group devices and go away with them.
    pub fn clear_delays(&self, _snapshot: &Snapshot, _groups: &[Group]) {}

    /// Not supported, see [`Self::CAN_ROUTE_APPS`].
    pub fn move_stream(&self, _id: u32, _sink: &str) {}

    /// Not supported, see [`Self::CAN_ROUTE_APPS`].
    pub fn set_stream_muted(&self, _id: u32, _muted: bool) {}

    pub fn set_sink_volume(&self, sink: &Sink, fraction: f64) {
        let fraction = fraction.clamp(0.0, 1.0) as f32;
        if sink.group_id().is_some() {
            for sub in &sink.native.sub_devices {
                if let Some(device) = device_for_uid(&sub.uid) {
                    set_device_volume(device, fraction);
                }
            }
        } else {
            set_device_volume(sink.native.id, fraction);
        }
    }

    /// Applies the per-speaker delays of running groups as the extra latency
    /// of each sub-device, see [`Group::latency_offsets_usec`].
    pub fn apply_delays(&self, snapshot: &Snapshot, groups: &[Group]) {
        let mut requested = self.0.requested_latency.borrow_mut();
        for group in groups {
            let Some(aggregate) = snapshot.sink_by_name(&group_sink_name(&group.id)) else {
                continue;
            };
            let rate = aggregate.native.sample_rate;
            if rate <= 0.0 {
                continue;
            }
            for (member, offset_usec) in group.members.iter().zip(group.latency_offsets_usec()) {
                let Some(uid) = snapshot.member_sink(member).map(|s| s.name.as_str()) else {
                    continue;
                };
                let Some(sub) = aggregate.native.sub_devices.iter().find(|s| s.uid == uid) else {
                    continue;
                };
                let want = offset_usec as f64 * rate / 1_000_000.0;
                if (sub.extra_latency - want).abs() < LATENCY_TOLERANCE {
                    requested.remove(&sub.object);
                    continue;
                }
                // Do not insist if Core Audio keeps refusing a value.
                if requested
                    .get(&sub.object)
                    .is_some_and(|r| (r - want).abs() < LATENCY_TOLERANCE)
                {
                    continue;
                }
                tracing::debug!(
                    "extra latency of {uid} in {}: {} -> {want} frames",
                    aggregate.name,
                    sub.extra_latency
                );
                if !set(
                    sub.object,
                    global(kAudioSubDevicePropertyExtraLatency),
                    want,
                ) {
                    tracing::warn!("could not set the delay of {uid}");
                }
                requested.insert(sub.object, want);
            }
        }
    }
}

/// Called by Core Audio on one of its own threads.
unsafe extern "C-unwind" fn on_property_changed(
    _object: AudioObjectID,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    client_data: *mut c_void,
) -> i32 {
    // SAFETY: the client data is the sender owned by `Inner`, which removes
    // its listeners before freeing it.
    let sender = unsafe { &*client_data.cast::<async_channel::Sender<()>>() };
    let _ = sender.try_send(());
    0
}

fn read_snapshot() -> Snapshot {
    let default_id: Option<AudioObjectID> =
        get(SYSTEM, global(kAudioHardwarePropertyDefaultOutputDevice));
    let mut snapshot = Snapshot::default();
    for id in get_array::<AudioObjectID>(SYSTEM, global(kAudioHardwarePropertyDevices), None) {
        if let Some(sink) = read_sink(id) {
            if Some(id) == default_id {
                snapshot.default_sink = Some(sink.name.clone());
            }
            snapshot.sinks.push(sink);
        }
    }
    snapshot
}

fn read_sink(id: AudioObjectID) -> Option<Sink> {
    let streams = get_size(
        id,
        output(kAudioDevicePropertyStreams, kAudioObjectPropertyElementMain),
    );
    if streams == 0 {
        return None; // Input only.
    }
    let uid = get_string(id, global(kAudioDevicePropertyDeviceUID))?;
    let transport: u32 = get(id, global(kAudioDevicePropertyTransportType)).unwrap_or(0);
    let is_group = uid.starts_with(GROUP_SINK_PREFIX);
    // Aggregate devices cannot contain other aggregate devices.
    if transport == kAudioDeviceTransportTypeAggregate && !is_group {
        return None;
    }
    let description =
        get_string(id, global(kAudioObjectPropertyName)).unwrap_or_else(|| uid.clone());
    let is_bluetooth = [
        kAudioDeviceTransportTypeBluetooth,
        kAudioDeviceTransportTypeBluetoothLE,
    ]
    .contains(&transport);
    let bluetooth_address = is_bluetooth.then(|| address_from_uid(&uid)).flatten();
    let (kind, icon) = output_kind(transport, is_bluetooth);
    let sub_devices = if is_group {
        read_sub_devices(id)
    } else {
        Vec::new()
    };
    let volume = if is_group {
        // A multi-output device has no volume: show its loudest member.
        sub_devices
            .iter()
            .filter_map(|s| device_for_uid(&s.uid).and_then(device_volume))
            .fold(None, |max: Option<f32>, v| {
                Some(max.map_or(v, |m| m.max(v)))
            })
    } else {
        device_volume(id)
    };
    Some(Sink {
        name: uid,
        description,
        bluetooth_address,
        kind,
        icon,
        other_ports: Vec::new(),
        volume: f64::from(volume.unwrap_or(1.0)),
        codec: None,
        native: SinkInfo {
            id,
            sample_rate: get(id, global(kAudioDevicePropertyNominalSampleRate)).unwrap_or(0.0),
            sub_devices,
        },
    })
}

fn output_kind(transport: u32, is_bluetooth: bool) -> (OutputKind, &'static str) {
    if transport == kAudioDeviceTransportTypeHDMI
        || transport == kAudioDeviceTransportTypeDisplayPort
    {
        return (OutputKind::Hdmi, "video-display-symbolic");
    }
    if transport == kAudioDeviceTransportTypeBuiltIn {
        return (OutputKind::Speakers, "audio-speakers-symbolic");
    }
    let usb = transport == kAudioDeviceTransportTypeUSB;
    classify(&OutputHints {
        bluetooth: is_bluetooth,
        bus: usb.then_some("usb"),
        ..Default::default()
    })
}

fn read_sub_devices(aggregate: AudioObjectID) -> Vec<SubDevice> {
    let class = kAudioSubDeviceClassID;
    let qualifier = (
        size_of_val(&class) as u32,
        ptr::from_ref(&class).cast::<c_void>(),
    );
    get_array::<AudioObjectID>(
        aggregate,
        global(kAudioObjectPropertyOwnedObjects),
        Some(qualifier),
    )
    .into_iter()
    .filter_map(|object| {
        Some(SubDevice {
            uid: get_string(object, global(kAudioDevicePropertyDeviceUID))?,
            object,
            extra_latency: get(object, global(kAudioSubDevicePropertyExtraLatency)).unwrap_or(0.0),
        })
    })
    .collect()
}

/// Volume elements of a device: the main element when it has one, the left
/// and right channels otherwise (common on Bluetooth devices).
fn volume_elements(device: AudioObjectID) -> Vec<u32> {
    let has = |element| has_property(device, output(kAudioDevicePropertyVolumeScalar, element));
    if has(kAudioObjectPropertyElementMain) {
        vec![kAudioObjectPropertyElementMain]
    } else {
        [1, 2].into_iter().filter(|&e| has(e)).collect()
    }
}

fn device_volume(device: AudioObjectID) -> Option<f32> {
    let values: Vec<f32> = volume_elements(device)
        .into_iter()
        .filter_map(|e| get(device, output(kAudioDevicePropertyVolumeScalar, e)))
        .collect();
    (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
}

fn set_device_volume(device: AudioObjectID, value: f32) {
    for element in volume_elements(device) {
        let address = output(kAudioDevicePropertyVolumeScalar, element);
        if is_settable(device, address) && !set(device, address, value) {
            tracing::warn!("could not set the volume of device {device}");
        }
    }
}

fn device_for_uid(uid: &str) -> Option<AudioObjectID> {
    let uid = CFString::from_str(uid);
    let pointer: *const CFString = &*uid;
    let qualifier = (
        size_of::<*const CFString>() as u32,
        ptr::from_ref(&pointer).cast::<c_void>(),
    );
    let mut device: AudioObjectID = 0;
    let mut size = size_of::<AudioObjectID>() as u32;
    let mut address = global(kAudioHardwarePropertyTranslateUIDToDevice);
    // SAFETY: the qualifier is a CFStringRef, the output an AudioObjectID.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM,
            NonNull::from(&mut address),
            qualifier.0,
            qualifier.1,
            NonNull::from(&mut size),
            NonNull::from(&mut device).cast(),
        )
    };
    (status == 0 && device != 0).then_some(device)
}

/// Describes a multi-output device. Every member except the main one, which
/// provides the clock, gets drift compensation.
fn aggregate_description(
    uid: &str,
    name: &str,
    members: &[String],
    main: usize,
) -> CFRetained<CFDictionary<CFString, CFType>> {
    let one = CFNumber::new_i32(1);
    let zero = CFNumber::new_i32(0);
    let sub_devices: Vec<CFRetained<CFDictionary<CFString, CFType>>> = members
        .iter()
        .enumerate()
        .map(|(index, member)| {
            let member = CFString::from_str(member);
            let mut keys = vec![key(kAudioSubDeviceUIDKey)];
            let mut values: Vec<&CFType> = vec![cf(&*member)];
            if index != main {
                keys.push(key(kAudioSubDeviceDriftCompensationKey));
                values.push(cf(&*one));
            }
            let keys: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
            CFDictionary::from_slices(&keys, &values)
        })
        .collect();
    let sub_devices = CFArray::from_retained_objects(&sub_devices);
    let uid = CFString::from_str(uid);
    let name = CFString::from_str(name);
    let main_uid = CFString::from_str(members.get(main).map(String::as_str).unwrap_or_default());

    let keys = [
        key(kAudioAggregateDeviceUIDKey),
        key(kAudioAggregateDeviceNameKey),
        key(kAudioAggregateDeviceSubDeviceListKey),
        key(kAudioAggregateDeviceMainSubDeviceKey),
        key(kAudioAggregateDeviceIsStackedKey),
        key(kAudioAggregateDeviceIsPrivateKey),
    ];
    let values: [&CFType; 6] = [
        cf(&*uid),
        cf(&*name),
        cf(&*sub_devices),
        cf(&*main_uid),
        cf(&*one),
        cf(&*zero),
    ];
    let keys: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
    CFDictionary::from_slices(&keys, &values)
}

fn cf<T: AsRef<CFType> + ?Sized>(value: &T) -> &CFType {
    value.as_ref()
}

fn key(name: &CStr) -> CFRetained<CFString> {
    CFString::from_str(name.to_str().unwrap_or_default())
}

/// Index of the member whose clock drives a group: one with the most common
/// sample rate, so that as few members as possible need resampling. Ties go
/// to the higher rate, then to the first member.
pub fn choose_main(rates: &[f64]) -> usize {
    let count = |rate: f64| rates.iter().filter(|&&r| r == rate).count();
    let mut best = 0;
    for (index, &rate) in rates.iter().enumerate() {
        let best_rate = rates[best];
        if (count(rate), rate) > (count(best_rate), best_rate) {
            best = index;
        }
    }
    best
}

/// Extracts the address from Bluetooth device UIDs like
/// `20-F4-D4-49-C9-47:output`.
pub fn address_from_uid(uid: &str) -> Option<String> {
    let raw = uid.split(':').next()?;
    let parts: Vec<&str> = raw.split('-').collect();
    let valid = parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
    valid.then(|| parts.join(":").to_ascii_uppercase())
}

// ----- Property helpers -----

fn global(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

fn output(selector: u32, element: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeOutput,
        mElement: element,
    }
}

fn has_property(object: AudioObjectID, mut address: AudioObjectPropertyAddress) -> bool {
    // SAFETY: plain query.
    unsafe { AudioObjectHasProperty(object, NonNull::from(&mut address)) }
}

fn is_settable(object: AudioObjectID, mut address: AudioObjectPropertyAddress) -> bool {
    let mut settable = 0;
    // SAFETY: the output is a Boolean.
    let status = unsafe {
        AudioObjectIsPropertySettable(
            object,
            NonNull::from(&mut address),
            NonNull::from(&mut settable),
        )
    };
    status == 0 && settable != 0
}

fn get<T: Copy + Default>(
    object: AudioObjectID,
    mut address: AudioObjectPropertyAddress,
) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: the output buffer has the size we pass.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size as usize == size_of::<T>()).then_some(value)
}

fn set<T: Copy>(object: AudioObjectID, mut address: AudioObjectPropertyAddress, value: T) -> bool {
    let mut value = value;
    // SAFETY: the input buffer has the size we pass.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            NonNull::from(&mut address),
            0,
            ptr::null(),
            size_of::<T>() as u32,
            NonNull::from(&mut value).cast(),
        )
    };
    status == 0
}

fn get_size(object: AudioObjectID, mut address: AudioObjectPropertyAddress) -> u32 {
    let mut size = 0;
    // SAFETY: plain query.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&mut address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if status == 0 { size } else { 0 }
}

fn get_array<T: Copy + Default>(
    object: AudioObjectID,
    mut address: AudioObjectPropertyAddress,
    qualifier: Option<(u32, *const c_void)>,
) -> Vec<T> {
    let (qualifier_size, qualifier_data) = qualifier.unwrap_or((0, ptr::null()));
    let mut size = 0u32;
    // SAFETY: plain query.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&mut address),
            qualifier_size,
            qualifier_data,
            NonNull::from(&mut size),
        )
    };
    let count = size as usize / size_of::<T>();
    if status != 0 || count == 0 {
        return Vec::new();
    }
    let mut values = vec![T::default(); count];
    let mut size = (count * size_of::<T>()) as u32;
    // SAFETY: the buffer holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            qualifier_size,
            qualifier_data,
            NonNull::from(&mut size),
            NonNull::new_unchecked(values.as_mut_ptr()).cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    values.truncate(size as usize / size_of::<T>());
    values
}

fn get_string(object: AudioObjectID, mut address: AudioObjectPropertyAddress) -> Option<String> {
    let mut value: *const CFString = ptr::null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: the output is a CFStringRef, which we own if set.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    if status != 0 {
        return None;
    }
    let value = NonNull::new(value.cast_mut())?;
    // SAFETY: Core Audio returns string properties retained.
    let string = unsafe { CFRetained::from_raw(value) };
    Some(string.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bluetooth_uids() {
        assert_eq!(
            address_from_uid("20-f4-d4-49-c9-47:output").as_deref(),
            Some("20:F4:D4:49:C9:47")
        );
        assert_eq!(
            address_from_uid("20-F4-D4-49-C9-47").as_deref(),
            Some("20:F4:D4:49:C9:47")
        );
        assert_eq!(address_from_uid("BuiltInSpeakerDevice"), None);
        assert_eq!(address_from_uid("bluesync_abc"), None);
    }

    #[test]
    fn picks_the_most_common_rate_as_main() {
        assert_eq!(choose_main(&[44_100.0, 48_000.0, 48_000.0]), 1);
        // Tie: the higher rate wins.
        assert_eq!(choose_main(&[44_100.0, 48_000.0]), 1);
        assert_eq!(choose_main(&[48_000.0, 48_000.0]), 0);
        assert_eq!(choose_main(&[]), 0);
    }
}
