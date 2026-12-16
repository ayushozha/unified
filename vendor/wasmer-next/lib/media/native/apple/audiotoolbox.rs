//! AudioToolbox decoding and PCM handles for the Apple Wasmer media host.
use super::*;

const AAC: u32 = u32::from_be_bytes(*b"aac ");
const OPUS: u32 = u32::from_be_bytes(*b"opus");
const MAX_AUDIO_PACKET: usize = 64 * 1024;
const MAX_PCM_FRAMES: u32 = 5760;
const AAC_SAMPLE_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

#[repr(C)]
struct NativeAudioConfig {
    codec: u32,
    sample_rate: u32,
    channels: u32,
    description: *const u8,
    description_size: usize,
    trim_frames: u32,
}

extern "C" {
    fn wmAppleAudioDecoderCreate(
        config: &NativeAudioConfig,
        decoder: &mut *mut c_void,
    ) -> NativeResult;
    fn wmAppleAudioDecoderDecode(
        decoder: *mut c_void,
        packet: *const u8,
        size: usize,
        samples: *mut f32,
        capacity: u32,
        frames: &mut u32,
        trimmed: &mut u32,
    ) -> NativeResult;
    fn wmAppleAudioDecoderReset(decoder: *mut c_void, start: bool) -> NativeResult;
    fn wmAppleAudioDecoderDestroy(decoder: *mut c_void);
}

struct AudioSession(NonNull<c_void>, a::AudioDecoderConfig);

impl Drop for AudioSession {
    fn drop(&mut self) {
        unsafe { wmAppleAudioDecoderDestroy(self.0.as_ptr()) };
    }
}

impl AudioSession {
    fn new(codec: u32, config: a::AudioDecoderConfig, description: &[u8]) -> Result<Self, u32> {
        let native = NativeAudioConfig {
            codec,
            sample_rate: config.sample_rate,
            channels: config.channel_count,
            description: description.as_ptr(),
            description_size: description.len(),
            trim_frames: u32::MAX,
        };
        let mut decoder = ptr::null_mut();
        let status = unsafe { wmAppleAudioDecoderCreate(&native, &mut decoder) }.status();
        NonNull::new(decoder)
            .map(|decoder| Self(decoder, config))
            .ok_or(status)
    }

    fn decode(
        &self,
        instance: u32,
        decoder: u32,
        chunk: a::Chunk,
        packet: &[u8],
    ) -> Result<Option<Data>, DecodeFailure> {
        let mut samples = vec![0.0; (MAX_PCM_FRAMES * self.1.channel_count) as usize];
        let (mut frames, mut trimmed) = (0, 0);
        let status = unsafe {
            wmAppleAudioDecoderDecode(
                self.0.as_ptr(),
                packet.as_ptr(),
                packet.len(),
                samples.as_mut_ptr(),
                MAX_PCM_FRAMES,
                &mut frames,
                &mut trimmed,
            )
        };
        if status.status() != s::SUCCESS {
            return Err(if status.status == NativeResult::DROPPED {
                DecodeFailure::Dropped
            } else {
                DecodeFailure::UnusableSession
            });
        }
        if frames == 0 || chunk.flags & a::chunk_flags::DECODE_ONLY != 0 {
            return Ok(None);
        }
        samples.truncate((frames * self.1.channel_count) as usize);
        let micros = |frames: u32| u64::from(frames) * 1_000_000 / u64::from(self.1.sample_rate);
        Ok(Some(Data {
            instance,
            decoder,
            info: a::AudioDataInfo {
                timestamp: chunk.timestamp.saturating_add(micros(trimmed) as i64),
                duration: micros(frames),
                cookie: chunk.cookie,
                flags: a::audio_data_flags::HAS_DURATION,
                format: a::audio_sample_format::F32,
                sample_rate: self.1.sample_rate,
                channel_count: self.1.channel_count,
                frame_count: frames,
                reserved: 0,
            },
            samples,
        }))
    }
}

pub(super) struct Data {
    pub(super) instance: u32,
    decoder: u32,
    pub(super) info: a::AudioDataInfo,
    pub(super) samples: Vec<f32>,
}

