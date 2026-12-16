use super::*;
use crate::runtime;
use wasmer::{Imports, Instance as WasmInstance, Memory, Module, Store};

fn avc_fixture() -> (&'static [u8], &'static [u8]) {
    let source = include_bytes!("h264-test.sample");
    let description_end = 4 + u32::read(source) as usize;
    (&source[4..description_end], &source[description_end..])
}

#[test]
fn wasmer_guest_decodes_avc_and_copies_the_native_planes() {
    let (description, data) = avc_fixture();
    decode_avc_and_check_native_planes(description, data);
}

#[test]
fn wasmer_guest_decodes_avc_with_zero_avcc_chroma_format() {
    let (description, data) = avc_fixture();
    let mut description = description.to_vec();
    // The fixture's four-byte avcC extension starts with the redundant chroma format.
    let extension_offset = description.len() - 4;
    let chroma_format = &mut description[extension_offset];
    assert_eq!(*chroma_format & 3, 1);
    *chroma_format &= !3;
    decode_avc_and_check_native_planes(&description, data);
}

fn guest_module(store: &Store, imports: &[&str]) -> Module {
    let mut wat = String::from("(module");
    for &name in imports {
        let import = a::IMPORTS
            .iter()
            .find(|import| import.name == name)
            .unwrap();
        let params = import
            .params
            .iter()
            .map(|ty| match ty {
                a::WasmType::I32 => " i32",
                a::WasmType::I64 => " i64",
                a::WasmType::F32 => " f32",
            })
            .collect::<String>();
        let result = if import.result.is_some() {
            " (result i32)"
        } else {
            ""
        };
        wat.push_str(&format!(
            "(import \"{}\" \"{name}\" (func ${name} (param{params}){result}))",
            a::IMPORT_MODULE
        ));
    }
    for &name in imports {
        wat.push_str(&format!("(export \"{name}\" (func ${name}))"));
    }
    wat.push_str("(memory (export \"memory\") 1))");
    Module::new(store, wat).unwrap()
}

