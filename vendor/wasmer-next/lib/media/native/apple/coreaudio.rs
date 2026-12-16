//! CoreAudio output for the Apple Wasmer media handler.
use std::sync::atomic::AtomicU64;

use super::*;

const MAX_OUTPUTS: usize = 8;
const MIN_CAPACITY: u32 = 256;
const MAX_CAPACITY: u32 = 262144;
const POSITION_INTERVAL: Duration = Duration::from_millis(20);

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeConfig {
    sample_rate: u32,
    channels: u32,
    capacity: u32,
    threshold: u32,
}

#[repr(C)]
#[derive(Default)]
struct NativePosition {
    written: u64,
    played: u64,
    host_ns: u64,
    output_latency_ns: u64,
    underrun_frames: u64,
    writable_generation: u64,
    underrun_count: u32,
    sample_rate: u32,
    device_rate: u32,
    capacity: u32,
    queued: u32,
    device_generation: u32,
    running: bool,
    estimated: bool,
    latency_unknown: bool,
}

extern "C" {
    fn wmedia_coreaudio_open(config: &NativeConfig, output: &mut *mut c_void) -> i32;
    fn wmedia_coreaudio_start(output: *mut c_void) -> i32;
    fn wmedia_coreaudio_pause(output: *mut c_void) -> i32;
    fn wmedia_coreaudio_close(output: *mut c_void) -> i32;
    fn wmedia_coreaudio_write(output: *mut c_void, samples: *const f32, frames: usize) -> usize;
    fn wmedia_coreaudio_discard(output: *mut c_void) -> usize;
    fn wmedia_coreaudio_volume(output: *mut c_void, gain: f32) -> bool;
    fn wmedia_coreaudio_position(output: *mut c_void, position: &mut NativePosition);
    fn wmedia_coreaudio_default_sample_rate() -> u32;
}

struct AudioUnit(NonNull<c_void>);
// The backend allows calls serialized by a mutex. CoreAudio owns the render callback.
unsafe impl Send for AudioUnit {}

impl AudioUnit {
    fn open(config: NativeConfig) -> Option<Self> {
        let mut unit = ptr::null_mut();
        let status = unsafe { wmedia_coreaudio_open(&config, &mut unit) };
        if status == 0 {
            NonNull::new(unit).map(Self)
        } else {
            None
        }
    }

    fn position(&self) -> NativePosition {
        let mut position = NativePosition::default();
        unsafe { wmedia_coreaudio_position(self.0.as_ptr(), &mut position) };
        position
    }
}

impl Drop for AudioUnit {
    fn drop(&mut self) {
        // The backend retains the callback's context if the unit refuses disposal.
        unsafe { wmedia_coreaudio_close(self.0.as_ptr()) };
    }
}

#[derive(Clone, Copy)]
struct Playback {
    running: bool,
    gain: f32,
}

#[derive(Default)]
struct SharedUnit {
    audio: Mutex<Option<AudioUnit>>,
    // Discard advances this while holding both the scope and the audio lock.
    // The worker reads it under the audio lock when sampling and the scope
    // lock when publishing.
    discard_generation: AtomicU64,
}

pub(super) struct Output {
    pub(super) instance: u32,
    config: NativeConfig,
    unit: Arc<SharedUnit>,
    desired: Arc<Mutex<Playback>>,
    wake: SyncSender<()>,
    position: Option<a::AudioPosition>,
    reported_writable_generation: u64,
}

impl Output {
    fn create(
        scope: &Arc<Scope>,
        instance: u32,
        handle: u32,
        config: NativeConfig,
    ) -> std::io::Result<Self> {
        let unit = Arc::new(SharedUnit::default());
        let desired = Arc::new(Mutex::new(Playback {
            running: false,
            gain: 1.0,
        }));
        let (wake, receive) = mpsc::sync_channel(1);
        let scope = Arc::downgrade(scope);
        let worker_unit = Arc::clone(&unit);
        let worker_desired = Arc::clone(&desired);
        std::thread::Builder::new()
            .name("wasmer-media-coreaudio".into())
            .spawn(move || {
                output_worker(scope, handle, config, worker_unit, worker_desired, receive)
            })?;
        Ok(Self {
            instance,
            config,
            unit,
            desired,
            wake,
            position: None,
            reported_writable_generation: 0,
        })
    }