pub(super) struct AudioDecoder {
    pub(super) instance: u32,
    wake: SyncSender<()>,
    tasks: VecDeque<Task>,
    epoch: u32,
    serial: u32,
    configured: bool,
    key_required: bool,
    pending: u32,
    pending_outputs: u32,
    pending_limit: u32,
    open_limit: u32,
    // Whether the Decode that returned WOULD_BLOCK can produce output.
    waiting: Option<bool>,
    stalled_on_outputs: bool,
}

impl AudioDecoder {
    fn signal_worker(&self) -> bool {
        signal_worker(&self.wake)
    }

    fn header<T: Wire>(&self, id: u32, kind: u32, time: u64) -> a::EventHeader {
        decoder_event_header::<T>(id, kind, self.epoch, self.serial, time)
    }
}

enum Task {
    Configure(u32, u32, a::AudioDecoderConfig, Vec<u8>),
    Decode(u32, a::Chunk, Vec<u8>),
    Reset,
}

enum DecodeFailure {
    Dropped,
    UnusableSession,
}

enum Completed {
    Configure(Result<AudioSession, u32>, u32),
    Decode(Result<Option<Data>, DecodeFailure>, a::Chunk),
}

pub(super) fn supported(guest: &Guest<'_>, query: a::SupportQuery) -> Result<bool, RuntimeError> {
    Ok(query.kind == a::codec_kind::AUDIO_DECODE
        && query.next_in_chain == 0
        && query.usage == a::support_usage::GUEST_FRAMES
        && query.hardware != a::hardware_preference::REQUIRE_HARDWARE
        && codec(guest, query.codec)?
            .is_some_and(|id| valid_config(id, query.sample_rate, query.channel_count)))
}

fn codec(guest: &Guest<'_>, codec: a::StringView) -> Result<Option<u32>, RuntimeError> {
    let Some(bytes) = get_codec_bytes(guest, codec, 32)? else {
        return Ok(None);
    };
    Ok(match bytes.as_slice() {
        b"mp4a.40.2" => Some(AAC),
        b"opus" => Some(OPUS),
        _ => None,
    })
}

fn valid_config(codec: u32, rate: u32, channels: u32) -> bool {
    (1..=2).contains(&channels)
        && match codec {
            AAC => AAC_SAMPLE_RATES.contains(&rate),
            OPUS => rate == 48000,
            _ => false,
        }
}

fn valid_aac_description(description: &[u8], rate: u32, channels: u32) -> bool {
    let [first, second, suffix @ ..] = description else {
        return false;
    };
    let frequency = usize::from((first & 7) * 2 + (second >> 7));
    // FFmpeg appends the sync extension 0x2b7, audio object type 5, and a
    // zero sbrPresentFlag. Accept this explicit AAC-LC form and zero padding.
    let padding = suffix.strip_prefix(&[0x56, 0xe5, 0]).unwrap_or(suffix);
    first >> 3 == 2
        && AAC_SAMPLE_RATES.get(frequency) == Some(&rate)
        && u32::from((second >> 3) & 15) == channels
        && second & 7 == 0
        && padding.iter().all(|&byte| byte == 0)
}

