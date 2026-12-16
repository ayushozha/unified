//! Wasmer media host backed by VideoToolbox, AudioToolbox, and CoreAudio.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use wasmer::{MemoryView, RuntimeError, Value};

use crate::abi::{self as a, status as s};
use crate::runtime::Handler;
use crate::wire::{Guest, Wire};

#[path = "audiotoolbox.rs"]
mod audiotoolbox;
#[path = "coreaudio.rs"]
mod coreaudio;

const FEATURES: [u32; 7] = [
    a::feature_name::VIDEO_DECODER,
    a::feature_name::AUDIO_OUTPUT,
    a::feature_name::AUDIO_DECODER,
    a::feature_name::SUPPORT_SYNC,
    a::feature_name::DROPPED_CHUNK_ERRORS,
    a::feature_name::VIDEO_FRAME_COPY_TO,
    a::feature_name::VIDEO_FRAME_COPY_TO_SYNC,
];
const MAX_INSTANCES: usize = 8;
const MAX_DECODERS: usize = 8;
const MAX_RECORDS: usize = 128;
const MAX_HANDLES: usize = 256;
const MAX_OPEN: u32 = 24;
const DEFAULT_OPEN: u32 = 8;
const MAX_PENDING_CHUNKS: u32 = 8;
const MAX_CHUNK: usize = 16 * 1024 * 1024;
const MAX_DESCRIPTION: usize = 64 * 1024;
const MAX_DIMENSION: u32 = 4096;
const DECODED_BUDGET: usize = 192 * 1024 * 1024;
const MAX_METAL_FRAMES: usize = 12;

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeResult {
    status: u32,
    native_status: i32,
}

impl NativeResult {
    const DROPPED: u32 = 6;

    fn status(self) -> u32 {
        match self.status {
            0 => s::SUCCESS,
            1 => s::INVALID_ARGUMENT,
            2 => s::UNSUPPORTED,
            3 => s::LIMIT_EXCEEDED,
            4 => s::WOULD_BLOCK,
            5 => s::KEY_REQUIRED,
            7 => s::LOST,
            _ => s::ERROR,
        }
    }
}

#[repr(C)]
struct NativeConfig {
    codec: u32,
    width: u32,
    height: u32,
    hardware: u32,
    description: *const u8,
    description_size: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NativeInfo {
    width: u32,
    height: u32,
    reorder_depth: u32,
    bit_depth: u8,
    primaries: u8,
    transfer: u8,
    matrix: u8,
    range_known: bool,
    full_range: bool,
    hardware: bool,
}

#[repr(C)]
struct NativeInput {
    data: *const u8,
    size: usize,
    timestamp: i64,
    duration: i64,
    cookie: u64,
    key: bool,
    decode_only: bool,
}

#[repr(C)]
struct NativeOutput {
    buffer: *mut c_void,
    timestamp: i64,
    duration: i64,
    cookie: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NativeMetalPlane {
    texture: *mut c_void,
    width: u32,
    height: u32,
}

extern "C" {
    fn wmAppleVideoDecoderCreate(
        config: *const NativeConfig,
        info: *mut NativeInfo,
        output: *mut *mut c_void,
    ) -> NativeResult;
    fn wmAppleVideoDecoderDecode(decoder: *mut c_void, input: *const NativeInput) -> NativeResult;
    fn wmAppleVideoDecoderDrain(decoder: *mut c_void) -> NativeResult;
    fn wmAppleVideoDecoderReset(decoder: *mut c_void) -> NativeResult;
    fn wmAppleVideoDecoderPop(decoder: *mut c_void, output: *mut NativeOutput) -> bool;
    fn wmAppleVideoDecoderBufferedFrames(decoder: *mut c_void) -> usize;
    fn wmAppleVideoDecoderDestroy(decoder: *mut c_void);
    fn wmAppleVideoFrameCopy(
        buffer: *mut c_void,
        destination: *mut u8,
        capacity: usize,
        size: *mut usize,
        strides: *mut u32,
        chroma_offset: *mut u32,
    ) -> NativeResult;
    fn CVPixelBufferRelease(buffer: *mut c_void);
    fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    fn wmAppleRetainSurface(buffer: *mut c_void) -> *mut c_void;
    fn wmAppleReleaseSurface(surface: *mut c_void);
    fn wmAppleCreateMetalPlanes(
        buffer: *mut c_void,
        device: *mut c_void,
        context: *const AtomicUsize,
        release_context: extern "C" fn(*const AtomicUsize),
        output: *mut NativeMetalPlane,
    ) -> bool;
}

struct Session {
    decoder: NonNull<c_void>,
    info: NativeInfo,
}

impl Session {
    fn new(codec: u32, config: a::VideoDecoderConfig, bytes: &[u8]) -> Result<Self, NativeResult> {
        let config = NativeConfig {
            codec,
            width: config.coded_width,
            height: config.coded_height,
            hardware: config.hardware,
            description: bytes.as_ptr(),
            description_size: bytes.len(),
        };
        let mut info = NativeInfo::default();
        let mut decoder = ptr::null_mut();
        let result = unsafe { wmAppleVideoDecoderCreate(&config, &mut info, &mut decoder) };
        NonNull::new(decoder)
            .map(|decoder| Self { decoder, info })
            .ok_or(result)
    }

    fn pop(&self, instance: u32, decoder: u32) -> Vec<Frame> {
        let mut frames = Vec::new();
        loop {
            let mut output = std::mem::MaybeUninit::<NativeOutput>::uninit();
            if !unsafe { wmAppleVideoDecoderPop(self.decoder.as_ptr(), output.as_mut_ptr()) } {
                break;
            }
            let output = unsafe { output.assume_init() };
            let buffer = NonNull::new(output.buffer).expect("successful pop transfers a frame");
            let (width, height) = unsafe {
                (
                    CVPixelBufferGetWidth(output.buffer) as u32,
                    CVPixelBufferGetHeight(output.buffer) as u32,
                )
            };
            frames.push(Frame {
                instance,
                decoder,
                buffer,
                info: a::VideoFrameInfo {
                    timestamp: output.timestamp,
                    duration: output.duration.max(0) as u64,
                    cookie: output.cookie,
                    flags: a::video_frame_flags::READABLE
                        | if output.duration >= 0 {
                            a::video_frame_flags::HAS_DURATION
                        } else {
                            0
                        }
                        | if self.info.hardware {
                            a::video_frame_flags::HARDWARE_BACKED
                        } else {
                            0
                        },
                    format: if self.info.bit_depth == 10 {
                        a::pixel_format::P010
                    } else {
                        a::pixel_format::NV12
                    },
                    coded_width: width,
                    coded_height: height,
                    visible_width: width,
                    visible_height: height,
                    display_width: width,
                    display_height: height,
                    bit_depth: u32::from(self.info.bit_depth),
                    color_space: a::ColorSpace {
                        primaries: self.info.primaries,
                        transfer: self.info.transfer,
                        matrix: self.info.matrix,
                        range: u8::from(self.info.range_known) + u8::from(self.info.full_range),
                    },
                    ..Default::default()
                },
            });
        }
        frames
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { wmAppleVideoDecoderDestroy(self.decoder.as_ptr()) }
    }
}

struct Frame {
    instance: u32,
    decoder: u32,
    buffer: NonNull<c_void>,
    info: a::VideoFrameInfo,
}

// The buffer is retained, immutable, and read through calls serialized by the scope mutex.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { CVPixelBufferRelease(self.buffer.as_ptr()) }
    }
}