fn decode_avc_and_check_native_planes(description: &[u8], data: &[u8]) {
    let mut store = Store::default();
    let imports = [
        "wmediaCreateInstance",
        "wmediaInstanceCreateVideoDecoder",
        "wmediaVideoDecoderConfigure",
        "wmediaVideoDecoderDecode",
        "wmediaVideoDecoderDrain",
        "wmediaInstanceWaitEvents",
        "wmediaInstancePollEvents",
        "wmediaVideoFrameCopyTo",
        "wmediaVideoDecoderGetState",
        "wmediaVideoDecoderDestroy",
        "wmediaVideoFrameClose",
    ];
    let module = guest_module(&store, &imports);
    let mut imports = Imports::new();
    let registration = runtime::register(
        &mut store,
        &module,
        &mut imports,
        Arc::new(AppleVideo::default()),
        None,
    )
    .unwrap()
    .unwrap();
    let guest = WasmInstance::new(&mut store, &module, &imports).unwrap();
    let memory = guest.exports.get_memory("memory").unwrap();
    registration.bind_memory(&mut store, memory.clone());

    let call = |store: &mut Store, name: &str, values: &[Value]| {
        guest
            .exports
            .get_function(name)
            .unwrap()
            .call(store, values)
            .unwrap()
    };
    let i = |value: u32| Value::I32(value as i32);
    let status = |store: &mut Store, name: &str, values: &[Value]| {
        call(store, name, values)[0].unwrap_i32() as u32
    };

    let view = Guest(memory.view(&store));
    view.put_bytes(1024, b"avc1.64000d").unwrap();
    view.put_bytes(1100, description).unwrap();
    view.put_bytes(1200, data).unwrap();
    view.put(
        64,
        a::VideoDecoderConfig {
            codec: a::StringView {
                data: 1024,
                length: 11,
            },
            description: 1100,
            description_size: description.len() as u32,
            coded_width: 128,
            coded_height: 128,
            ..Default::default()
        },
    )
    .unwrap();
    view.put(
        256,
        a::Chunk {
            data: 1200,
            size: data.len() as u32,
            flags: a::chunk_flags::KEY | a::chunk_flags::HAS_DURATION,
            timestamp: 444,
            duration: 33333,
            cookie: 2026,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        status(&mut store, "wmediaCreateInstance", &[i(0), i(4)]),
        s::SUCCESS
    );
    let instance = i(Guest(memory.view(&store)).get::<u32>(4).unwrap());
    assert_eq!(
        status(
            &mut store,
            "wmediaInstanceCreateVideoDecoder",
            &[instance.clone(), i(8)]
        ),
        s::SUCCESS
    );
    let decoder = i(Guest(memory.view(&store)).get::<u32>(8).unwrap());
    assert_eq!(
        status(
            &mut store,
            "wmediaVideoDecoderConfigure",
            &[decoder.clone(), i(64), i(12)]
        ),
        s::SUCCESS
    );

    let events = |store: &mut Store| {
        assert_eq!(
            status(
                store,
                "wmediaInstanceWaitEvents",
                &[instance.clone(), Value::I64(2_000_000_000), i(16)]
            ),
            s::SUCCESS
        );
        assert_eq!(
            Guest(memory.view(store)).get::<u32>(16).unwrap(),
            a::wait_reasons::EVENTS
        );
        assert_eq!(
            status(
                store,
                "wmediaInstancePollEvents",
                &[
                    instance.clone(),
                    i(2048),
                    i(a::MAX_EVENT_SIZE as u32),
                    i(20)
                ]
            ),
            s::SUCCESS
        );
        let view = Guest(memory.view(store));
        view.get_bytes(2048, view.get::<u32>(20).unwrap() as usize)
            .unwrap()
    };
    let bytes = events(&mut store);
    let header = a::EventHeader::read(&bytes);
    assert_eq!(header.event_type, a::event_type::DECODER_CONFIGURED);
    let config = a::DecoderConfiguredEvent::read(&bytes);
    assert_eq!(config.header.config_serial, 1);

    assert_eq!(
        status(
            &mut store,
            "wmediaVideoDecoderDecode",
            &[decoder.clone(), i(256)]
        ),
        s::SUCCESS
    );
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        let result = status(
            &mut store,
            "wmediaVideoDecoderDrain",
            &[decoder.clone(), Value::I64(72)],
        );
        if result == s::SUCCESS {
            break;
        }
        assert_eq!(result, s::BUSY);
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    let mut frame = None;
    let mut complete = false;
    while !complete {
        let bytes = events(&mut store);
        let mut offset = 0;
        while offset < bytes.len() {
            let header = a::EventHeader::read(&bytes[offset..]);
            match header.event_type {
                a::event_type::VIDEO_FRAME_OUTPUT => {
                    let output = a::VideoFrameOutputEvent::read(&bytes[offset..]);
                    assert_eq!(output.info.format, a::pixel_format::NV12);
                    assert_eq!(output.info.coded_width, 128);
                    assert_eq!(output.info.coded_height, 128);
                    assert_eq!(output.info.cookie, 2026);
                    assert_eq!(output.info.timestamp, 444);
                    frame = Some(output.frame);
                }
                a::event_type::DRAIN_COMPLETED => {
                    let drained = a::DrainCompletedEvent::read(&bytes[offset..]);
                    assert_eq!(drained.status, s::SUCCESS);
                    assert_eq!(drained.tag, 72);
                    complete = true;
                }
                other => panic!("unexpected event {other}"),
            }
            offset += header.size as usize;
        }
    }
    let frame = i(frame.expect("drain produces the decoded picture"));
    call(&mut store, "wmediaVideoDecoderDestroy", &[decoder]);

    Guest(memory.view(&store)).put(24, 2u32).unwrap();
    let size = 128 * 128 * 3 / 2;
    assert_eq!(
        status(
            &mut store,
            "wmediaVideoFrameCopyTo",
            &[frame.clone(), i(0), i(16384), i(size), i(28), i(32), i(24)]
        ),
        s::SUCCESS
    );
    let view = Guest(memory.view(&store));
    assert_eq!(view.get::<u32>(28).unwrap(), size);
    assert_eq!(view.get::<a::PlaneLayout>(40).unwrap().offset, 128 * 128);
    let luma = view.get::<u8>(16384 + 64 * 128 + 64).unwrap();
    assert!((60..=68).contains(&luma), "decoded luma: {luma}");
    call(&mut store, "wmediaVideoFrameClose", &[frame]);
}

#[test]
fn video_events_from_guest_calls_wake_embedder() {
    const INSTANCE: u32 = 1;
    const DECODER: u32 = 2;
    const BLOCKER: u32 = 3;
    let wakes = Arc::new(AtomicUsize::new(0));
    let scope = Arc::new_cyclic(|scope: &Weak<Scope>| {
        let scope = scope.clone();
        let wakes = Arc::clone(&wakes);
        Scope {
            event_waker: Some(Arc::new(move || {
                let scope = scope.upgrade().unwrap();
                assert!(scope.state.try_lock().is_ok());
                wakes.fetch_add(1, Ordering::Relaxed);
            })),
            ..Default::default()
        }
    });
    let host = AppleMedia { scope };
    // Keep the channel connected without running a worker so only guest calls
    // can queue records or invoke the callback during this test.
    let (wake, _worker) = mpsc::sync_channel(1);
    {
        let mut state = host.scope.state.lock().unwrap();
        state.instances.insert(INSTANCE, Instance::default());
        for (id, buffered) in [(DECODER, 0), (BLOCKER, MAX_HANDLES)] {
            state.decoders.insert(
                id,
                Decoder {
                    instance: INSTANCE,
                    wake: wake.clone(),
                    commands: VecDeque::new(),
                    epoch: 0,
                    serial: 1,
                    configured: true,
                    key_required: false,
                    support_class: a::support_class::HARDWARE,
                    open_limit: DEFAULT_OPEN,
                    buffered,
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
    }

    let mut store = Store::default();
    let memory = Memory::new(&mut store, wasmer::MemoryType::new(1, None, false).unwrap()).unwrap();
    Guest(memory.view(&store))
        .put(
            64,
            a::Chunk {
                size: 1,
                ..Default::default()
            },
        )
        .unwrap();
    let call = |name, args: &[Value]| {
        let import = a::IMPORTS
            .iter()
            .find(|import| import.name == name)
            .unwrap();
        host.call(import, args, Some(memory.view(&store)), &|| false)
            .unwrap()
    };
    let decoder = Value::I32(DECODER as i32);
    assert_eq!(
        call(
            "wmediaVideoDecoderDecode",
            &[decoder.clone(), Value::I32(64)]
        ),
        s::WOULD_BLOCK
    );
    assert_eq!(wakes.load(Ordering::Relaxed), 1);

    call("wmediaVideoDecoderDestroy", &[Value::I32(BLOCKER as i32)]);
    assert_eq!(wakes.load(Ordering::Relaxed), 2);
    {
        let state = host.scope.state.lock().unwrap();
        let kinds = state.instances[&INSTANCE]
            .records
            .iter()
            .map(|record| a::EventHeader::read(&record.bytes).event_type)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                a::event_type::DECODER_STALLED,
                a::event_type::DECODER_WRITABLE
            ]
        );
    }

    assert_eq!(
        call(
            "wmediaVideoDecoderDrain",
            &[decoder.clone(), Value::I64(42)]
        ),
        s::SUCCESS
    );
    assert_eq!(wakes.load(Ordering::Relaxed), 2);
    assert_eq!(
        call("wmediaVideoDecoderReset", &[decoder, Value::I32(0)]),
        s::SUCCESS
    );
    assert_eq!(wakes.load(Ordering::Relaxed), 3);
    let state = host.scope.state.lock().unwrap();
    let records = &state.instances[&INSTANCE].records;
    assert_eq!(records.len(), 1);
    let drained = a::DrainCompletedEvent::read(&records[0].bytes);
    assert_eq!(drained.header.event_type, a::event_type::DRAIN_COMPLETED);
    assert_eq!(drained.status, s::CANCELLED);
    assert_eq!(drained.tag, 42);
}

struct AudioGuest {
    store: Store,
    guest: WasmInstance,
    memory: Memory,
    instance: u32,
    wake: Receiver<()>,
}

const AUDIO_CONFIG: u32 = 64;
const CHUNK: u32 = 128;
const RESULT: u32 = 256;
const CODEC: u32 = 1024;
const DESCRIPTION: u32 = 1040;
const PACKET: u32 = 1100;
const EVENTS: u32 = 2048;
const PCM: u32 = 16384;

impl AudioGuest {
    fn new(first_wake_gate: Option<Receiver<()>>) -> Self {
        let mut store = Store::default();
        let module = guest_module(
            &store,
            &[
                "wmediaHasFeature",
                "wmediaCreateInstance",
                "wmediaInstanceGetSupport",
                "wmediaInstanceCreateAudioDecoder",
                "wmediaAudioDecoderConfigure",
                "wmediaAudioDecoderDecode",
                "wmediaAudioDecoderDrain",
                "wmediaAudioDecoderReset",
                "wmediaAudioDecoderGetState",
                "wmediaAudioDecoderDestroy",
                "wmediaAudioDataCopyTo",
                "wmediaAudioDataClose",
                "wmediaInstancePollEvents",
                "wmediaInstanceGetAudioOutputInfo",
                "wmediaInstanceCreateAudioOutput",
                "wmediaAudioOutputWrite",
                "wmediaAudioOutputWriteData",
                "wmediaAudioOutputGetPosition",
                "wmediaAudioOutputDiscard",
                "wmediaAudioOutputStart",
                "wmediaAudioOutputDestroy",
            ],
        );
        let (wake, receive) = mpsc::channel();
        let gate = Mutex::new(first_wake_gate);
        let host = AppleMedia::with_event_waker(Arc::new(move || {
            let first_wake_gate = gate.lock().unwrap().take();
            let _ = wake.send(());
            if let Some(first_wake_gate) = first_wake_gate {
                let _ = first_wake_gate.recv();
            }
        }));
        let mut imports = Imports::new();
        let registration =
            runtime::register(&mut store, &module, &mut imports, Arc::new(host), None)
                .unwrap()
                .unwrap();
        let guest = WasmInstance::new(&mut store, &module, &imports).unwrap();
        let memory = guest.exports.get_memory("memory").unwrap().clone();
        registration.bind_memory(&mut store, memory.clone());

        let mut guest = Self {
            store,
            guest,
            memory,
            instance: 0,
            wake: receive,
        };
        assert_eq!(
            guest.status("wmediaHasFeature", &[a::feature_name::AUDIO_DECODER]),
            1
        );
        assert_eq!(
            guest.status("wmediaCreateInstance", &[0, RESULT]),
            s::SUCCESS
        );
        guest.instance = guest.view().get(RESULT).unwrap();
        guest
    }

    fn view(&self) -> Guest<'_> {
        Guest(self.memory.view(&self.store))
    }

    fn call_values(&mut self, name: &str, args: &[Value]) -> Box<[Value]> {
        self.guest
            .exports
            .get_function(name)
            .unwrap()
            .call(&mut self.store, args)
            .unwrap()
    }

    fn call(&mut self, name: &str, args: &[u32]) -> Box<[Value]> {
        let values = args
            .iter()
            .map(|&value| Value::I32(value as i32))
            .collect::<Vec<_>>();
        self.call_values(name, &values)
    }

    fn status(&mut self, name: &str, args: &[u32]) -> u32 {
        self.call(name, args)[0].unwrap_i32() as u32
    }

    fn expect_wake(&self) {
        self.wake
            .recv_timeout(Duration::from_secs(2))
            .expect("media host did not wake the guest");
    }

    fn wait_event<T: Wire>(&mut self, kind: u32) -> T {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            assert_eq!(
                self.status(
                    "wmediaInstancePollEvents",
                    &[self.instance, EVENTS, a::MAX_EVENT_SIZE as u32, RESULT],
                ),
                s::SUCCESS
            );
            let view = self.view();
            let bytes = view
                .get_bytes(EVENTS, view.get::<u32>(RESULT).unwrap() as usize)
                .unwrap();
            let mut unread = bytes.as_slice();
            while !unread.is_empty() {
                let header = a::EventHeader::read(unread);
                if header.event_type == kind {
                    return T::read(unread);
                }
                assert_ne!(
                    header.event_type,
                    a::event_type::DECODER_ERROR,
                    "{header:?}"
                );
                unread = &unread[header.size as usize..];
            }
            self.wake
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("did not receive event {kind:#x}"));
        }
    }

    fn configure(
        &mut self,
        codec: &[u8],
        description: &[u8],
        rate: u32,
        open_limit: u32,
    ) -> (u32, a::DecoderConfiguredEvent) {
        let codec_name = a::StringView {
            data: CODEC,
            length: a::STRLEN,
        };
        let view = self.view();
        view.put_bytes(CODEC, codec).unwrap();
        view.put(
            AUDIO_CONFIG,
            a::SupportQuery {
                kind: a::codec_kind::AUDIO_DECODE,
                codec: codec_name,
                sample_rate: rate,
                channel_count: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            self.status(
                "wmediaInstanceGetSupport",
                &[self.instance, AUDIO_CONFIG, RESULT]
            ),
            s::SUCCESS
        );
        let support = self.view().get::<a::SupportInfo>(RESULT).unwrap();
        assert_eq!(support.support_class, a::support_class::SOFTWARE);

        let view = self.view();
        view.put_bytes(DESCRIPTION, description).unwrap();
        view.put(
            AUDIO_CONFIG,
            a::AudioDecoderConfig {
                codec: codec_name,
                description: DESCRIPTION,
                description_size: description.len() as u32,
                sample_rate: rate,
                channel_count: 1,
                max_open_data: open_limit,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            self.status("wmediaInstanceCreateAudioDecoder", &[self.instance, RESULT]),
            s::SUCCESS
        );
        let decoder = self.view().get(RESULT).unwrap();
        assert_eq!(
            self.status(
                "wmediaAudioDecoderConfigure",
                &[decoder, AUDIO_CONFIG, RESULT]
            ),
            s::SUCCESS
        );
        let serial = self.view().get::<u32>(RESULT).unwrap();
        self.expect_wake();
        let configured: a::DecoderConfiguredEvent =
            self.wait_event(a::event_type::DECODER_CONFIGURED);
        assert_eq!(configured.header.source, decoder);
        assert_eq!(configured.header.config_serial, serial);
        (decoder, configured)
    }

    fn configure_aac(&mut self, open_limit: u32) -> (u32, a::DecoderConfiguredEvent) {
        self.configure(
            b"mp4a.40.2\0",
            &[0x12, 0x08, 0x56, 0xe5, 0x00],
            44100,
            open_limit,
        )
    }

    fn stage_chunk(&self, bytes: &[u8], flags: u32, cookie: u64) {
        let view = self.view();
        view.put_bytes(PACKET, bytes).unwrap();
        view.put(
            CHUNK,
            a::Chunk {
                data: PACKET,
                size: bytes.len() as u32,
                flags,
                timestamp: 321,
                cookie,
                ..Default::default()
            },
        )
        .unwrap();
    }

    fn wait_position(
        &mut self,
        output: u32,
        predicate: impl Fn(a::AudioPosition) -> bool,
    ) -> a::AudioPosition {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            let status = self.status("wmediaAudioOutputGetPosition", &[output, RESULT]);
            if status == s::SUCCESS {
                let position = self.view().get::<a::AudioPosition>(RESULT).unwrap();
                assert_ne!(
                    position.state,
                    a::audio_output_state::FAILED,
                    "{position:?}"
                );
                if predicate(position) {
                    return position;
                }
            } else {
                assert_eq!(status, s::PENDING);
            }
            assert!(Instant::now() < end, "audio output position did not update");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn aac_packet() -> &'static [u8] {
    // First access unit in the first fragment of the bundled mono AAC-LC fixture.
    &include_bytes!("../../web/media/mse-aac-audio.mp4")[943..1090]
}

#[test]
fn wasmer_guest_decodes_native_aac_and_copies_pcm() {
    let mut guest = AudioGuest::new(None);
    let (decoder, _) = guest.configure_aac(0);
    guest.stage_chunk(aac_packet(), a::chunk_flags::KEY, 71);
    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::SUCCESS
    );
    guest.expect_wake();
    let output: a::AudioDataOutputEvent = guest.wait_event(a::event_type::AUDIO_DATA_OUTPUT);
    assert_eq!(output.header.source, decoder);
    assert_eq!(output.info.sample_rate, 44100);
    assert_eq!(output.info.channel_count, 1);
    assert_eq!(output.info.format, a::audio_sample_format::F32);
    assert_eq!(output.info.frame_count, 1024);
    assert_eq!(output.info.timestamp, 321);
    assert_eq!(output.info.cookie, 71);

    guest.call("wmediaAudioDecoderDestroy", &[decoder]);
    let size = output.info.frame_count * 4;
    assert_eq!(
        guest.status(
            "wmediaAudioDataCopyTo",
            &[output.data, 0, PCM, size, RESULT]
        ),
        s::SUCCESS
    );
    let view = guest.view();
    assert_eq!(view.get::<u32>(RESULT).unwrap(), size);
    let pcm = view.get_bytes(PCM, size as usize).unwrap();
    let mut samples = pcm
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes));
    assert!(samples.clone().all(f32::is_finite));
    assert!(samples.any(|sample| sample.abs() > 1e-5));
    guest.call("wmediaAudioDataClose", &[output.data]);
}