fn worker(scope: Weak<Scope>, id: u32, instance: u32, receiver: Receiver<()>) {
    let mut session: Option<AudioSession> = None;
    loop {
        let task = {
            let Some(scope) = scope.upgrade() else { break };
            let mut state = scope.state.lock().unwrap();
            let Some(decoder) = state.audio_decoders.get_mut(&id) else {
                break;
            };
            decoder.tasks.pop_front()
        };
        let Some(task) = task else {
            if receiver.recv().is_err() {
                break;
            }
            continue;
        };
        let (epoch, complete) = match task {
            Task::Configure(epoch, codec, config, description) => (
                epoch,
                Completed::Configure(
                    AudioSession::new(codec, config, &description),
                    config.max_open_data,
                ),
            ),
            Task::Decode(epoch, chunk, bytes) => (
                epoch,
                Completed::Decode(
                    session
                        .as_ref()
                        .ok_or(DecodeFailure::UnusableSession)
                        .and_then(|session| session.decode(instance, id, chunk, &bytes)),
                    chunk,
                ),
            ),
            Task::Reset => {
                if let Some(decoder) = &session {
                    if unsafe { wmAppleAudioDecoderReset(decoder.0.as_ptr(), false) }.status()
                        != s::SUCCESS
                    {
                        session = None;
                    }
                }
                continue;
            }
        };

        let Some(scope) = scope.upgrade() else { break };
        let mut state = scope.state.lock().unwrap();
        let Some(decoder) = state.audio_decoders.get_mut(&id) else {
            break;
        };
        if decoder.epoch != epoch || decoder.pending == 0 {
            continue;
        }
        decoder.pending -= 1;
        if let Completed::Decode(_, chunk) = &complete {
            decoder.pending_outputs -= u32::from(can_emit(chunk));
        }
        let configured = decoder.configured;
        let time = scope.time();
        state.instances.get_mut(&instance).unwrap().reserved -= 1;
        match complete {
            Completed::Configure(result, limit) => {
                let decoder = state.audio_decoders.get_mut(&id).unwrap();
                session = result.ok();
                decoder.configured = session.is_some();
                decoder.open_limit = limit;
                if session.is_some() {
                    let max_pending_chunks = decoder.pending_limit;
                    let header = decoder.header::<a::DecoderConfiguredEvent>(
                        id,
                        a::event_type::DECODER_CONFIGURED,
                        time,
                    );
                    state.enqueue(
                        instance,
                        id,
                        None,
                        None,
                        a::DecoderConfiguredEvent {
                            header,
                            support_class: a::support_class::SOFTWARE,
                            max_open_frames: limit,
                            max_pending_chunks,
                            reorder_depth: 0,
                        },
                    );
                } else {
                    let header = decoder.header::<a::DecoderErrorEvent>(
                        id,
                        a::event_type::DECODER_ERROR,
                        time,
                    );
                    state.enqueue(
                        instance,
                        id,
                        None,
                        None,
                        a::DecoderErrorEvent {
                            header,
                            error_class: a::error_class::UNSUPPORTED,
                            reserved: 0,
                        },
                    );
                }
            }
            Completed::Decode(Ok(Some(data)), _) if configured => {
                let handle = state.id();
                let decoder = &state.audio_decoders[&id];
                if let Some(handle) = handle {
                    let header = decoder.header::<a::AudioDataOutputEvent>(
                        id,
                        a::event_type::AUDIO_DATA_OUTPUT,
                        time,
                    );
                    let info = data.info;
                    state.audio_data.insert(handle, Arc::new(data));
                    state.enqueue(
                        instance,
                        id,
                        Some(handle),
                        None,
                        a::AudioDataOutputEvent {
                            header,
                            data: handle,
                            reserved: 0,
                            info,
                        },
                    );
                }
            }
            Completed::Decode(Err(DecodeFailure::Dropped), chunk) if configured => {
                let header = state.audio_decoders[&id].header::<a::ChunkDroppedEvent>(
                    id,
                    a::event_type::CHUNK_DROPPED,
                    time,
                );
                state.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::ChunkDroppedEvent {
                        header,
                        cookie: chunk.cookie,
                        error_class: a::error_class::DATA,
                        reserved: 0,
                    },
                );
            }
            Completed::Decode(Err(_), _) if configured => {
                session = None;
                let decoder = state.audio_decoders.get_mut(&id).unwrap();
                decoder.configured = false;
                decoder.waiting = None;
                decoder.stalled_on_outputs = false;
                let header =
                    decoder.header::<a::DecoderErrorEvent>(id, a::event_type::DECODER_ERROR, time);
                state.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DecoderErrorEvent {
                        header,
                        error_class: a::error_class::RESOURCE,
                        reserved: 0,
                    },
                );
            }
            Completed::Decode(_, _) => {}
        }
        notify_all_writable(&mut state, time);
        drop(state);
        scope.wake();
    }
}

fn open_audio_data(state: &State, id: u32) -> u32 {
    open_outputs(&state.audio_data, |data| data.decoder == id) as u32
}