/// A media scope with native video and audio decoding and audio output.
///
/// Decoder work runs on dedicated workers. Use the same scope for Wasmer
/// registrations that share media handles.
#[derive(Default)]
pub struct AppleMedia {
    scope: Arc<Scope>,
}

/// Compatibility name for embedders using the original video host.
pub type AppleVideo = AppleMedia;

impl AppleMedia {
    /// Wake the embedder's event loop when a media worker finishes work or a
    /// guest call queues a media event.
    ///
    /// The callback may run on worker or guest threads and should return promptly.
    pub fn with_event_waker(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            scope: Arc::new(Scope {
                event_waker: Some(wake),
                ..Default::default()
            }),
        }
    }
}

struct Scope {
    start: Instant,
    event_waker: Option<Arc<dyn Fn() + Send + Sync>>,
    state: Mutex<State>,
    ready: Condvar,
    metal_frames: Arc<AtomicUsize>,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            event_waker: None,
            state: Mutex::default(),
            ready: Condvar::new(),
            metal_frames: Arc::default(),
        }
    }
}

extern "C" fn release_metal_frame(context: *const AtomicUsize) {
    let counter = unsafe { Arc::from_raw(context) };
    counter.fetch_sub(1, Ordering::Relaxed);
}

/// Pins a decoded IOSurface outside the decoder's pool for GPU access.
pub struct VideoSurface {
    surface: NonNull<c_void>,
    counter: Arc<AtomicUsize>,
}

// The IOSurface reference and use count are retained across threads. The
// lease does not expose CPU pixel access or mutate the surface contents.
unsafe impl Send for VideoSurface {}
unsafe impl Sync for VideoSurface {}