#[test]
fn audio_reset_replaces_a_full_queue_before_the_next_decode() {
    // Hold the worker after configure so every pre-reset chunk is still queued.
    let (release, gate) = mpsc::channel();
    let mut guest = AudioGuest::new(Some(gate));
    let (decoder, configured) = guest.configure_aac(0);
    guest.stage_chunk(aac_packet(), a::chunk_flags::KEY, 1);
    for _ in 0..configured.max_pending_chunks {
        assert_eq!(
            guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
            s::SUCCESS
        );
    }
    assert_eq!(
        guest.status("wmediaAudioDecoderReset", &[decoder, RESULT]),
        s::SUCCESS
    );
    let epoch = guest.view().get::<u32>(RESULT).unwrap();
    assert_eq!(epoch, configured.header.epoch + 1);

    guest.stage_chunk(aac_packet(), 0, 2);
    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::KEY_REQUIRED
    );
    guest.stage_chunk(aac_packet(), a::chunk_flags::KEY, 3);
    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::SUCCESS
    );
    release.send(()).unwrap();

    let output: a::AudioDataOutputEvent = guest.wait_event(a::event_type::AUDIO_DATA_OUTPUT);
    assert_eq!(output.header.epoch, epoch);
    assert_eq!(output.info.cookie, 3);
    guest.call("wmediaAudioDataClose", &[output.data]);
}