fn audio_handle_load(state: &State) -> usize {
    state.audio_data.len()
        + state
            .audio_decoders
            .values()
            .map(|decoder| decoder.pending_outputs as usize)
            .sum::<usize>()
}

fn can_emit(chunk: &a::Chunk) -> bool {
    chunk.flags & a::chunk_flags::DECODE_ONLY == 0
}

fn output_full(state: &State, id: u32, decoder: &AudioDecoder) -> bool {
    open_audio_data(state, id) + decoder.pending_outputs >= decoder.open_limit
        || audio_handle_load(state) >= MAX_HANDLES - MAX_DECODERS
}

fn progress(state: &mut State, id: u32, kind: u32, time: u64) {
    let decoder = &state.audio_decoders[&id];
    let header = decoder.header::<a::DecoderWritableEvent>(id, kind, time);
    state.enqueue(
        decoder.instance,
        id,
        None,
        Some(kind),
        a::DecoderWritableEvent {
            header,
            pending_chunks: decoder.pending,
            open_frames: open_audio_data(state, id),
        },
    );
}

pub(super) fn notify_all_writable(state: &mut State, time: u64) -> bool {
    let waiting = state
        .audio_decoders
        .iter()
        .filter_map(|(&id, decoder)| decoder.waiting.map(|can_emit| (id, can_emit)))
        .collect::<Vec<_>>();
    let mut notified = false;
    for (id, can_emit) in waiting {
        let decoder = &state.audio_decoders[&id];
        if !decoder.configured
            || decoder.pending >= decoder.pending_limit
            || (can_emit && output_full(state, id, decoder))
        {
            continue;
        }
        let decoder = state.audio_decoders.get_mut(&id).unwrap();
        decoder.waiting = None;
        decoder.stalled_on_outputs = false;
        progress(state, id, a::event_type::DECODER_WRITABLE, time);
        notified = true;
    }
    notified
}

fn queue(state: &mut State, id: u32, task: Task) -> u32 {
    let decoder = &state.audio_decoders[&id];
    let instance = decoder.instance;
    if !state.room(instance, 1) {
        return s::LIMIT_EXCEEDED;
    }
    if !decoder.signal_worker() {
        return s::LOST;
    }
    let decoder = state.audio_decoders.get_mut(&id).unwrap();
    if let Task::Decode(_, chunk, _) = &task {
        decoder.pending_outputs += u32::from(can_emit(chunk));
        decoder.key_required = false;
    }
    decoder.tasks.push_back(task);
    decoder.pending += 1;
    state.instances.get_mut(&instance).unwrap().reserved += 1;
    s::SUCCESS
}

fn drop_decoder(state: &mut State, id: u32) {
    if let Some(decoder) = state.audio_decoders.remove(&id) {
        state.clear_records(decoder.instance, id);
        state.instances.get_mut(&decoder.instance).unwrap().reserved -= decoder.pending as usize;
    }
}

pub(super) fn get_data(state: &State, id: u32) -> Option<&Arc<Data>> {
    if state.delivered.contains(&id) {
        state.audio_data.get(&id)
    } else {
        None
    }
}