impl VideoSurface {
    pub fn as_ptr(&self) -> NonNull<c_void> {
        self.surface
    }
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        unsafe { wmAppleReleaseSurface(self.surface.as_ptr()) };
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

impl AppleMedia {
    /// Retain the IOSurface of a delivered NV12 frame on the host.
    pub fn retain_video_surface(&self, id: u32) -> Option<VideoSurface> {
        let state = self
            .scope
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let frame = state.delivered_frame(id)?;
        if frame.info.format != a::pixel_format::NV12 {
            return None;
        }
        let counter = &self.scope.metal_frames;
        if counter.fetch_add(1, Ordering::Relaxed) >= MAX_METAL_FRAMES {
            counter.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        let Some(surface) = NonNull::new(unsafe { wmAppleRetainSurface(frame.buffer.as_ptr()) })
        else {
            counter.fetch_sub(1, Ordering::Relaxed);
            return None;
        };
        Some(VideoSurface {
            surface,
            counter: Arc::clone(counter),
        })
    }

    /// Create native R8 and RG8 Metal textures backed by a delivered NV12 frame.
    /// Each result contains one owned `MTLTexture` reference and its dimensions.
    /// Both textures keep the decoder surface pinned through GPU completion.
    ///
    /// # Safety
    /// `device` must be a live pointer to an `id<MTLDevice>`. The caller must
    /// take ownership of both returned texture references and release each once.
    pub unsafe fn create_metal_plane_textures(
        &self,
        id: u32,
        device: NonNull<c_void>,
    ) -> Option<[(NonNull<c_void>, [u32; 2]); 2]> {
        let frame = self
            .scope
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .delivered_frame(id)?
            .clone();
        if frame.info.format != a::pixel_format::NV12 {
            return None;
        }
        let counter = &self.scope.metal_frames;
        if counter.fetch_add(1, Ordering::Relaxed) >= MAX_METAL_FRAMES {
            counter.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        let context = Arc::into_raw(Arc::clone(counter));
        let mut output = [NativeMetalPlane::default(); 2];
        if !unsafe {
            wmAppleCreateMetalPlanes(
                frame.buffer.as_ptr(),
                device.as_ptr(),
                context,
                release_metal_frame,
                output.as_mut_ptr(),
            )
        } {
            release_metal_frame(context);
            return None;
        }
        Some(output.map(|plane| {
            (
                NonNull::new(plane.texture).expect("Metal returned both plane textures"),
                [plane.width, plane.height],
            )
        }))
    }
}

impl Scope {
    fn wake(&self) {
        self.ready.notify_all();
        if let Some(waker) = &self.event_waker {
            waker();
        }
    }

    fn time(&self) -> u64 {
        self.start
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

#[derive(Default)]
struct State {
    next: u32,
    instances: HashMap<u32, Instance>,
    decoders: HashMap<u32, Decoder>,
    frames: HashMap<u32, Arc<Frame>>,
    delivered: HashSet<u32>,
    audio_outputs: HashMap<u32, coreaudio::Output>,
    audio_decoders: HashMap<u32, audiotoolbox::AudioDecoder>,
    audio_data: HashMap<u32, Arc<audiotoolbox::Data>>,
}

#[derive(Default)]
struct Instance {
    records: VecDeque<Record>,
    reserved: usize,
    woken: bool,
}

struct Record {
    decoder: u32,
    frame: Option<u32>,
    mailbox: Option<u32>,
    bytes: Vec<u8>,
}

struct Decoder {
    instance: u32,
    wake: SyncSender<()>,
    commands: VecDeque<Command>,
    epoch: u32,
    serial: u32,
    configured: bool,
    key_required: bool,
    support_class: u32,
    open_limit: u32,
    buffered: usize,
    control: Option<(Control, usize)>,
    pending_limit: u32,
    pending_chunks: u32,
    pending_bytes: usize,
    pending_outputs: usize,
    waiting: Option<DecodeWait>,
    stalled: bool,
}

#[derive(Clone, Copy)]
enum Control {
    Configure,
    Drain(u64),
}

#[derive(Clone, Copy)]
struct DecodeWait {
    bytes: usize,
    can_emit: bool,
}

impl Decoder {
    fn signal_worker(&self) -> bool {
        signal_worker(&self.wake)
    }

    fn busy(&self) -> bool {
        self.control.is_some() || self.pending_chunks != 0
    }

    fn input_full(&self, bytes: usize) -> bool {
        self.pending_chunks >= self.pending_limit || self.pending_bytes + bytes > MAX_CHUNK
    }

    fn clear_pending(&mut self) -> (Option<Control>, usize) {
        self.commands.clear();
        self.pending_bytes = 0;
        self.pending_outputs = 0;
        let pending = std::mem::take(&mut self.pending_chunks) as usize;
        let (control, reserved) = self
            .control
            .take()
            .map_or((None, 0), |(kind, count)| (Some(kind), count));
        (control, pending + reserved)
    }
}

enum Command {
    Configure(u32, u32, a::VideoDecoderConfig, Vec<u8>),
    Decode(u32, a::Chunk, Vec<u8>),
    Drain(u32, u64),
    Reset,
}

enum Completion {
    Configured(Result<NativeInfo, NativeResult>, a::VideoDecoderConfig),
    Decoded(NativeResult, a::Chunk),
    Drained(NativeResult, u64),
}

fn signal_worker(wake: &SyncSender<()>) -> bool {
    // A queued signal already guarantees the worker will inspect its queue.
    !matches!(wake.try_send(()), Err(TrySendError::Disconnected(())))
}

fn decoder_event_header<T: Wire>(
    id: u32,
    kind: u32,
    epoch: u32,
    serial: u32,
    time: u64,
) -> a::EventHeader {
    a::EventHeader {
        size: T::SIZE as u32,
        event_type: kind,
        source: id,
        epoch,
        config_serial: serial,
        timestamp: time,
        ..Default::default()
    }
}

fn open_outputs<T>(
    outputs: &HashMap<u32, Arc<T>>,
    belongs_to_decoder: impl Fn(&T) -> bool,
) -> usize {
    outputs
        .values()
        .filter(|output| belongs_to_decoder(output))
        .map(Arc::as_ptr)
        .collect::<HashSet<_>>()
        .len()
}

fn spawn_worker(scope: Weak<Scope>, instance: u32, id: u32, rx: Receiver<()>) {
    let mut session: Option<Session> = None;
    loop {
        let command = {
            let Some(scope) = scope.upgrade() else { break };
            let mut state = scope.state.lock().unwrap();
            let Some(decoder) = state.decoders.get_mut(&id) else {
                break;
            };
            decoder.commands.pop_front()
        };
        let Some(command) = command else {
            if rx.recv().is_err() {
                break;
            }
            continue;
        };
        let (epoch, completion) = match command {
            Command::Configure(epoch, codec, config, bytes) => {
                let created = Session::new(codec, config, &bytes);
                let outcome = created
                    .as_ref()
                    .map(|session| session.info)
                    .map_err(|error| *error);
                session = created.ok();
                (epoch, Completion::Configured(outcome, config))
            }
            Command::Decode(epoch, chunk, bytes) => {
                let input = NativeInput {
                    data: bytes.as_ptr(),
                    size: bytes.len(),
                    timestamp: chunk.timestamp,
                    duration: if chunk.flags & a::chunk_flags::HAS_DURATION != 0 {
                        chunk.duration as i64
                    } else {
                        -1
                    },
                    cookie: chunk.cookie,
                    key: chunk.flags & a::chunk_flags::KEY != 0,
                    decode_only: chunk.flags & a::chunk_flags::DECODE_ONLY != 0,
                };
                let result = session.as_ref().map_or(
                    NativeResult {
                        status: 1,
                        native_status: 0,
                    },
                    |session| unsafe {
                        wmAppleVideoDecoderDecode(session.decoder.as_ptr(), &input)
                    },
                );
                if result.status == 7 {
                    if let Some(session) = &session {
                        unsafe {
                            wmAppleVideoDecoderReset(session.decoder.as_ptr());
                        }
                    }
                }
                (epoch, Completion::Decoded(result, chunk))
            }
            Command::Drain(epoch, tag) => {
                let result = session.as_ref().map_or(
                    NativeResult {
                        status: 1,
                        native_status: 0,
                    },
                    |session| unsafe { wmAppleVideoDecoderDrain(session.decoder.as_ptr()) },
                );
                (epoch, Completion::Drained(result, tag))
            }
            Command::Reset => {
                if let Some(session) = &session {
                    unsafe {
                        wmAppleVideoDecoderReset(session.decoder.as_ptr());
                    }
                }
                continue;
            }
        };
        let frames = session
            .as_ref()
            .map_or_else(Vec::new, |session| session.pop(instance, id));
        let buffered = session.as_ref().map_or(0, |session| unsafe {
            wmAppleVideoDecoderBufferedFrames(session.decoder.as_ptr())
        });
        let Some(scope) = scope.upgrade() else { break };
        let mut state = scope.state.lock().unwrap();
        state.complete(id, epoch, completion, frames, buffered, scope.time());
        drop(state);
        scope.wake();
    }
}

impl State {
    fn id(&mut self) -> Option<u32> {
        self.next = self.next.checked_add(1)?;
        Some(self.next)
    }

    fn enqueue<T: Wire>(
        &mut self,
        instance: u32,
        decoder: u32,
        frame: Option<u32>,
        mailbox: Option<u32>,
        event: T,
    ) {
        let mut bytes = vec![0; T::SIZE];
        event.write(&mut bytes);
        let records = &mut self.instances.get_mut(&instance).unwrap().records;
        if let Some(kind) = mailbox {
            records.retain(|record| record.decoder != decoder || record.mailbox != Some(kind));
        }
        records.push_back(Record {
            decoder,
            frame,
            mailbox,
            bytes,
        });
    }

    fn header<T: Wire>(&self, id: u32, kind: u32, time: u64) -> a::EventHeader {
        let decoder = &self.decoders[&id];
        decoder_event_header::<T>(id, kind, decoder.epoch, decoder.serial, time)
    }

    fn room(&self, instance: u32, records: usize) -> bool {
        let instance = &self.instances[&instance];
        instance
            .records
            .iter()
            .filter(|r| r.mailbox.is_none())
            .count()
            + instance.reserved
            + records
            <= MAX_RECORDS
    }

    fn delivered_frame(&self, id: u32) -> Option<&Arc<Frame>> {
        self.delivered
            .contains(&id)
            .then(|| self.frames.get(&id))
            .flatten()
    }

    fn notify_all_writable(&mut self, time: u64) -> bool {
        let ids = self.decoders.keys().copied().collect::<Vec<_>>();
        let mut queued = false;
        for id in ids {
            queued |= self.notify_writable(id, time);
        }
        queued
    }

    fn open(&self, id: u32) -> usize {
        open_outputs(&self.frames, |frame| frame.decoder == id)
    }

    fn handle_load(&self) -> usize {
        self.frames.len()
            + self
                .decoders
                .values()
                .map(|decoder| decoder.buffered + decoder.pending_outputs)
                .sum::<usize>()
    }

    fn output_full(&self, id: u32, decoder: &Decoder) -> bool {
        self.open(id) + decoder.buffered + decoder.pending_outputs >= decoder.open_limit as usize
            || self.handle_load() >= MAX_HANDLES
    }

    fn progress(&mut self, id: u32, kind: u32, time: u64) {
        let decoder = &self.decoders[&id];
        self.enqueue(
            decoder.instance,
            id,
            None,
            Some(kind),
            a::DecoderWritableEvent {
                header: self.header::<a::DecoderWritableEvent>(id, kind, time),
                pending_chunks: decoder.pending_chunks,
                open_frames: self.open(id) as u32,
            },
        );
    }

    fn notify_writable(&mut self, id: u32, time: u64) -> bool {
        let decoder = &self.decoders[&id];
        let Some(wait) = decoder.waiting else {
            return false;
        };
        if decoder.control.is_some()
            || !decoder.configured
            || decoder.input_full(wait.bytes)
            || (wait.can_emit && self.output_full(id, decoder))
        {
            return false;
        }
        let decoder = self.decoders.get_mut(&id).unwrap();
        decoder.waiting = None;
        decoder.stalled = false;
        self.progress(id, a::event_type::DECODER_WRITABLE, time);
        true
    }

    fn clear_records(&mut self, instance: u32, id: u32) {
        self.instances
            .get_mut(&instance)
            .unwrap()
            .records
            .retain(|record| {
                if record.decoder != id {
                    return true;
                }
                if let Some(frame) = record.frame {
                    self.frames.remove(&frame);
                    self.audio_data.remove(&frame);
                }
                false
            });
    }

    fn complete(
        &mut self,
        id: u32,
        epoch: u32,
        completion: Completion,
        frames: Vec<Frame>,
        buffered: usize,
        time: u64,
    ) {
        let Some(decoder) = self
            .decoders
            .get_mut(&id)
            .filter(|decoder| decoder.epoch == epoch)
        else {
            return;
        };
        let reservation = match &completion {
            Completion::Decoded(_, chunk) => {
                decoder.pending_chunks -= 1;
                decoder.pending_bytes -= chunk.size as usize;
                decoder.pending_outputs -=
                    usize::from(chunk.flags & a::chunk_flags::DECODE_ONLY == 0);
                1
            }
            _ => {
                let Some((_, reservation)) = decoder.control.take() else {
                    return;
                };
                reservation
            }
        };
        let instance = decoder.instance;
        decoder.buffered = buffered;
        self.instances.get_mut(&instance).unwrap().reserved -= reservation;
        for frame in frames {
            let Some(handle) = self.id() else { break };
            let header = self.header::<a::VideoFrameOutputEvent>(
                id,
                a::event_type::VIDEO_FRAME_OUTPUT,
                time,
            );
            let info = frame.info;
            self.frames.insert(handle, Arc::new(frame));
            self.enqueue(
                instance,
                id,
                Some(handle),
                None,
                a::VideoFrameOutputEvent {
                    header,
                    frame: handle,
                    info,
                    ..Default::default()
                },
            );
        }

        match completion {
            Completion::Configured(Ok(info), config) => {
                let bytes_per_sample = if info.bit_depth == 10 { 2 } else { 1 };
                let stride = (info.width as usize * bytes_per_sample).div_ceil(256) * 256;
                let rows = (info.height as usize).div_ceil(32) * 32;
                let budget = (DECODED_BUDGET / (stride * rows * 3 / 2)) as u32;
                let minimum = info.reorder_depth + 2;
                let decoder = self.decoders.get_mut(&id).unwrap();
                decoder.open_limit = if config.max_open_frames == 0 {
                    DEFAULT_OPEN
                } else {
                    config.max_open_frames
                }
                .clamp(minimum, MAX_OPEN)
                .min(budget);
                decoder.pending_limit = config.max_pending_chunks.clamp(1, MAX_PENDING_CHUNKS);
                decoder.configured = true;
                decoder.support_class = if info.hardware {
                    a::support_class::HARDWARE
                } else {
                    a::support_class::SOFTWARE
                };
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DecoderConfiguredEvent {
                        header: self.header::<a::DecoderConfiguredEvent>(
                            id,
                            a::event_type::DECODER_CONFIGURED,
                            time,
                        ),
                        support_class: self.decoders[&id].support_class,
                        max_open_frames: self.decoders[&id].open_limit,
                        max_pending_chunks: self.decoders[&id].pending_limit,
                        reorder_depth: info.reorder_depth,
                    },
                );
            }
            Completion::Configured(Err(result), _) => {
                let decoder = self.decoders.get_mut(&id).unwrap();
                decoder.configured = false;
                decoder.support_class = a::support_class::NONE;
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DecoderErrorEvent {
                        header: self.header::<a::DecoderErrorEvent>(
                            id,
                            a::event_type::DECODER_ERROR,
                            time,
                        ),
                        error_class: match result.status {
                            2 => a::error_class::UNSUPPORTED,
                            1 => a::error_class::DATA,
                            3 => a::error_class::RESOURCE,
                            _ => a::error_class::INTERNAL,
                        },
                        reserved: 0,
                    },
                );
            }
            // An earlier queued chunk may have been dropped after these
            // deltas were accepted. The worker can still recover at a key.
            Completion::Decoded(result, chunk)
                if matches!(result.status, 5 | NativeResult::DROPPED) =>
            {
                self.decoders.get_mut(&id).unwrap().key_required = true;
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::ChunkDroppedEvent {
                        header: self.header::<a::ChunkDroppedEvent>(
                            id,
                            a::event_type::CHUNK_DROPPED,
                            time,
                        ),
                        cookie: chunk.cookie,
                        error_class: a::error_class::DATA,
                        reserved: 0,
                    },
                );
            }
            Completion::Decoded(result, _) if result.status == 7 => {
                let decoder = self.decoders.get_mut(&id).unwrap();
                let (_, reserved) = decoder.clear_pending();
                decoder.key_required = true;
                decoder.waiting = None;
                decoder.stalled = false;
                if let Some(epoch) = decoder.epoch.checked_add(1) {
                    decoder.epoch = epoch;
                } else {
                    decoder.configured = false;
                }
                self.instances.get_mut(&instance).unwrap().reserved -= reserved;
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DecoderInterruptedEvent {
                        header: self.header::<a::DecoderInterruptedEvent>(
                            id,
                            a::event_type::DECODER_INTERRUPTED,
                            time,
                        ),
                        reason: a::interruption_reason::SESSION_LOST,
                        reserved: 0,
                    },
                );
            }
            Completion::Decoded(result, _) if result.status != 0 => {
                let decoder = self.decoders.get_mut(&id).unwrap();
                let (_, reserved) = decoder.clear_pending();
                decoder.configured = false;
                decoder.waiting = None;
                decoder.stalled = false;
                self.instances.get_mut(&instance).unwrap().reserved -= reserved;
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DecoderErrorEvent {
                        header: self.header::<a::DecoderErrorEvent>(
                            id,
                            a::event_type::DECODER_ERROR,
                            time,
                        ),
                        error_class: a::error_class::INTERNAL,
                        reserved: 0,
                    },
                );
            }
            Completion::Decoded(_, _) => {
                self.decoders.get_mut(&id).unwrap().key_required = false;
            }
            Completion::Drained(result, tag) => {
                self.enqueue(
                    instance,
                    id,
                    None,
                    None,
                    a::DrainCompletedEvent {
                        header: self.header::<a::DrainCompletedEvent>(
                            id,
                            a::event_type::DRAIN_COMPLETED,
                            time,
                        ),
                        tag,
                        status: result.status(),
                        reserved: 0,
                    },
                );
            }
        }
        self.notify_all_writable(time);
    }