    fn discard(&mut self) -> usize {
        let discarded = {
            let audio = self.unit.audio.lock().unwrap();
            let discarded = audio.as_ref().map_or(0, |unit| unsafe {
                wmedia_coreaudio_discard(unit.0.as_ptr())
            });
            self.unit.discard_generation.fetch_add(1, Ordering::Relaxed);
            discarded
        };
        if let Some(position) = &mut self.position {
            position.queued_frames = 0;
        }
        let _ = self.wake.try_send(());
        discarded
    }
}

fn output_worker(
    weak_scope: Weak<Scope>,
    handle: u32,
    config: NativeConfig,
    unit: Arc<SharedUnit>,
    desired: Arc<Mutex<Playback>>,
    receive: Receiver<()>,
) {
    let opened = AudioUnit::open(config);
    *unit.audio.lock().unwrap() = opened;
    loop {
        let Some(scope) = weak_scope.upgrade() else {
            break;
        };
        let (position, writable_generation, discard_generation) = {
            let guard = unit.audio.lock().unwrap();
            let discard_generation = unit.discard_generation.load(Ordering::Relaxed);
            if let Some(unit) = guard.as_ref() {
                let playback = *desired.lock().unwrap();
                let should_run = playback.running;
                let current = unit.position();
                let host_time = scope.time();
                unsafe { wmedia_coreaudio_volume(unit.0.as_ptr(), playback.gain) };
                let mut failed = false;
                if current.running != should_run {
                    let operation = if should_run {
                        wmedia_coreaudio_start
                    } else {
                        wmedia_coreaudio_pause
                    };
                    failed = unsafe { operation(unit.0.as_ptr()) } != 0;
                }
                let (current, host_time) = if current.running != should_run {
                    (unit.position(), scope.time())
                } else {
                    (current, host_time)
                };
                let state = if failed {
                    a::audio_output_state::FAILED
                } else if current.running {
                    a::audio_output_state::RUNNING
                } else if current.device_rate == 0 {
                    a::audio_output_state::NO_DEVICE
                } else {
                    a::audio_output_state::PAUSED
                };
                let flags = (u32::from(current.estimated) * a::audio_position_flags::ESTIMATED)
                    | (u32::from(current.latency_unknown)
                        * a::audio_position_flags::LATENCY_UNKNOWN);
                (
                    a::AudioPosition {
                        frames_written: current.written,
                        frames_played: current.played,
                        host_time,
                        output_latency: current.output_latency_ns,
                        underrun_frames: current.underrun_frames,
                        underrun_count: current.underrun_count,
                        state,
                        flags,
                        sample_rate: current.sample_rate,
                        device_sample_rate: current.device_rate,
                        buffer_frames: current.capacity,
                        queued_frames: current.queued,
                        device_generation: current.device_generation,
                    },
                    current.writable_generation,
                    discard_generation,
                )
            } else {
                (
                    a::AudioPosition {
                        state: a::audio_output_state::FAILED,
                        host_time: scope.time(),
                        sample_rate: config.sample_rate,
                        buffer_frames: config.capacity,
                        ..Default::default()
                    },
                    0,
                    discard_generation,
                )
            }
        };
        if !publish(
            &scope,
            handle,
            position,
            writable_generation,
            discard_generation,
        ) {
            break;
        }
        // Releasing the scope can close the channel while the worker waits.
        drop(scope);
        let running = position.state == a::audio_output_state::RUNNING;
        if running {
            if matches!(
                receive.recv_timeout(POSITION_INTERVAL),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ) {
                break;
            }
        } else if receive.recv().is_err() {
            break;
        }
    }
    unit.audio.lock().unwrap().take();
}