fn audio_copy(
    guest: &Guest<'_>,
    data: &Data,
    options: a::AudioDataCopyOptions,
    pointer: u32,
    capacity: u32,
    written: u32,
) -> Result<u32, RuntimeError> {
    if options.next_in_chain != 0 {
        return Ok(s::UNSUPPORTED);
    }
    let channels = data.info.channel_count as usize;
    let format = if options.format == 0 {
        a::audio_sample_format::F32
    } else {
        options.format
    };
    let planar = format == a::audio_sample_format::F32_PLANAR;
    if !matches!(
        format,
        a::audio_sample_format::F32
            | a::audio_sample_format::F32_PLANAR
            | a::audio_sample_format::S16
    ) {
        return Ok(s::UNSUPPORTED);
    }
    let Some(available) = data.info.frame_count.checked_sub(options.frame_offset) else {
        return Ok(s::INVALID_ARGUMENT);
    };
    let frames = if options.frame_count == 0 {
        available
    } else {
        options.frame_count
    };
    if frames > available
        || (planar && options.plane_index as usize >= channels)
        || (!planar && options.plane_index != 0)
    {
        return Ok(s::INVALID_ARGUMENT);
    }
    let stride = if planar { channels } else { 1 };
    let offset = options.frame_offset as usize * channels + options.plane_index as usize;
    let count = frames as usize * if planar { 1 } else { channels };
    let size = count
        * if format == a::audio_sample_format::S16 {
            2
        } else {
            4
        };
    guest.put(written, size as u32)?;
    if pointer == 0 || capacity < size as u32 {
        return Ok(s::BUFFER_TOO_SMALL);
    }
    if size != 0 {
        let mut bytes = Vec::with_capacity(size);
        for index in 0..count {
            let value = data.samples[offset + index * stride];
            if format == a::audio_sample_format::S16 {
                bytes.extend_from_slice(&((value * 32768.0).round() as i16).to_le_bytes());
            } else {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        guest.put_bytes(pointer, &bytes)?;
    }
    Ok(s::SUCCESS)
}

pub(super) fn dispatch(
    scope: &Arc<Scope>,
    state: &mut State,
    name: &str,
    guest: &Guest<'_>,
    args: &[Value],
    wake_embedder: &mut bool,
) -> Result<u32, RuntimeError> {
    let arg = |index: usize| args[index].unwrap_i32() as u32;
    let id = arg(0);
    let time = scope.time();
    match name {
        "wmediaInstanceCreateAudioDecoder" => {
            if !state.instances.contains_key(&id) {
                return Ok(s::INVALID_HANDLE);
            }
            if state.audio_decoders.len() >= MAX_DECODERS {
                return Ok(s::LIMIT_EXCEEDED);
            }
            guest.check(arg(1), u32::SIZE)?;
            let Some(handle) = state.id() else {
                return Ok(s::LIMIT_EXCEEDED);
            };
            let (wake, rx) = mpsc::sync_channel(1);
            let weak = Arc::downgrade(scope);
            if std::thread::Builder::new()
                .name("wasmer-media-audiotoolbox".into())
                .spawn(move || worker(weak, handle, id, rx))
                .is_err()
            {
                return Ok(s::LIMIT_EXCEEDED);
            }
            guest.put(arg(1), handle)?;
            state.audio_decoders.insert(
                handle,
                AudioDecoder {
                    instance: id,
                    wake,
                    tasks: VecDeque::new(),
                    epoch: 0,
                    serial: 0,
                    configured: false,
                    key_required: true,
                    pending: 0,
                    pending_outputs: 0,
                    pending_limit: MAX_PENDING_CHUNKS,
                    open_limit: DEFAULT_OPEN,
                    waiting: None,
                    stalled_on_outputs: false,
                },
            );
        }
        "wmediaAudioDecoderConfigure" => {
            let Some(decoder) = state.audio_decoders.get(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            if decoder.pending != 0 {
                return Ok(s::BUSY);
            }
            let mut config = guest.get::<a::AudioDecoderConfig>(arg(1))?;
            let Some(codec) = codec(guest, config.codec)? else {
                return Ok(s::UNSUPPORTED);
            };
            if config.next_in_chain != 0
                || !valid_config(codec, config.sample_rate, config.channel_count)
                || config.description_size > if codec == AAC { 128 } else { 19 }
            {
                return Ok(s::UNSUPPORTED);
            }
            let Some(serial) = decoder.serial.checked_add(1) else {
                return Ok(s::LIMIT_EXCEEDED);
            };
            if arg(2) != 0 {
                guest.check(arg(2), u32::SIZE)?;
            }
            let mut description = if config.description_size == 0 {
                Vec::new()
            } else {
                guest.get_bytes(config.description, config.description_size as usize)?
            };
            if codec == AAC {
                if !valid_aac_description(&description, config.sample_rate, config.channel_count) {
                    return Ok(s::UNSUPPORTED);
                }
                description.truncate(2);
            }
            config.max_open_data = if config.max_open_data == 0 {
                DEFAULT_OPEN
            } else {
                config.max_open_data.clamp(1, MAX_OPEN)
            };
            config.max_pending_chunks = if config.max_pending_chunks == 0 {
                MAX_PENDING_CHUNKS
            } else {
                config.max_pending_chunks.min(MAX_PENDING_CHUNKS)
            };
            let status = queue(
                state,
                id,
                Task::Configure(decoder.epoch, codec, config, description),
            );
            if status != s::SUCCESS {
                return Ok(status);
            }
            let decoder = state.audio_decoders.get_mut(&id).unwrap();
            decoder.serial = serial;
            decoder.configured = false;
            decoder.key_required = true;
            decoder.waiting = None;
            decoder.stalled_on_outputs = false;
            decoder.pending_limit = config.max_pending_chunks;
            if arg(2) != 0 {
                guest.put(arg(2), serial)?;
            }
        }
        "wmediaAudioDecoderDecode" => {
            let Some(decoder) = state.audio_decoders.get(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            if !decoder.configured {
                return Ok(if decoder.pending != 0 {
                    s::BUSY
                } else {
                    s::INVALID_STATE
                });
            }
            let chunk = guest.get::<a::Chunk>(arg(1))?;
            if chunk.next_in_chain != 0 || chunk.flags & a::chunk_flags::DISCONTINUITY != 0 {
                return Ok(s::UNSUPPORTED);
            }
            if chunk.size == 0 {
                return Ok(s::INVALID_ARGUMENT);
            }
            if chunk.size as usize > MAX_AUDIO_PACKET {
                return Ok(s::LIMIT_EXCEEDED);
            }
            if decoder.key_required && chunk.flags & a::chunk_flags::KEY == 0 {
                return Ok(s::KEY_REQUIRED);
            }
            let can_emit = can_emit(&chunk);
            let output_full = can_emit && output_full(state, id, decoder);
            if decoder.pending >= decoder.pending_limit || output_full {
                let decoder = state.audio_decoders.get_mut(&id).unwrap();
                decoder.waiting = Some(can_emit);
                if output_full && !decoder.stalled_on_outputs {
                    decoder.stalled_on_outputs = true;
                    progress(state, id, a::event_type::DECODER_STALLED, time);
                    *wake_embedder = true;
                }
                return Ok(s::WOULD_BLOCK);
            }
            let bytes = guest.get_bytes(chunk.data, chunk.size as usize)?;
            return Ok(queue(state, id, Task::Decode(decoder.epoch, chunk, bytes)));
        }
        "wmediaAudioDecoderDrain" => {
            let Some(decoder) = state.audio_decoders.get(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            if decoder.pending != 0 {
                return Ok(s::BUSY);
            }
            if !decoder.configured {
                return Ok(s::INVALID_STATE);
            }
            let instance = decoder.instance;
            if !state.room(instance, 1) {
                return Ok(s::LIMIT_EXCEEDED);
            }
            let header =
                decoder.header::<a::DrainCompletedEvent>(id, a::event_type::DRAIN_COMPLETED, time);
            state.audio_decoders.get_mut(&id).unwrap().key_required = true;
            state.enqueue(
                instance,
                id,
                None,
                None,
                a::DrainCompletedEvent {
                    header,
                    tag: args[1].unwrap_i64() as u64,
                    status: s::SUCCESS,
                    reserved: 0,
                },
            );
            *wake_embedder = true;
        }
        "wmediaAudioDecoderReset" => {
            let Some(decoder) = state.audio_decoders.get_mut(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            if decoder.pending != 0 && !decoder.configured {
                return Ok(s::BUSY);
            }
            if arg(1) != 0 {
                guest.check(arg(1), u32::SIZE)?;
            }
            let Some(epoch) = decoder.epoch.checked_add(1) else {
                return Ok(s::LIMIT_EXCEEDED);
            };
            if !decoder.signal_worker() {
                return Ok(s::LOST);
            }
            let instance = decoder.instance;
            state.instances.get_mut(&instance).unwrap().reserved -= decoder.pending as usize;
            decoder.tasks.clear();
            decoder.tasks.push_back(Task::Reset);
            decoder.epoch = epoch;
            decoder.pending = 0;
            decoder.pending_outputs = 0;
            decoder.key_required = true;
            decoder.waiting = None;
            decoder.stalled_on_outputs = false;
            state.clear_records(instance, id);
            *wake_embedder = notify_all_writable(state, time);
            if arg(1) != 0 {
                guest.put(arg(1), epoch)?;
            }
        }
        "wmediaAudioDecoderGetState" => {
            let Some(decoder) = state.audio_decoders.get(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            let open = open_audio_data(state, id);
            guest.put(
                arg(1),
                a::DecoderState {
                    state: if decoder.configured {
                        a::decoder_state_value::CONFIGURED
                    } else {
                        a::decoder_state_value::UNCONFIGURED
                    },
                    epoch: decoder.epoch,
                    config_serial: decoder.serial,
                    flags: (u32::from(decoder.key_required) * a::decoder_state_flags::KEY_REQUIRED)
                        | (u32::from(decoder.stalled_on_outputs)
                            * a::decoder_state_flags::STALLED_ON_OUTPUTS),
                    pending_chunks: decoder.pending,
                    max_pending_chunks: decoder.pending_limit,
                    open_frames: open,
                    max_open_frames: decoder.open_limit,
                    support_class: if decoder.configured {
                        a::support_class::SOFTWARE
                    } else {
                        a::support_class::NONE
                    },
                    ..Default::default()
                },
            )?;
        }
        "wmediaAudioDecoderDestroy" => {
            drop_decoder(state, id);
            *wake_embedder = notify_all_writable(state, time);
        }
        "wmediaAudioDataGetInfo"
        | "wmediaAudioDataCopyTo"
        | "wmediaAudioDataClone"
        | "wmediaAudioDataClose" => {
            let Some(data) = get_data(state, id) else {
                return Ok(s::INVALID_HANDLE);
            };
            match name {
                "wmediaAudioDataGetInfo" => guest.put(arg(1), data.info)?,
                "wmediaAudioDataCopyTo" => {
                    let options = if arg(1) == 0 {
                        Default::default()
                    } else {
                        guest.get(arg(1))?
                    };
                    return audio_copy(guest, data, options, arg(2), arg(3), arg(4));
                }
                "wmediaAudioDataClone" => {
                    if audio_handle_load(state) >= MAX_HANDLES - MAX_DECODERS {
                        return Ok(s::LIMIT_EXCEEDED);
                    }
                    let data = Arc::clone(data);
                    guest.check(arg(1), u32::SIZE)?;
                    let Some(handle) = state.id() else {
                        return Ok(s::LIMIT_EXCEEDED);
                    };
                    guest.put(arg(1), handle)?;
                    state.audio_data.insert(handle, data);
                    state.delivered.insert(handle);
                }
                _ => {
                    state.audio_data.remove(&id);
                    state.delivered.remove(&id);
                    *wake_embedder = notify_all_writable(state, time);
                }
            }
        }
        _ => return Ok(s::UNIMPLEMENTED),
    }
    Ok(s::SUCCESS)
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn aac_lc_accepts_ffmpeg_sync_extension_with_sbr_absent() {
        assert!(valid_aac_description(&[0x12, 0x10], 44_100, 2));
        assert!(valid_aac_description(&[0x12, 0x10, 0, 0, 0], 44_100, 2));
        assert!(valid_aac_description(
            &[0x12, 0x10, 0x56, 0xe5, 0x00],
            44_100,
            2,
        ));
    }

    #[test]
    fn aac_lc_rejects_sbr_and_malformed_sync_extensions() {
        for description in [
            &[0x12, 0x10, 0x56, 0xe5, 0x80][..],
            &[0x12, 0x10, 0x56, 0xe5],
            &[0x12, 0x10, 0x56, 0xe5, 0x00, 0x01],
            &[0x12, 0x11, 0x56, 0xe5, 0x00],
        ] {
            assert!(!valid_aac_description(description, 44_100, 2));
        }
    }
}