    fn schedule(&mut self, id: u32, command: Command, reservation: usize) -> u32 {
        let decoder = &self.decoders[&id];
        let instance = decoder.instance;
        if !self.room(instance, reservation) {
            return s::LIMIT_EXCEEDED;
        }
        if !decoder.signal_worker() {
            return s::LOST;
        }
        let decoder = self.decoders.get_mut(&id).unwrap();
        match &command {
            Command::Configure(..) => decoder.control = Some((Control::Configure, reservation)),
            Command::Drain(_, tag) => decoder.control = Some((Control::Drain(*tag), reservation)),
            Command::Decode(_, chunk, _) => {
                decoder.pending_chunks += 1;
                decoder.pending_bytes += chunk.size as usize;
                decoder.pending_outputs +=
                    usize::from(chunk.flags & a::chunk_flags::DECODE_ONLY == 0);
            }
            Command::Reset => unreachable!("reset cancels pending work"),
        }
        decoder.commands.push_back(command);
        self.instances.get_mut(&instance).unwrap().reserved += reservation;
        s::SUCCESS
    }
}

fn get_codec_bytes(
    guest: &Guest<'_>,
    string: a::StringView,
    max_length: u32,
) -> Result<Option<Vec<u8>>, RuntimeError> {
    if string.length != a::STRLEN {
        return if (4..=max_length).contains(&string.length) {
            guest
                .get_bytes(string.data, string.length as usize)
                .map(Some)
        } else {
            Ok(None)
        };
    }
    let mut bytes = Vec::new();
    for offset in 0..=max_length {
        let Some(address) = string.data.checked_add(offset) else {
            return Ok(None);
        };
        let byte = guest.get::<u8>(address)?;
        if byte == 0 {
            return Ok(Some(bytes));
        }
        bytes.push(byte);
    }
    Ok(None)
}