fn publish(
    scope: &Scope,
    handle: u32,
    position: a::AudioPosition,
    writable_generation: u64,
    discard_generation: u64,
) -> bool {
    let mut state = scope.state.lock().unwrap();
    let Some(output) = state.audio_outputs.get_mut(&handle) else {
        return false;
    };
    if output.unit.discard_generation.load(Ordering::Relaxed) != discard_generation {
        // The discard already queued another sample.
        return true;
    }
    let instance = output.instance;
    let changed = output.position.is_none_or(|old| {
        old.state != position.state || old.device_generation != position.device_generation
    });
    // A paused sample must leave the generation pending for the next start.
    let writable = position.state == a::audio_output_state::RUNNING
        && output.reported_writable_generation != writable_generation;
    if writable {
        output.reported_writable_generation = writable_generation;
    }
    output.position = Some(position);
    let header = |size, event_type| a::EventHeader {
        size,
        event_type,
        source: handle,
        timestamp: position.host_time,
        ..Default::default()
    };
    if changed {
        let event_type = a::event_type::AUDIO_OUTPUT_STATE_CHANGED;
        state.enqueue(
            instance,
            handle,
            None,
            Some(event_type),
            a::AudioOutputStateChangedEvent {
                header: header(a::AudioOutputStateChangedEvent::SIZE as u32, event_type),
                state: position.state,
                device_generation: position.device_generation,
                sample_rate: position.sample_rate,
                device_sample_rate: position.device_sample_rate,
                buffer_frames: position.buffer_frames,
                reserved: 0,
            },
        );
    }
    if writable {
        let event_type = a::event_type::AUDIO_OUTPUT_WRITABLE;
        state.enqueue(
            instance,
            handle,
            None,
            Some(event_type),
            a::AudioOutputWritableEvent {
                header: header(a::AudioOutputWritableEvent::SIZE as u32, event_type),
                free_frames: position
                    .buffer_frames
                    .saturating_sub(position.queued_frames),
                reserved: 0,
            },
        );
    }
    drop(state);
    if changed || writable {
        scope.wake();
    }
    true
}

