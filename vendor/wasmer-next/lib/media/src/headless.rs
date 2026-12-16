//! Deterministic native video host for exercising the guest ABI.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use wasmer::{MemoryView, RuntimeError, Value};

use crate::abi::{self as a, status};
use crate::runtime::Handler;
use crate::wire::{Guest, Wire};

mod audio;

const FEATURES: [u32; 8] = [
    a::feature_name::VIDEO_DECODER,
    a::feature_name::AUDIO_OUTPUT,
    a::feature_name::AUDIO_DECODER,
    a::feature_name::SUPPORT_SYNC,
    a::feature_name::DROPPED_CHUNK_ERRORS,
    a::feature_name::RESET_KEEPS_CONFIGURATION,
    a::feature_name::VIDEO_FRAME_COPY_TO,
    a::feature_name::VIDEO_FRAME_COPY_TO_SYNC,
];
const CODEC: &[u8] = b"wmedia-test-video";
const MAX_INSTANCES: usize = 8;
const MAX_DECODERS: usize = 32;
const MAX_RECORDS: usize = 128;
const MAX_FRAMES: usize = 64;
const MAX_OPEN: u32 = 8;
const MAX_DIMENSION: u32 = 256;
const CHUNK_SIZE: usize = 32;
const MAGIC: u32 = u32::from_le_bytes(*b"WMV0");

/// A manual-clock host for the synthetic `wmedia-test-video` codec.
///
/// Each chunk has eight little-endian u32 fields: magic `WMV0`, width, height,
/// reserved, reserved, seed, injection (0 normal, 1 drop, 2 session loss), reserved.
/// Its timestamp, duration, key flag and cookie come from `WMEDIAChunk`.
#[derive(Default)]
pub struct Headless {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    last_id: u32,
    time: u64,
    instances: HashMap<u32, Instance>,
    decoders: HashMap<u32, Decoder>,
    frames: HashMap<u32, Arc<Frame>>,
    unread_outputs: HashSet<u32>,
    audio_data: HashMap<u32, Arc<audio::Data>>,
    audio_decoders: HashMap<u32, audio::Decoder>,
    audio_outputs: HashMap<u32, audio::Output>,
}

#[derive(Default)]
struct Instance {
    records: VecDeque<Record>,
    woken: bool,
}

struct Record {
    source: u32,
    frame: Option<u32>,
    mailbox: bool,
    bytes: Vec<u8>,
}

struct Decoder {
    instance: u32,
    width: u32,
    height: u32,
    max_open: u32,
    config_serial: u32,
    epoch: u32,
    key_required: bool,
    stalled: bool,
}

struct Frame {
    instance: u32,
    decoder: u32,
    info: a::VideoFrameInfo,
    seed: u32,
}

impl Headless {
    /// Advance the shared monotonic clock without sleeping.
    pub fn advance(&self, amount: Duration) {
        let mut state = self.state.lock().unwrap();
        let next = state
            .time
            .saturating_add(amount.as_nanos().try_into().unwrap_or(u64::MAX));
        let elapsed = next - state.time;
        state.time = next;
        state.advance_audio(elapsed);
        self.ready.notify_all();
    }