fn get_codec(guest: &Guest<'_>, string: a::StringView) -> Result<Option<u32>, RuntimeError> {
    let Some(bytes) = get_codec_bytes(guest, string, 63)? else {
        return Ok(None);
    };
    let Some((family, detail)) = bytes.split_first_chunk::<4>() else {
        return Ok(None);
    };
    if !detail.is_empty()
        && (detail[0] != b'.'
            || detail.len() == 1
            || !detail[1..]
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'.'))
    {
        return Ok(None);
    }
    Ok(match family {
        b"avc1" | b"avc3" => Some(u32::from_be_bytes(*b"avc1")),
        b"hvc1" | b"hev1" => Some(u32::from_be_bytes(*b"hvc1")),
        _ => None,
    })
}

impl Handler for AppleMedia {
    fn call(
        &self,
        import: &'static a::Import,
        args: &[Value],
        memory: Option<MemoryView<'_>>,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<u32, RuntimeError> {
        let arg = |index: usize| args[index].unwrap_i32() as u32;
        let long = |index: usize| args[index].unwrap_i64() as u64;
        let id = if args.is_empty() { 0 } else { arg(0) };
        match import.name {
            "wmediaGetVersion" => return Ok(a::ABI_VERSION),
            "wmediaHasFeature" => return Ok(u32::from(FEATURES.contains(&id))),
            _ => {}
        }
        let Some(memory) = memory else {
            return Ok(s::UNIMPLEMENTED);
        };
        let guest = Guest(memory);
        let time = self.scope.time();
        let mut state = self.scope.state.lock().unwrap();
        let mut wake_embedder = false;
        match import.name {
            "wmediaGetFeatures" => {
                if id != 0 {
                    guest.check(arg(1), id.min(FEATURES.len() as u32) as usize * 4)?;
                }
                guest.put(arg(2), FEATURES.len() as u32)?;
                for (index, feature) in FEATURES.iter().take(id as usize).enumerate() {
                    guest.put(arg(1) + index as u32 * 4, *feature)?;
                }
            }
            "wmediaCreateInstance" => {
                if id != 0 {
                    let desc = guest.get::<a::InstanceDescriptor>(id)?;
                    if desc.next_in_chain != 0
                        || !matches!(desc.abi_version, 0 | a::ABI_VERSION)
                        || desc.required_feature_count > FEATURES.len() as u32
                    {
                        return Ok(s::UNSUPPORTED);
                    }
                    if desc.required_feature_count != 0 {
                        let features = guest.get_bytes(
                            desc.required_features,
                            desc.required_feature_count as usize * 4,
                        )?;
                        let (features, _) = features.as_chunks::<4>();
                        if !features
                            .iter()
                            .all(|bytes| FEATURES.contains(&u32::from_le_bytes(*bytes)))
                        {
                            return Ok(s::UNSUPPORTED);
                        }
                    }
                }
                if state.instances.len() >= MAX_INSTANCES {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                let Some(instance) = state.id() else {
                    return Ok(s::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), instance)?;
                state.instances.insert(instance, Instance::default());
            }
            "wmediaInstanceDestroy" => {
                state.instances.remove(&id);
                state.decoders.retain(|_, decoder| decoder.instance != id);
                state
                    .audio_outputs
                    .retain(|_, output| output.instance != id);
                state
                    .audio_decoders
                    .retain(|_, decoder| decoder.instance != id);
                state.audio_data.retain(|_, data| data.instance != id);
                state.frames.retain(|_, frame| frame.instance != id);
                let state = &mut *state;
                state.delivered.retain(|id| {
                    state.frames.contains_key(id) || state.audio_data.contains_key(id)
                });
                wake_embedder = state.notify_all_writable(time);
                wake_embedder |= audiotoolbox::notify_all_writable(state, time);
            }
            "wmediaInstanceGetInfo" => {
                if !state.instances.contains_key(&id) {
                    return Ok(s::INVALID_HANDLE);
                }
                guest.put(
                    arg(1),
                    a::InstanceInfo {
                        host_kind: a::host_kind::NATIVE,
                        abi_version: a::ABI_VERSION,
                        max_chunk_bytes: MAX_CHUNK as u32,
                        max_pending_requests: MAX_RECORDS as u32,
                        default_max_open_frames: DEFAULT_OPEN,
                        capability_generation: 1,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaInstanceGetTime" => {
                if !state.instances.contains_key(&id) {
                    return Ok(s::INVALID_HANDLE);
                }
                guest.put(arg(1), time)?;
            }
            "wmediaInstanceWake" => {
                let Some(instance) = state.instances.get_mut(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                instance.woken = true;
            }
            "wmediaInstanceWaitEvents" => {
                guest.check(arg(2), 4)?;
                let waiting = |state: &mut State| {
                    state
                        .instances
                        .get(&id)
                        .is_some_and(|instance| instance.records.is_empty() && !instance.woken)
                };
                let cut_short;
                (state, cut_short) = crate::runtime::wait_while(
                    &self.scope.ready,
                    state,
                    long(1),
                    interrupted,
                    waiting,
                );
                let Some(instance) = state.instances.get_mut(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                let reasons = (u32::from(!instance.records.is_empty()) * a::wait_reasons::EVENTS)
                    | (u32::from(std::mem::take(&mut instance.woken)) * a::wait_reasons::WOKEN)
                    | (u32::from(cut_short) * a::wait_reasons::INTERRUPTED);
                guest.put(arg(2), reasons)?;
            }
            "wmediaInstancePollEvents" => {
                let state = &mut *state;
                let Some(instance) = state.instances.get_mut(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                let (buffer, capacity, written) = (arg(1), arg(2), arg(3));
                if capacity < a::MAX_EVENT_SIZE as u32 {
                    guest.put(written, a::MAX_EVENT_SIZE as u32)?;
                    return Ok(s::BUFFER_TOO_SMALL);
                }
                if buffer % 8 != 0 {
                    return Ok(s::INVALID_ARGUMENT);
                }
                guest.check(buffer, capacity as usize)?;
                guest.check(written, 4)?;
                let mut size = 0;
                while let Some(record) = instance.records.front() {
                    let next = size + record.bytes.len() as u32;
                    if next > capacity {
                        break;
                    }
                    guest.put_bytes(buffer + size, &record.bytes)?;
                    size = next;
                    if let Some(frame) = record.frame {
                        state.delivered.insert(frame);
                    }
                    instance.records.pop_front();
                }
                guest.put(written, size)?;
            }
            "wmediaInstanceGetSupport" => {
                if !state.instances.contains_key(&id) {
                    return Ok(s::INVALID_HANDLE);
                }
                let query = guest.get::<a::SupportQuery>(arg(1))?;
                let audio_supported = audiotoolbox::supported(&guest, query)?;
                let eligible = query.next_in_chain == 0
                    && query.kind == a::codec_kind::VIDEO_DECODE
                    && query.usage == a::support_usage::GUEST_FRAMES
                    && query.hardware <= a::hardware_preference::REQUIRE_HARDWARE
                    && query.coded_width <= MAX_DIMENSION
                    && query.coded_height <= MAX_DIMENSION
                    && get_codec(&guest, query.codec)?.is_some();
                guest.put(
                    arg(2),
                    a::SupportInfo {
                        support_class: if audio_supported {
                            a::support_class::SOFTWARE
                        } else if eligible {
                            a::support_class::UNKNOWN
                        } else {
                            a::support_class::NONE
                        },
                        generation: 1,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaInstanceCreateVideoDecoder" => {
                if !state.instances.contains_key(&id) {
                    return Ok(s::INVALID_HANDLE);
                }
                if state.decoders.len() >= MAX_DECODERS {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                guest.check(arg(1), 4)?;
                let Some(decoder) = state.id() else {
                    return Ok(s::LIMIT_EXCEEDED);
                };
                let (wake, rx) = mpsc::sync_channel(1);
                let scope = Arc::downgrade(&self.scope);
                if std::thread::Builder::new()
                    .name("wasmer-media-videotoolbox".into())
                    .spawn(move || spawn_worker(scope, id, decoder, rx))
                    .is_err()
                {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                guest.put(arg(1), decoder)?;
                state.decoders.insert(
                    decoder,
                    Decoder {
                        instance: id,
                        wake,
                        commands: VecDeque::new(),
                        epoch: 0,
                        serial: 0,
                        configured: false,
                        key_required: true,
                        support_class: a::support_class::NONE,
                        open_limit: DEFAULT_OPEN,
                        buffered: 0,
                        control: None,
                        pending_limit: 1,
                        pending_chunks: 0,
                        pending_bytes: 0,
                        pending_outputs: 0,
                        waiting: None,
                        stalled: false,
                    },
                );
            }
            "wmediaVideoDecoderConfigure" => {
                let Some(decoder) = state.decoders.get(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                if decoder.busy() || decoder.buffered != 0 {
                    return Ok(s::BUSY);
                }
                let config = guest.get::<a::VideoDecoderConfig>(arg(1))?;
                if config.next_in_chain != 0
                    || config.target.id != [0, 0]
                    || config.description_size == 0
                {
                    return Ok(s::UNSUPPORTED);
                }
                let Some(codec) = get_codec(&guest, config.codec)? else {
                    return Ok(s::UNSUPPORTED);
                };
                if config.coded_width == 0
                    || config.coded_height == 0
                    || config.hardware > a::hardware_preference::REQUIRE_HARDWARE
                {
                    return Ok(s::INVALID_ARGUMENT);
                }
                if config.coded_width > MAX_DIMENSION
                    || config.coded_height > MAX_DIMENSION
                    || config.description_size as usize > MAX_DESCRIPTION
                {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                let Some(serial) = decoder.serial.checked_add(1) else {
                    return Ok(s::LIMIT_EXCEEDED);
                };
                if arg(2) != 0 {
                    guest.check(arg(2), 4)?
                }
                let description =
                    guest.get_bytes(config.description, config.description_size as usize)?;
                let epoch = decoder.epoch;
                let status =
                    state.schedule(id, Command::Configure(epoch, codec, config, description), 1);
                if status != s::SUCCESS {
                    return Ok(status);
                }
                let decoder = state.decoders.get_mut(&id).unwrap();
                decoder.serial = serial;
                decoder.key_required = true;
                if arg(2) != 0 {
                    guest.put(arg(2), serial)?
                }
            }
            "wmediaVideoDecoderDecode" => {
                let Some(decoder) = state.decoders.get(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                if matches!(decoder.control, Some((Control::Configure, _))) {
                    return Ok(s::BUSY);
                }
                if !decoder.configured {
                    return Ok(s::INVALID_STATE);
                }
                let chunk = guest.get::<a::Chunk>(arg(1))?;
                if chunk.next_in_chain != 0 || chunk.flags & a::chunk_flags::DISCONTINUITY != 0 {
                    return Ok(s::UNSUPPORTED);
                }
                if chunk.size == 0
                    || (chunk.flags & a::chunk_flags::HAS_DURATION != 0
                        && chunk.duration > i64::MAX as u64)
                {
                    return Ok(s::INVALID_ARGUMENT);
                }
                if chunk.size as usize > MAX_CHUNK {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                if decoder.key_required && chunk.flags & a::chunk_flags::KEY == 0 {
                    return Ok(s::KEY_REQUIRED);
                }
                let can_emit = chunk.flags & a::chunk_flags::DECODE_ONLY == 0;
                let bytes = chunk.size as usize;
                let stall = can_emit && state.output_full(id, decoder);
                if decoder.control.is_some() || decoder.input_full(bytes) || stall {
                    let decoder = state.decoders.get_mut(&id).unwrap();
                    let notify = stall && !decoder.stalled;
                    decoder.waiting = Some(DecodeWait { bytes, can_emit });
                    decoder.stalled |= stall;
                    if notify {
                        state.progress(id, a::event_type::DECODER_STALLED, time);
                        drop(state);
                        self.scope.wake();
                    }
                    return Ok(s::WOULD_BLOCK);
                }
                let epoch = decoder.epoch;
                let data = guest.get_bytes(chunk.data, bytes)?;
                let status = state.schedule(id, Command::Decode(epoch, chunk, data), 1);
                if status != s::SUCCESS {
                    return Ok(status);
                }
                state.decoders.get_mut(&id).unwrap().key_required = false;
            }
            "wmediaVideoDecoderDrain" => {
                let Some(decoder) = state.decoders.get(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                if decoder.busy() {
                    return Ok(s::BUSY);
                }
                if !decoder.configured {
                    return Ok(s::INVALID_STATE);
                }
                let (tag, epoch, reserve) = (long(1), decoder.epoch, decoder.buffered + 1);
                let status = state.schedule(id, Command::Drain(epoch, tag), reserve);
                if status != s::SUCCESS {
                    return Ok(status);
                }
                state.decoders.get_mut(&id).unwrap().key_required = true;
            }
            "wmediaVideoDecoderReset" => {
                let Some(decoder) = state.decoders.get(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                if matches!(decoder.control, Some((Control::Configure, _))) {
                    return Ok(s::BUSY);
                }
                let Some(epoch) = decoder.epoch.checked_add(1) else {
                    return Ok(s::LIMIT_EXCEEDED);
                };
                if arg(1) != 0 {
                    guest.check(arg(1), 4)?
                }
                if !decoder.signal_worker() {
                    return Ok(s::LOST);
                }
                let decoder = state.decoders.get_mut(&id).unwrap();
                let instance = decoder.instance;
                let (control, reserved) = decoder.clear_pending();
                decoder.commands.push_back(Command::Reset);
                decoder.epoch = epoch;
                decoder.key_required = true;
                decoder.buffered = 0;
                decoder.stalled = false;
                decoder.waiting = None;
                state.clear_records(instance, id);
                state.instances.get_mut(&instance).unwrap().reserved -= reserved;
                if let Some(Control::Drain(tag)) = control {
                    let header = state.header::<a::DrainCompletedEvent>(
                        id,
                        a::event_type::DRAIN_COMPLETED,
                        time,
                    );
                    state.enqueue(
                        instance,
                        id,
                        None,
                        None,
                        a::DrainCompletedEvent {
                            header,
                            tag,
                            status: s::CANCELLED,
                            reserved: 0,
                        },
                    );
                    wake_embedder = true;
                }
                wake_embedder |= state.notify_all_writable(time);
                if arg(1) != 0 {
                    guest.put(arg(1), epoch)?
                }
            }
            "wmediaVideoDecoderGetState" => {
                let Some(decoder) = state.decoders.get(&id) else {
                    return Ok(s::INVALID_HANDLE);
                };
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
                        flags: (u32::from(decoder.key_required)
                            * a::decoder_state_flags::KEY_REQUIRED)
                            | (u32::from(decoder.stalled)
                                * a::decoder_state_flags::STALLED_ON_OUTPUTS)
                            | match decoder.control {
                                Some((Control::Configure, _)) => {
                                    a::decoder_state_flags::CONFIGURE_PENDING
                                }
                                Some((Control::Drain(_), _)) => a::decoder_state_flags::DRAINING,
                                _ => 0,
                            },
                        pending_chunks: decoder.pending_chunks,
                        max_pending_chunks: decoder.pending_limit,
                        open_frames: state.open(id) as u32,
                        max_open_frames: decoder.open_limit,
                        support_class: decoder.support_class,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaVideoDecoderDestroy" => {
                if let Some(mut decoder) = state.decoders.remove(&id) {
                    state.clear_records(decoder.instance, id);
                    let (_, reserved) = decoder.clear_pending();
                    state.instances.get_mut(&decoder.instance).unwrap().reserved -= reserved;
                    wake_embedder = state.notify_all_writable(time);
                }
            }
            "wmediaVideoFrameGetInfo" => {
                let Some(frame) = state.delivered_frame(id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                guest.put(arg(1), frame.info)?;
            }
            "wmediaVideoFrameClone" => {
                let Some(frame) = state.delivered_frame(id).cloned() else {
                    return Ok(s::INVALID_HANDLE);
                };
                if state.handle_load() >= MAX_HANDLES {
                    return Ok(s::LIMIT_EXCEEDED);
                }
                let Some(clone) = state.id() else {
                    return Ok(s::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), clone)?;
                state.frames.insert(clone, frame);
                state.delivered.insert(clone);
            }
            "wmediaVideoFrameClose" => {
                if state.delivered.remove(&id) {
                    state.frames.remove(&id);
                    wake_embedder = state.notify_all_writable(time);
                }
            }
            "wmediaInstanceGetAudioOutputInfo"
            | "wmediaInstanceCreateAudioOutput"
            | "wmediaAudioOutputGetPosition"
            | "wmediaAudioOutputWrite"
            | "wmediaAudioOutputStart"
            | "wmediaAudioOutputPause"
            | "wmediaAudioOutputDiscard"
            | "wmediaAudioOutputSetVolume"
            | "wmediaAudioOutputDestroy"
            | "wmediaAudioOutputWriteData" => {
                return coreaudio::dispatch(&self.scope, &mut state, import.name, &guest, args);
            }
            "wmediaInstanceCreateAudioDecoder"
            | "wmediaAudioDecoderConfigure"
            | "wmediaAudioDecoderDecode"
            | "wmediaAudioDecoderReset"
            | "wmediaAudioDecoderDrain"
            | "wmediaAudioDecoderGetState"
            | "wmediaAudioDecoderDestroy"
            | "wmediaAudioDataGetInfo"
            | "wmediaAudioDataCopyTo"
            | "wmediaAudioDataClone"
            | "wmediaAudioDataClose" => {
                let result = audiotoolbox::dispatch(
                    &self.scope,
                    &mut state,
                    import.name,
                    &guest,
                    args,
                    &mut wake_embedder,
                );
                drop(state);
                if wake_embedder {
                    self.scope.wake();
                }
                return result;
            }
            "wmediaVideoFrameCopyTo" => {
                let Some(frame) = state.delivered_frame(id) else {
                    return Ok(s::INVALID_HANDLE);
                };
                return copy_frame(
                    &guest,
                    frame,
                    arg(1),
                    arg(2),
                    arg(3),
                    arg(4),
                    arg(5),
                    arg(6),
                );
            }
            _ => return Ok(s::UNIMPLEMENTED),
        }
        drop(state);
        if wake_embedder {
            self.scope.wake();
        } else {
            self.scope.ready.notify_all();
        }
        Ok(s::SUCCESS)
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_frame(
    guest: &Guest<'_>,
    frame: &Frame,
    options: u32,
    output: u32,
    capacity: u32,
    written: u32,
    plane_ptr: u32,
    plane_count: u32,
) -> Result<u32, RuntimeError> {
    if options != 0 {
        let options = guest.get::<a::VideoFrameCopyOptions>(options)?;
        if options.next_in_chain != 0
            || options.plane_count != 0
            || (options.format != 0 && options.format != frame.info.format)
            || options.rect.x != 0
            || options.rect.y != 0
            || (options.rect.width != 0 && options.rect.width != frame.info.coded_width)
            || (options.rect.height != 0 && options.rect.height != frame.info.coded_height)
        {
            return Ok(s::UNSUPPORTED);
        }
    }
    let mut size = 0;
    let mut strides = [0; 2];
    let mut chroma_offset = 0;
    let status = unsafe {
        wmAppleVideoFrameCopy(
            frame.buffer.as_ptr(),
            ptr::null_mut(),
            0,
            &mut size,
            strides.as_mut_ptr(),
            &mut chroma_offset,
        )
    }
    .status();
    if status != s::SUCCESS {
        return Ok(status);
    }
    guest.put(written, size as u32)?;
    if plane_count != 0 {
        let planes_have_room = plane_ptr == 0 || guest.get::<u32>(plane_count)? >= 2;
        guest.put(plane_count, 2u32)?;
        if !planes_have_room {
            return Ok(s::BUFFER_TOO_SMALL);
        }
    }
    if output == 0 || capacity < size as u32 {
        return Ok(s::BUFFER_TOO_SMALL);
    }
    guest.check(output, size)?;
    if plane_ptr != 0 {
        if plane_count == 0 {
            return Ok(s::INVALID_ARGUMENT);
        }
        guest.check(plane_ptr, 2 * a::PlaneLayout::SIZE)?;
    }
    let mut bytes = vec![0; size];
    let status = unsafe {
        wmAppleVideoFrameCopy(
            frame.buffer.as_ptr(),
            bytes.as_mut_ptr(),
            size,
            &mut size,
            strides.as_mut_ptr(),
            &mut chroma_offset,
        )
    }
    .status();
    if status != s::SUCCESS {
        return Ok(status);
    }
    guest.put_bytes(output, &bytes)?;
    if plane_ptr != 0 {
        guest.put(
            plane_ptr,
            a::PlaneLayout {
                offset: 0,
                stride: strides[0],
            },
        )?;
        guest.put(
            plane_ptr + a::PlaneLayout::SIZE as u32,
            a::PlaneLayout {
                offset: chroma_offset,
                stride: strides[1],
            },
        )?;
    }
    Ok(s::SUCCESS)
}

#[cfg(test)]
#[path = "host_test.rs"]
mod tests;