pub(super) fn dispatch(
    scope: &Arc<Scope>,
    state: &mut State,
    name: &str,
    guest: &Guest<'_>,
    args: &[Value],
) -> Result<u32, RuntimeError> {
    let arg = |index: usize| args[index].unwrap_i32() as u32;
    let id = arg(0);
    match name {
        "wmediaInstanceGetAudioOutputInfo" | "wmediaInstanceCreateAudioOutput" => {
            if !state.instances.contains_key(&id) {
                return Ok(s::INVALID_HANDLE);
            }
            if name == "wmediaInstanceGetAudioOutputInfo" {
                let rate = unsafe { wmedia_coreaudio_default_sample_rate() };
                if rate == 0 {
                    return Ok(s::UNSUPPORTED);
                }
                guest.put(
                    arg(1),
                    a::AudioOutputInfo {
                        preferred_sample_rate: rate,
                        max_channel_count: 2,
                        min_buffer_frames: MIN_CAPACITY,
                        default_buffer_frames: rate / 2,
                        max_buffer_frames: MAX_CAPACITY,
                        ..Default::default()
                    },
                )?;
                return Ok(s::SUCCESS);
            }
            let descriptor = if arg(1) == 0 {
                a::AudioOutputDescriptor::default()
            } else {
                guest.get::<a::AudioOutputDescriptor>(arg(1))?
            };
            if descriptor.next_in_chain != 0
                || descriptor.channel_mask != 0
                || !matches!(
                    descriptor.format,
                    a::audio_sample_format::DEFAULT | a::audio_sample_format::F32
                )
            {
                return Ok(s::UNSUPPORTED);
            }
            if descriptor.channel_count > 2
                || (descriptor.sample_rate != 0
                    && !(8000..=192000).contains(&descriptor.sample_rate))
            {
                return Ok(s::INVALID_ARGUMENT);
            }
            if state.audio_outputs.len() >= MAX_OUTPUTS {
                return Ok(s::LIMIT_EXCEEDED);
            }
            guest.check(arg(2), u32::SIZE)?;
            let Some(handle) = state.id() else {
                return Ok(s::LIMIT_EXCEEDED);
            };
            let rate = if descriptor.sample_rate == 0 {
                let rate = unsafe { wmedia_coreaudio_default_sample_rate() };
                if rate == 0 {
                    return Ok(s::UNSUPPORTED);
                }
                rate
            } else {
                descriptor.sample_rate
            };
            let capacity = if descriptor.buffer_frames == 0 {
                rate / 2
            } else {
                descriptor.buffer_frames.clamp(MIN_CAPACITY, MAX_CAPACITY)
            };
            let config = NativeConfig {
                sample_rate: rate,
                channels: if descriptor.channel_count == 0 {
                    2
                } else {
                    descriptor.channel_count
                },
                capacity,
                threshold: descriptor.writable_threshold.min(capacity),
            };
            let Ok(output) = Output::create(scope, id, handle, config) else {
                return Ok(s::ERROR);
            };
            guest.put(arg(2), handle)?;
            state.audio_outputs.insert(handle, output);
        }
        "wmediaAudioOutputDestroy" => {
            if let Some(output) = state.audio_outputs.remove(&id) {
                state.clear_records(output.instance, id);
            }
        }
        "wmediaAudioOutputWriteData" => {
            let Some(data) = audiotoolbox::get_data(state, arg(1)) else {
                return Ok(s::INVALID_HANDLE);
            };
            let Some(output) = state.audio_outputs.get(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            if data.info.sample_rate != output.config.sample_rate
                || data.info.channel_count != output.config.channels
            {
                return Ok(s::UNSUPPORTED);
            }
            let (offset, frames) = (arg(2), arg(3));
            if offset
                .checked_add(frames)
                .is_none_or(|end| end > data.info.frame_count)
            {
                return Ok(s::INVALID_ARGUMENT);
            }
            guest.check(arg(4), u32::SIZE)?;
            let guard = output.unit.audio.lock().unwrap();
            let Some(unit) = guard.as_ref() else {
                return Ok(s::PENDING);
            };
            let samples = &data.samples[(offset * output.config.channels) as usize..];
            let written = unsafe {
                wmedia_coreaudio_write(unit.0.as_ptr(), samples.as_ptr(), frames as usize)
            };
            guest.put(arg(4), written as u32)?;
            let _ = output.wake.try_send(());
        }
        _ => {
            let Some(output) = state.audio_outputs.get_mut(&id) else {
                return Ok(s::INVALID_HANDLE);
            };
            match name {
                "wmediaAudioOutputGetPosition" => {
                    guest.check(arg(1), a::AudioPosition::SIZE)?;
                    let Some(position) = output.position else {
                        return Ok(s::PENDING);
                    };
                    guest.put(arg(1), position)?;
                }
                "wmediaAudioOutputStart" | "wmediaAudioOutputPause" => {
                    output.desired.lock().unwrap().running = name.ends_with("Start");
                    let _ = output.wake.try_send(());
                }
                "wmediaAudioOutputSetVolume" => {
                    let gain = args[1].unwrap_f32();
                    if !(0.0..=1.0).contains(&gain) {
                        return Ok(s::INVALID_ARGUMENT);
                    }
                    output.desired.lock().unwrap().gain = gain;
                    if let Some(unit) = output.unit.audio.lock().unwrap().as_ref() {
                        unsafe { wmedia_coreaudio_volume(unit.0.as_ptr(), gain) };
                    }
                }
                "wmediaAudioOutputDiscard" => {
                    if arg(1) != 0 {
                        guest.check(arg(1), u64::SIZE)?;
                    }
                    let discarded = output.discard();
                    if arg(1) != 0 {
                        guest.put(arg(1), discarded as u64)?;
                    }
                }
                "wmediaAudioOutputWrite" => {
                    guest.check(arg(3), u32::SIZE)?;
                    let frames = arg(2).min(output.config.capacity) as usize;
                    if frames == 0 {
                        guest.put(arg(3), 0u32)?;
                        return Ok(s::SUCCESS);
                    }
                    let bytes =
                        guest.get_bytes(arg(1), frames * output.config.channels as usize * 4)?;
                    let samples = bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|bits| {
                            let sample = f32::from_le_bytes(*bits);
                            if sample.is_finite() {
                                sample
                            } else {
                                0.0
                            }
                        })
                        .collect::<Vec<_>>();
                    let guard = output.unit.audio.lock().unwrap();
                    let Some(unit) = guard.as_ref() else {
                        return Ok(s::PENDING);
                    };
                    let frames = unsafe {
                        wmedia_coreaudio_write(unit.0.as_ptr(), samples.as_ptr(), frames)
                    };
                    guest.put(arg(3), frames as u32)?;
                    let _ = output.wake.try_send(());
                }
                _ => return Ok(s::UNIMPLEMENTED),
            }
        }
    }
    Ok(s::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE: u32 = 1;
    const OUTPUT: u32 = 2;

    fn add_output(scope: &Scope) -> Receiver<()> {
        let (wake, receive) = mpsc::sync_channel(1);
        let mut state = scope.state.lock().unwrap();
        state.instances.insert(INSTANCE, Instance::default());
        state.audio_outputs.insert(
            OUTPUT,
            Output {
                instance: INSTANCE,
                config: NativeConfig {
                    sample_rate: 48_000,
                    channels: 2,
                    capacity: 256,
                    threshold: 128,
                },
                unit: Arc::new(SharedUnit::default()),
                desired: Arc::new(Mutex::new(Playback {
                    running: false,
                    gain: 1.0,
                })),
                wake,
                position: None,
                reported_writable_generation: 0,
            },
        );
        receive
    }

    #[test]
    fn paused_output_defers_writable_until_running() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = Arc::clone(&wakes);
        let scope = Scope {
            event_waker: Some(Arc::new(move || {
                wake_count.fetch_add(1, Ordering::Relaxed);
            })),
            ..Default::default()
        };
        let _receive = add_output(&scope);
        let paused = a::AudioPosition {
            host_time: 25,
            state: a::audio_output_state::PAUSED,
            buffer_frames: 256,
            queued_frames: 64,
            ..Default::default()
        };

        // The ring crossed its writable threshold just before pausing.
        assert!(publish(&scope, OUTPUT, paused, 1, 0));
        assert!(publish(&scope, OUTPUT, paused, 1, 0));
        {
            let mut state = scope.state.lock().unwrap();
            let records = &mut state.instances.get_mut(&INSTANCE).unwrap().records;
            let event = a::EventHeader::read(&records.pop_front().unwrap().bytes);
            assert_eq!(event.event_type, a::event_type::AUDIO_OUTPUT_STATE_CHANGED);
            assert!(records.is_empty());
        }

        let running = a::AudioPosition {
            host_time: 50,
            state: a::audio_output_state::RUNNING,
            ..paused
        };
        assert!(publish(&scope, OUTPUT, running, 1, 0));
        // A repeat observation of the same generation queues no new event.
        assert!(publish(&scope, OUTPUT, running, 1, 0));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);

        let state = scope.state.lock().unwrap();
        assert_eq!(
            state.audio_outputs[&OUTPUT].position.unwrap().host_time,
            running.host_time
        );
        let records = &state.instances[&INSTANCE].records;
        assert_eq!(records.len(), 2);
        let event = a::AudioOutputWritableEvent::read(&records[1].bytes);
        assert_eq!(
            event.header.event_type,
            a::event_type::AUDIO_OUTPUT_WRITABLE
        );
        assert_eq!(event.header.timestamp, running.host_time);
        assert_eq!(event.free_frames, 192);
    }

    #[test]
    fn discard_updates_position_and_rejects_pre_discard_samples() {
        let scope = Scope::default();
        let receive = add_output(&scope);
        let before = a::AudioPosition {
            state: a::audio_output_state::RUNNING,
            host_time: 10,
            buffer_frames: 256,
            queued_frames: 128,
            ..Default::default()
        };
        assert!(publish(&scope, OUTPUT, before, 0, 0));

        let in_flight = a::AudioPosition {
            host_time: 20,
            queued_frames: 64,
            ..before
        };
        {
            let mut state = scope.state.lock().unwrap();
            let output = state.audio_outputs.get_mut(&OUTPUT).unwrap();
            output.discard();
            assert_eq!(output.position.unwrap().queued_frames, 0);
        }
        assert_eq!(receive.try_recv(), Ok(()));

        // This sample was taken before the discard, but arrives after it.
        assert!(publish(&scope, OUTPUT, in_flight, 1, 0));
        {
            let state = scope.state.lock().unwrap();
            let position = state.audio_outputs[&OUTPUT].position.unwrap();
            assert_eq!(position.host_time, before.host_time);
            assert_eq!(position.queued_frames, 0);
            assert_eq!(state.instances[&INSTANCE].records.len(), 1);
        }

        let fresh = a::AudioPosition {
            host_time: 30,
            queued_frames: 32,
            ..before
        };
        assert!(publish(&scope, OUTPUT, fresh, 1, 1));
        let state = scope.state.lock().unwrap();
        let position = state.audio_outputs[&OUTPUT].position.unwrap();
        assert_eq!(position.host_time, fresh.host_time);
        assert_eq!(position.queued_frames, fresh.queued_frames);
        assert_eq!(state.instances[&INSTANCE].records.len(), 2);
    }
}