#[test]
fn opus_output_backpressure_stalls_then_wakes_after_close() {
    let mut guest = AudioGuest::new(None);
    let (decoder, _) = guest.configure(b"opus\0", &[], 48000, 1);
    // A single 20 ms Opus silence packet.
    guest.stage_chunk(&[0xf8, 0xff, 0xfe], a::chunk_flags::KEY, 1);
    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::SUCCESS
    );
    guest.expect_wake();
    let output: a::AudioDataOutputEvent = guest.wait_event(a::event_type::AUDIO_DATA_OUTPUT);
    assert_eq!(output.info.sample_rate, 48000);
    assert_eq!(output.info.frame_count, 960);

    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::WOULD_BLOCK
    );
    let stalled: a::DecoderStalledEvent = guest.wait_event(a::event_type::DECODER_STALLED);
    assert_eq!(stalled.open_frames, 1);
    assert_eq!(
        guest.status("wmediaAudioDecoderGetState", &[decoder, RESULT]),
        s::SUCCESS
    );
    let state = guest.view().get::<a::DecoderState>(RESULT).unwrap();
    assert_ne!(state.flags & a::decoder_state_flags::STALLED_ON_OUTPUTS, 0);

    guest.wake.try_iter().for_each(drop);
    guest.call("wmediaAudioDataClose", &[output.data]);
    guest.expect_wake();
    let writable: a::DecoderWritableEvent = guest.wait_event(a::event_type::DECODER_WRITABLE);
    assert_eq!(writable.open_frames, 0);

    let tag = 42;
    let result = guest.call_values(
        "wmediaAudioDecoderDrain",
        &[Value::I32(decoder as i32), Value::I64(tag)],
    );
    assert_eq!(result[0].unwrap_i32() as u32, s::SUCCESS);
    guest.expect_wake();
    let drained: a::DrainCompletedEvent = guest.wait_event(a::event_type::DRAIN_COMPLETED);
    assert_eq!(drained.tag, tag as u64);
}