    fn wait(
        &self,
        guest: &Guest<'_>,
        id: u32,
        timeout: u64,
        out: u32,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<u32, RuntimeError> {
        guest.check(out, u32::SIZE)?;
        let state = self.state.lock().unwrap();
        let waiting = |state: &mut State| {
            state
                .instances
                .get(&id)
                .is_some_and(|instance| instance.records.is_empty() && !instance.woken)
        };
        let (mut state, interrupted) =
            crate::runtime::wait_while(&self.ready, state, timeout, interrupted, waiting);
        let Some(instance) = state.instances.get_mut(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        let mut reasons = if instance.records.is_empty() {
            0
        } else {
            a::wait_reasons::EVENTS
        };
        if std::mem::take(&mut instance.woken) {
            reasons |= a::wait_reasons::WOKEN;
        }
        if interrupted {
            reasons |= a::wait_reasons::INTERRUPTED;
        }
        guest.put(out, reasons)?;
        Ok(status::SUCCESS)
    }
}

impl State {
    fn id(&mut self) -> Option<u32> {
        self.last_id = self.last_id.checked_add(1)?;
        Some(self.last_id)
    }

    fn header<T: Wire>(
        &self,
        event_type: u32,
        source: u32,
        epoch: u32,
        config_serial: u32,
    ) -> a::EventHeader {
        a::EventHeader {
            size: T::SIZE as u32,
            event_type,
            source,
            epoch,
            config_serial,
            timestamp: self.time,
            ..Default::default()
        }
    }

    fn room(&self, instance: u32) -> bool {
        self.instances[&instance]
            .records
            .iter()
            .filter(|record| !record.mailbox)
            .count()
            < MAX_RECORDS
    }

    fn enqueue<T: Wire>(&mut self, instance: u32, source: u32, frame: Option<u32>, event: T) {
        let mut bytes = vec![0; T::SIZE];
        event.write(&mut bytes);
        self.instances
            .get_mut(&instance)
            .unwrap()
            .records
            .push_back(Record {
                source,
                frame,
                mailbox: false,
                bytes,
            });
    }

    fn progress(&mut self, id: u32, stalled: bool) {
        let decoder = &self.decoders[&id];
        let instance = decoder.instance;
        let open_frames = self.open_frames(id);
        let kind = if stalled {
            a::event_type::DECODER_STALLED
        } else {
            a::event_type::DECODER_WRITABLE
        };
        let header =
            self.header::<a::DecoderWritableEvent>(kind, id, decoder.epoch, decoder.config_serial);
        let event = a::DecoderWritableEvent {
            header,
            pending_chunks: 0,
            open_frames,
        };
        self.mailbox(instance, id, kind, event);
        self.decoders.get_mut(&id).unwrap().stalled = stalled;
    }

    fn mailbox<T: Wire>(&mut self, instance: u32, id: u32, kind: u32, event: T) {
        let records = &mut self.instances.get_mut(&instance).unwrap().records;
        let coalesced = records.iter().position(|record| {
            record.mailbox
                && record.source == id
                && a::EventHeader::read(&record.bytes).event_type == kind
        });
        let mut bytes = vec![0; T::SIZE];
        event.write(&mut bytes);
        if let Some(index) = coalesced {
            records.remove(index);
            let mut header = a::EventHeader::read(&bytes);
            header.flags |= a::event_flags::COALESCED;
            header.write(&mut bytes);
        }
        records.push_back(Record {
            source: id,
            frame: None,
            mailbox: true,
            bytes,
        });
    }

    fn remove_unread(&mut self, instance: u32, source: u32, all: bool) {
        self.instances
            .get_mut(&instance)
            .unwrap()
            .records
            .retain(|record| {
                if record.source != source {
                    return true;
                }
                if let Some(frame) = record.frame {
                    self.frames.remove(&frame);
                    self.audio_data.remove(&frame);
                    self.unread_outputs.remove(&frame);
                }
                !all && record.frame.is_none() && !record.mailbox
            });
    }

    fn open_frames(&self, decoder: u32) -> u32 {
        let mut unique = HashSet::new();
        for frame in self
            .frames
            .values()
            .filter(|frame| frame.decoder == decoder)
        {
            unique.insert(Arc::as_ptr(frame));
        }
        unique.len() as u32
    }

    fn delivered_frame(&self, id: u32) -> Option<&Arc<Frame>> {
        if self.unread_outputs.contains(&id) {
            return None;
        }
        self.frames.get(&id)
    }

    fn dispatch(
        &mut self,
        name: &str,
        guest: &Guest<'_>,
        args: &[Value],
    ) -> Result<u32, RuntimeError> {
        let arg = |index: usize| args[index].unwrap_i32() as u32;
        let value64 = |index: usize| args[index].unwrap_i64() as u64;
        let id = arg(0);
        match name {
            "wmediaGetFeatures" => {
                let count = FEATURES.len() as u32;
                if id > 0 {
                    guest.check(arg(1), id.min(count) as usize * u32::SIZE)?;
                }
                guest.put(arg(2), count)?;
                for (index, value) in FEATURES.iter().take(id as usize).enumerate() {
                    guest.put(arg(1) + index as u32 * 4, *value)?;
                }
            }
            "wmediaCreateInstance" => {
                if id != 0 {
                    let descriptor: a::InstanceDescriptor = guest.get(id)?;
                    if descriptor.next_in_chain != 0
                        || !matches!(descriptor.abi_version, 0 | a::ABI_VERSION)
                        || descriptor.required_feature_count > FEATURES.len() as u32
                    {
                        return Ok(status::UNSUPPORTED);
                    }
                    let len = descriptor.required_feature_count as usize * u32::SIZE;
                    if len != 0
                        && !guest
                            .get_bytes(descriptor.required_features, len)?
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .all(|bytes| FEATURES.contains(&u32::read(bytes)))
                    {
                        return Ok(status::UNSUPPORTED);
                    }
                }
                guest.check(arg(1), u32::SIZE)?;
                if self.instances.len() >= MAX_INSTANCES {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                let Some(instance) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), instance)?;
                self.instances.insert(instance, Instance::default());
            }
            "wmediaInstanceDestroy" => {
                self.instances.remove(&id);
                self.decoders.retain(|_, decoder| decoder.instance != id);
                self.frames.retain(|_, frame| frame.instance != id);
                self.audio_data.retain(|_, data| data.instance != id);
                self.unread_outputs.retain(|output| {
                    self.frames.contains_key(output) || self.audio_data.contains_key(output)
                });
                self.audio_decoders
                    .retain(|_, decoder| decoder.instance != id);
                self.audio_outputs.retain(|_, output| output.instance != id);
            }
            "wmediaInstanceGetInfo" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                guest.put(
                    arg(1),
                    a::InstanceInfo {
                        host_kind: a::host_kind::HEADLESS,
                        abi_version: a::ABI_VERSION,
                        max_chunk_bytes: CHUNK_SIZE as u32,
                        max_pending_requests: MAX_RECORDS as u32,
                        default_max_open_frames: MAX_OPEN,
                        capability_generation: 1,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaInstanceGetTime" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                guest.put(arg(1), self.time)?;
            }
            "wmediaInstanceWake" => {
                let Some(instance) = self.instances.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                instance.woken = true;
            }
            "wmediaInstancePollEvents" => return self.poll(guest, id, arg(1), arg(2), arg(3)),
            "wmediaInstanceGetSupport" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                let query: a::SupportQuery = guest.get(arg(1))?;
                let permitted = query.usage == a::support_usage::GUEST_FRAMES
                    && query.next_in_chain == 0
                    && query.hardware != a::hardware_preference::REQUIRE_HARDWARE;
                let supported = permitted
                    && match query.kind {
                        a::codec_kind::VIDEO_DECODE => {
                            query.coded_width <= MAX_DIMENSION
                                && query.coded_height <= MAX_DIMENSION
                                && codec_matches(guest, query.codec, CODEC)?
                        }
                        a::codec_kind::AUDIO_DECODE => audio::supports(guest, query)?,
                        _ => false,
                    };
                guest.put(
                    arg(2),
                    a::SupportInfo {
                        support_class: if supported {
                            a::support_class::SOFTWARE
                        } else {
                            a::support_class::NONE
                        },
                        generation: 1,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaInstanceCreateVideoDecoder" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                guest.check(arg(1), u32::SIZE)?;
                if self.decoders.len() + self.audio_decoders.len() >= MAX_DECODERS {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                let Some(decoder) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), decoder)?;
                self.decoders.insert(
                    decoder,
                    Decoder {
                        instance: id,
                        width: 0,
                        height: 0,
                        max_open: MAX_OPEN,
                        config_serial: 0,
                        epoch: 0,
                        key_required: true,
                        stalled: false,
                    },
                );
            }
            "wmediaVideoDecoderConfigure" => return self.configure(guest, id, arg(1), arg(2)),
            "wmediaVideoDecoderDecode" => return self.decode(guest, id, arg(1)),
            "wmediaVideoDecoderDrain" => return self.drain(id, value64(1)),
            "wmediaVideoDecoderReset" => {
                let Some(decoder) = self.decoders.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let Some(epoch) = decoder.epoch.checked_add(1) else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                if arg(1) != 0 {
                    guest.put(arg(1), epoch)?;
                }
                decoder.epoch = epoch;
                decoder.key_required = true;
                decoder.stalled = false;
                let instance = decoder.instance;
                self.remove_unread(instance, id, false);
            }
            "wmediaVideoDecoderGetState" => {
                let Some(decoder) = self.decoders.get(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let configured = decoder.config_serial != 0;
                guest.put(
                    arg(1),
                    a::DecoderState {
                        state: if configured {
                            a::decoder_state_value::CONFIGURED
                        } else {
                            a::decoder_state_value::UNCONFIGURED
                        },
                        epoch: decoder.epoch,
                        config_serial: decoder.config_serial,
                        flags: (u32::from(decoder.key_required)
                            * a::decoder_state_flags::KEY_REQUIRED)
                            | (u32::from(decoder.stalled)
                                * a::decoder_state_flags::STALLED_ON_OUTPUTS),
                        max_pending_chunks: 1,
                        open_frames: self.open_frames(id),
                        max_open_frames: decoder.max_open,
                        support_class: if configured {
                            a::support_class::SOFTWARE
                        } else {
                            a::support_class::NONE
                        },
                        ..Default::default()
                    },
                )?;
            }
            "wmediaVideoDecoderDestroy" => {
                if let Some(decoder) = self.decoders.remove(&id) {
                    self.remove_unread(decoder.instance, id, true);
                }
            }
            "wmediaVideoFrameGetInfo" => {
                let Some(frame) = self.delivered_frame(id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                guest.put(arg(1), frame.info)?;
            }
            "wmediaVideoFrameClone" => {
                let Some(frame) = self.delivered_frame(id).cloned() else {
                    return Ok(status::INVALID_HANDLE);
                };
                if self.frames.len() >= MAX_FRAMES {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                guest.check(arg(1), u32::SIZE)?;
                let Some(clone) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), clone)?;
                self.frames.insert(clone, frame);
            }
            "wmediaVideoFrameClose" => {
                if !self.unread_outputs.contains(&id) {
                    if let Some(frame) = self.frames.remove(&id) {
                        let decoder_id = frame.decoder;
                        if self.decoders.get(&decoder_id).is_some_and(|decoder| {
                            decoder.stalled && self.open_frames(decoder_id) < decoder.max_open
                        }) {
                            self.progress(decoder_id, false);
                        }
                    }
                }
            }
            "wmediaVideoFrameCopyTo" => {
                let Some(frame) = self.delivered_frame(id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                return frame.copy_to(
                    guest,
                    Readback {
                        options_ptr: arg(1),
                        buffer: arg(2),
                        capacity: arg(3),
                        size_ptr: arg(4),
                        plane_ptr: arg(5),
                        plane_count_ptr: arg(6),
                    },
                );
            }
            _ => return self.audio_dispatch(name, guest, args),
        }
        Ok(status::SUCCESS)
    }

    fn poll(
        &mut self,
        guest: &Guest<'_>,
        id: u32,
        buffer: u32,
        capacity: u32,
        written: u32,
    ) -> Result<u32, RuntimeError> {
        let Some(instance) = self.instances.get_mut(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        if !buffer.is_multiple_of(8) {
            return Ok(status::INVALID_ARGUMENT);
        }
        if capacity < a::MAX_EVENT_SIZE as u32 {
            guest.put(written, a::MAX_EVENT_SIZE as u32)?;
            return Ok(status::BUFFER_TOO_SMALL);
        }
        guest.check(buffer, capacity as usize)?;
        guest.check(written, u32::SIZE)?;
        let mut size = 0;
        while let Some(record) = instance.records.front() {
            let next = size + record.bytes.len() as u32;
            if next > capacity {
                break;
            }
            guest.put_bytes(buffer + size, &record.bytes)?;
            size = next;
            if let Some(frame) = record.frame {
                self.unread_outputs.remove(&frame);
            }
            instance.records.pop_front();
        }
        guest.put(written, size)?;
        Ok(status::SUCCESS)
    }

    fn configure(
        &mut self,
        guest: &Guest<'_>,
        id: u32,
        config: u32,
        serial: u32,
    ) -> Result<u32, RuntimeError> {
        let Some(decoder) = self.decoders.get(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        let config: a::VideoDecoderConfig = guest.get(config)?;
        if config.next_in_chain != 0
            || config.hardware == a::hardware_preference::REQUIRE_HARDWARE
            || !codec_matches(guest, config.codec, CODEC)?
        {
            return Ok(status::UNSUPPORTED);
        }
        if config.coded_width == 0 || config.coded_height == 0 {
            return Ok(status::INVALID_ARGUMENT);
        }
        if config.coded_width > MAX_DIMENSION || config.coded_height > MAX_DIMENSION {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let instance = decoder.instance;
        if !self.room(instance) {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let Some(config_serial) = decoder.config_serial.checked_add(1) else {
            return Ok(status::LIMIT_EXCEEDED);
        };
        if serial != 0 {
            guest.put(serial, config_serial)?;
        }
        let epoch = decoder.epoch;
        let max_open = if config.max_open_frames == 0 {
            MAX_OPEN
        } else {
            config.max_open_frames.clamp(2, MAX_OPEN)
        };
        let header = self.header::<a::DecoderConfiguredEvent>(
            a::event_type::DECODER_CONFIGURED,
            id,
            epoch,
            config_serial,
        );
        let decoder = self.decoders.get_mut(&id).unwrap();
        decoder.config_serial = config_serial;
        decoder.width = config.coded_width;
        decoder.height = config.coded_height;
        decoder.max_open = max_open;
        decoder.key_required = true;
        self.enqueue(
            instance,
            id,
            None,
            a::DecoderConfiguredEvent {
                header,
                support_class: a::support_class::SOFTWARE,
                max_open_frames: max_open,
                max_pending_chunks: 1,
                reorder_depth: 0,
            },
        );
        Ok(status::SUCCESS)
    }

    fn drain(&mut self, id: u32, tag: u64) -> Result<u32, RuntimeError> {
        let Some(decoder) = self.decoders.get(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        if decoder.config_serial == 0 {
            return Ok(status::INVALID_STATE);
        }
        let instance = decoder.instance;
        if !self.room(instance) {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let header = self.header::<a::DrainCompletedEvent>(
            a::event_type::DRAIN_COMPLETED,
            id,
            decoder.epoch,
            decoder.config_serial,
        );
        self.decoders.get_mut(&id).unwrap().key_required = true;
        self.enqueue(
            instance,
            id,
            None,
            a::DrainCompletedEvent {
                header,
                tag,
                status: status::SUCCESS,
                reserved: 0,
            },
        );
        Ok(status::SUCCESS)
    }

    fn decode(&mut self, guest: &Guest<'_>, id: u32, ptr: u32) -> Result<u32, RuntimeError> {
        let Some(decoder) = self.decoders.get(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        if decoder.config_serial == 0 {
            return Ok(status::INVALID_STATE);
        }
        let chunk: a::Chunk = guest.get(ptr)?;
        if chunk.next_in_chain != 0 {
            return Ok(status::UNSUPPORTED);
        }
        if chunk.size as usize != CHUNK_SIZE {
            return Ok(status::INVALID_ARGUMENT);
        }
        if decoder.key_required && chunk.flags & a::chunk_flags::KEY == 0 {
            return Ok(status::KEY_REQUIRED);
        }
        let [magic, width, height, _, _, seed, inject, _]: [u32; 8] =
            Wire::read(&guest.get_bytes(chunk.data, CHUNK_SIZE)?);
        if magic != MAGIC
            || width == 0
            || height == 0
            || width > decoder.width
            || height > decoder.height
            || inject > 2
        {
            return Ok(status::INVALID_ARGUMENT);
        }
        let instance = decoder.instance;
        if !self.room(instance) {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let epoch = decoder.epoch;
        let config_serial = decoder.config_serial;
        if inject == 1 {
            let header = self.header::<a::ChunkDroppedEvent>(
                a::event_type::CHUNK_DROPPED,
                id,
                epoch,
                config_serial,
            );
            self.enqueue(
                instance,
                id,
                None,
                a::ChunkDroppedEvent {
                    header,
                    cookie: chunk.cookie,
                    error_class: a::error_class::DATA,
                    reserved: 0,
                },
            );
        } else if inject == 2 {
            let Some(epoch) = epoch.checked_add(1) else {
                return Ok(status::LIMIT_EXCEEDED);
            };
            let header = self.header::<a::DecoderInterruptedEvent>(
                a::event_type::DECODER_INTERRUPTED,
                id,
                epoch,
                config_serial,
            );
            self.remove_unread(instance, id, false);
            let decoder = self.decoders.get_mut(&id).unwrap();
            decoder.epoch = epoch;
            decoder.key_required = true;
            decoder.stalled = false;
            self.enqueue(
                instance,
                id,
                None,
                a::DecoderInterruptedEvent {
                    header,
                    reason: a::interruption_reason::SESSION_LOST,
                    reserved: 0,
                },
            );
        } else {
            if chunk.flags & a::chunk_flags::DECODE_ONLY == 0 {
                if self.open_frames(id) >= decoder.max_open {
                    if !decoder.stalled {
                        self.progress(id, true);
                    }
                    return Ok(status::WOULD_BLOCK);
                }
                if self.frames.len() >= MAX_FRAMES {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                let Some(frame) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                let info = a::VideoFrameInfo {
                    timestamp: chunk.timestamp,
                    duration: chunk.duration,
                    cookie: chunk.cookie,
                    flags: a::video_frame_flags::READABLE
                        | if chunk.flags & a::chunk_flags::HAS_DURATION != 0 {
                            a::video_frame_flags::HAS_DURATION
                        } else {
                            0
                        },
                    format: a::pixel_format::RGBA,
                    coded_width: width,
                    coded_height: height,
                    visible_width: width,
                    visible_height: height,
                    display_width: width,
                    display_height: height,
                    bit_depth: 8,
                    ..Default::default()
                };
                self.frames.insert(
                    frame,
                    Arc::new(Frame {
                        instance,
                        decoder: id,
                        info,
                        seed,
                    }),
                );
                self.unread_outputs.insert(frame);
                let header = self.header::<a::VideoFrameOutputEvent>(
                    a::event_type::VIDEO_FRAME_OUTPUT,
                    id,
                    epoch,
                    config_serial,
                );
                self.enqueue(
                    instance,
                    id,
                    Some(frame),
                    a::VideoFrameOutputEvent {
                        header,
                        frame,
                        reserved: 0,
                        info,
                    },
                );
            }
            self.decoders.get_mut(&id).unwrap().key_required = false;
        }
        Ok(status::SUCCESS)
    }
}

impl Handler for Headless {
    fn call(
        &self,
        import: &'static a::Import,
        args: &[Value],
        memory: Option<MemoryView<'_>>,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<u32, RuntimeError> {
        match import.name {
            "wmediaGetVersion" => return Ok(a::ABI_VERSION),
            "wmediaHasFeature" => {
                return Ok(u32::from(FEATURES.contains(&(args[0].unwrap_i32() as u32))))
            }
            _ => {}
        }
        let guest =
            Guest(memory.ok_or_else(|| RuntimeError::new("media guest memory is not attached"))?);
        if import.name == "wmediaInstanceWaitEvents" {
            return self.wait(
                &guest,
                args[0].unwrap_i32() as u32,
                args[1].unwrap_i64() as u64,
                args[2].unwrap_i32() as u32,
                interrupted,
            );
        }
        let result = self
            .state
            .lock()
            .unwrap()
            .dispatch(import.name, &guest, args);
        self.ready.notify_all();
        result
    }
}

fn codec_matches(
    guest: &Guest<'_>,
    codec: a::StringView,
    expected: &[u8],
) -> Result<bool, RuntimeError> {
    let nul_terminated = codec.length == a::STRLEN;
    let expected_len = expected.len() + usize::from(nul_terminated);
    if !nul_terminated && codec.length as usize != expected.len() {
        return Ok(false);
    }
    let bytes = guest.get_bytes(codec.data, expected_len)?;
    Ok(bytes[..expected.len()] == *expected && (!nul_terminated || bytes.last() == Some(&0)))
}

struct Readback {
    options_ptr: u32,
    buffer: u32,
    capacity: u32,
    size_ptr: u32,
    plane_ptr: u32,
    plane_count_ptr: u32,
}

impl Frame {
    fn copy_to(&self, guest: &Guest<'_>, request: Readback) -> Result<u32, RuntimeError> {
        let Readback {
            options_ptr,
            buffer,
            capacity,
            size_ptr,
            plane_ptr,
            plane_count_ptr,
        } = request;
        let options: a::VideoFrameCopyOptions = if options_ptr == 0 {
            Default::default()
        } else {
            guest.get(options_ptr)?
        };
        if options.next_in_chain != 0
            || !matches!(
                options.format,
                a::pixel_format::OPAQUE | a::pixel_format::RGBA
            )
        {
            return Ok(status::UNSUPPORTED);
        }
        let rect = if options.rect.width == 0 && options.rect.height == 0 {
            a::Rect {
                width: self.info.coded_width,
                height: self.info.coded_height,
                ..Default::default()
            }
        } else {
            options.rect
        };
        if rect.width == 0
            || rect.height == 0
            || rect.x.saturating_add(rect.width) > self.info.coded_width
            || rect.y.saturating_add(rect.height) > self.info.coded_height
            || options.plane_count > 1
        {
            return Ok(status::INVALID_ARGUMENT);
        }
        let row_size = rect.width * 4;
        let plane = if options.plane_count == 0 {
            a::PlaneLayout {
                offset: 0,
                stride: row_size,
            }
        } else {
            options.planes[0]
        };
        if plane.stride < row_size {
            return Ok(status::INVALID_ARGUMENT);
        }
        let size = u64::from(plane.offset)
            + u64::from(plane.stride) * u64::from(rect.height - 1)
            + u64::from(row_size);
        let Ok(size) = u32::try_from(size) else {
            return Ok(status::LIMIT_EXCEEDED);
        };
        guest.check(size_ptr, u32::SIZE)?;
        if plane_ptr != 0 && plane_count_ptr == 0 {
            return Ok(status::INVALID_ARGUMENT);
        }
        if plane_count_ptr != 0 {
            guest.check(plane_count_ptr, u32::SIZE)?;
        }
        let short_planes = plane_ptr != 0 && guest.get::<u32>(plane_count_ptr)? == 0;
        if capacity < size || short_planes {
            if plane_count_ptr != 0 {
                guest.put(plane_count_ptr, 1u32)?;
            }
            guest.put(size_ptr, size)?;
            return Ok(status::BUFFER_TOO_SMALL);
        }
        guest.check(buffer, size as usize)?;
        if plane_ptr != 0 {
            guest.check(plane_ptr, a::PlaneLayout::SIZE)?;
        }
        let mut row = vec![0; row_size as usize];
        for y in 0..rect.height {
            let offset = plane.offset + plane.stride * y;
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = rect.x + x as u32;
                let y = rect.y + y;
                let value = self
                    .seed
                    .wrapping_add(x)
                    .wrapping_add(y * self.info.coded_width);
                pixel.copy_from_slice(&[
                    value as u8,
                    (self.seed >> 8) as u8,
                    (self.seed >> 16) as u8,
                    255,
                ]);
            }
            guest.put_bytes(buffer + offset, &row)?;
        }
        if plane_ptr != 0 {
            guest.put(plane_ptr, plane)?;
        }
        if plane_count_ptr != 0 {
            guest.put(plane_count_ptr, 1u32)?;
        }
        guest.put(size_ptr, size)?;
        Ok(status::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::register;
    use wasmer::{Imports, Instance as WasmInstance, Module, Store};

    const EVENTS: u32 = 1024;
    const WRITTEN: u32 = 24;
    const CHUNK: u32 = 144;

    #[test]
    fn guest_decodes_reads_pixels_and_releases_frames() {
        let mut store = Store::default();
        let module = Module::new(
            &store,
            r#"(module
                (import "wasmer_media_v0" "wmediaCreateInstance" (func $instance (param i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaInstanceCreateVideoDecoder" (func $decoder (param i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaVideoDecoderConfigure" (func $configure (param i32 i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaVideoDecoderDecode" (func $decode (param i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaInstancePollEvents" (func $poll (param i32 i32 i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaInstanceWaitEvents" (func $wait (param i32 i64 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaVideoFrameClose" (func $close (param i32)))
                (import "wasmer_media_v0" "wmediaVideoFrameCopyTo" (func $copy (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaVideoDecoderReset" (func $reset (param i32 i32) (result i32)))
                (import "wasmer_media_v0" "wmediaInstanceDestroy" (func $destroy (param i32)))
                (memory (export "memory") 1)
                (func (export "init") (result i32)
                    i32.const 0 i32.const 16 call $instance
                    i32.const 1 i32.ne if unreachable end
                    i32.const 16 i32.load i32.const 20 call $decoder
                    i32.const 1 i32.ne if unreachable end
                    i32.const 20 i32.load i32.const 32 i32.const 0 call $configure)
                (func (export "decode") (result i32)
                    i32.const 20 i32.load i32.const 144 call $decode)
                (func (export "poll") (result i32)
                    i32.const 16 i32.load i32.const 1024 i32.const 8192 i32.const 24 call $poll)
                (func (export "wait") (result i32)
                    i32.const 16 i32.load i64.const 0 i32.const 28 call $wait)
                (func (export "close") (param i32) local.get 0 call $close)
                (func (export "copy") (param i32) (result i32)
                    local.get 0 i32.const 0 i32.const 256 i32.const 32 i32.const 248 i32.const 0 i32.const 0 call $copy)
                (func (export "reset") (result i32)
                    i32.const 20 i32.load i32.const 0 call $reset)
                (func (export "destroy") i32.const 16 i32.load call $destroy))"#,
        ).unwrap();
        let host = Arc::new(Headless::default());
        let mut imports = Imports::new();
        let registration = register(&mut store, &module, &mut imports, host.clone(), None)
            .unwrap()
            .unwrap();
        let instance = WasmInstance::new(&mut store, &module, &imports).unwrap();
        let memory = instance.exports.get_memory("memory").unwrap();
        registration.bind_memory(&mut store, memory.clone());

        let guest = Guest(memory.view(&store));
        guest.put_bytes(96, CODEC).unwrap();
        guest
            .put(
                32,
                a::VideoDecoderConfig {
                    codec: a::StringView {
                        data: 96,
                        length: CODEC.len() as u32,
                    },
                    coded_width: 2,
                    coded_height: 2,
                    max_open_frames: 2,
                    ..Default::default()
                },
            )
            .unwrap();
        guest.put(208, [MAGIC, 2, 2, 0, 0, 0x341205, 0, 0]).unwrap();
        let mut chunk = a::Chunk {
            data: 208,
            size: CHUNK_SIZE as u32,
            cookie: 42,
            timestamp: -15,
            ..Default::default()
        };
        guest.put(CHUNK, chunk).unwrap();

        let call0 = |store: &mut Store, name: &str| {
            instance
                .exports
                .get_typed_function::<(), i32>(store, name)
                .unwrap()
                .call(store)
                .unwrap() as u32
        };
        let copy = instance
            .exports
            .get_typed_function::<i32, i32>(&store, "copy")
            .unwrap();
        let close = instance
            .exports
            .get_typed_function::<i32, ()>(&store, "close")
            .unwrap();

        assert_eq!(call0(&mut store, "init"), status::SUCCESS);
        assert_eq!(call0(&mut store, "decode"), status::KEY_REQUIRED);
        chunk.flags = a::chunk_flags::KEY;
        Guest(memory.view(&store)).put(CHUNK, chunk).unwrap();
        assert_eq!(call0(&mut store, "decode"), status::SUCCESS);
        assert_eq!(call0(&mut store, "decode"), status::SUCCESS);
        assert_eq!(call0(&mut store, "decode"), status::WOULD_BLOCK);
        assert_eq!(call0(&mut store, "wait"), status::SUCCESS);
        assert_eq!(
            Guest(memory.view(&store)).get::<u32>(28).unwrap(),
            a::wait_reasons::EVENTS
        );
        assert_eq!(call0(&mut store, "poll"), status::SUCCESS);
        let guest = Guest(memory.view(&store));
        let configured: a::DecoderConfiguredEvent = guest.get(EVENTS).unwrap();
        assert_eq!(
            configured.header.event_type,
            a::event_type::DECODER_CONFIGURED
        );
        let frame_offset = EVENTS + configured.header.size;
        let first: a::VideoFrameOutputEvent = guest.get(frame_offset).unwrap();
        let second: a::VideoFrameOutputEvent = guest.get(frame_offset + first.header.size).unwrap();
        let stalled: a::DecoderStalledEvent = guest
            .get(frame_offset + first.header.size + second.header.size)
            .unwrap();
        assert_eq!(first.info.timestamp, -15);
        assert_eq!(first.info.cookie, 42);
        assert_eq!(stalled.header.event_type, a::event_type::DECODER_STALLED);
        assert_eq!(stalled.open_frames, 2);
        assert_eq!(
            copy.call(&mut store, first.frame as i32).unwrap() as u32,
            status::SUCCESS
        );
        assert_eq!(
            Guest(memory.view(&store)).get_bytes(256, 16).unwrap(),
            [5, 0x12, 0x34, 255, 6, 0x12, 0x34, 255, 7, 0x12, 0x34, 255, 8, 0x12, 0x34, 255]
        );
        close.call(&mut store, first.frame as i32).unwrap();
        assert_eq!(call0(&mut store, "poll"), status::SUCCESS);
        let writable: a::DecoderWritableEvent = Guest(memory.view(&store)).get(EVENTS).unwrap();
        assert_eq!(writable.header.event_type, a::event_type::DECODER_WRITABLE);
        assert_eq!(writable.open_frames, 1);
        assert_eq!(call0(&mut store, "decode"), status::SUCCESS);
        assert_eq!(call0(&mut store, "reset"), status::SUCCESS);
        assert_eq!(call0(&mut store, "poll"), status::SUCCESS);
        assert_eq!(Guest(memory.view(&store)).get::<u32>(WRITTEN).unwrap(), 0);
        close.call(&mut store, second.frame as i32).unwrap();
        instance
            .exports
            .get_typed_function::<(), ()>(&store, "destroy")
            .unwrap()
            .call(&mut store)
            .unwrap();
        let state = host.state.lock().unwrap();
        assert!(
            state.instances.is_empty()
                && state.decoders.is_empty()
                && state.frames.is_empty()
                && state.unread_outputs.is_empty()
        );
    }
}