#[test]
fn coreaudio_writes_decoded_data_and_refreshes_position_after_discard() {
    let mut guest = AudioGuest::new(None);
    match guest.status(
        "wmediaInstanceGetAudioOutputInfo",
        &[guest.instance, RESULT],
    ) {
        s::SUCCESS => {}
        s::UNSUPPORTED => {
            eprintln!("skipping CoreAudio playback test: no default output device");
            return;
        }
        status => panic!("unexpected audio output info status {status}"),
    }

    let (decoder, _) = guest.configure_aac(0);
    guest.stage_chunk(aac_packet(), a::chunk_flags::KEY, 71);
    assert_eq!(
        guest.status("wmediaAudioDecoderDecode", &[decoder, CHUNK]),
        s::SUCCESS
    );
    let audio: a::AudioDataOutputEvent = guest.wait_event(a::event_type::AUDIO_DATA_OUTPUT);

    let capacity = 1024;
    guest
        .view()
        .put(
            AUDIO_CONFIG,
            a::AudioOutputDescriptor {
                sample_rate: audio.info.sample_rate,
                channel_count: audio.info.channel_count,
                buffer_frames: capacity,
                writable_threshold: 256,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        guest.status(
            "wmediaInstanceCreateAudioOutput",
            &[guest.instance, AUDIO_CONFIG, RESULT]
        ),
        s::SUCCESS
    );
    let output = guest.view().get::<u32>(RESULT).unwrap();
    guest.wait_position(output, |position| {
        position.state == a::audio_output_state::PAUSED
    });

    let frames = 128;
    assert_eq!(
        guest.status(
            "wmediaAudioOutputWriteData",
            &[output, audio.data, 0, frames, RESULT]
        ),
        s::SUCCESS
    );
    assert_eq!(guest.view().get::<u32>(RESULT).unwrap(), frames);
    guest.wait_position(output, |position| position.queued_frames == frames);
    assert_eq!(
        guest.status("wmediaAudioOutputDiscard", &[output, RESULT]),
        s::SUCCESS
    );
    assert_eq!(guest.view().get::<u64>(RESULT).unwrap(), u64::from(frames));
    assert_eq!(
        guest.status("wmediaAudioOutputGetPosition", &[output, RESULT]),
        s::SUCCESS
    );
    let discarded = guest.view().get::<a::AudioPosition>(RESULT).unwrap();
    assert_eq!(discarded.queued_frames, 0);
    assert_eq!(discarded.state, a::audio_output_state::PAUSED);
    assert_eq!(discarded.frames_played, 0);
    guest.call("wmediaAudioDataClose", &[audio.data]);

    // Play only silence. The decoded frames above were discarded while paused.
    guest
        .view()
        .put_bytes(PCM, &vec![0; capacity as usize * 4])
        .unwrap();
    assert_eq!(
        guest.status("wmediaAudioOutputWrite", &[output, PCM, capacity, RESULT]),
        s::SUCCESS
    );
    assert_eq!(guest.view().get::<u32>(RESULT).unwrap(), capacity);
    assert_eq!(
        guest.status("wmediaAudioOutputStart", &[output]),
        s::SUCCESS
    );
    let writable: a::AudioOutputWritableEvent =
        guest.wait_event(a::event_type::AUDIO_OUTPUT_WRITABLE);
    assert_eq!(writable.header.source, output);
    assert!(writable.free_frames >= 256);
    let running = guest.wait_position(output, |position| {
        position.frames_played == u64::from(capacity)
    });
    assert_eq!(running.state, a::audio_output_state::RUNNING);
    assert_eq!(running.queued_frames, 0);
    guest.call("wmediaAudioOutputDestroy", &[output]);
}
