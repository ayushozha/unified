# Apple media backend

On macOS, `cargo test --locked --features apple-host` builds the Apple
framework adapter and runs a Wasmer guest against VideoToolbox. An embedder
enables the feature and supplies `Arc::new(wasmer_media::apple::AppleMedia::default())`
as the handler to `wasmer_media::runtime::register`. Use one handler for the
Wasm threads in a media scope.

`AppleMedia` handles AVC and HEVC decoding with `avcC` or `hvcC` configuration
records and length-prefixed access units. It supports 8-bit AVC and 8- or
10-bit HEVC, a dedicated worker per decoder, bounded queues, key-frame
recovery, presentation-order output, and tight NV12 or P010 readback.
Frame handles already delivered to a guest remain valid after decoder
destruction. An operation can return `Busy` while a configuration, drain,
or reset is in progress. The worker accepts one chunk at a time. Drain
buffered frames before reconfiguring. Support queries return `Unknown` for
eligible configurations pending a trial session.

The native library also exposes H.264/HEVC encoders and AudioToolbox AAC-LC
and Opus encoders and decoders. Build it and run the native roundtrips with
`make -C native/apple test`. These APIs take host-owned buffers on a serialized
worker and are declared in `media_apple.h`. AAC-LC takes a two-byte
AudioSpecificConfig, and Opus takes a mono or stereo `OpusHead` at 48 kHz.
Both decode to interleaved float PCM. AudioToolbox input storage lives in the
adapter until the converter requests new input.

The Wasmer handler exposes video decoding and native-plane copy, AAC-LC
and Opus decoding, and CoreAudio playback. Decoded audio can be copied to
guest memory or written directly to an output with a matching sample rate
and channel count. Embedders can pass an event-loop wake callback to
`AppleMedia::with_event_waker`.

The native surface API retains both the IOSurface object and its use count
so an embedder can keep its contents stable across a GPU texture's lifetime.
The Apple implementation uses OS codecs.

The 170-byte `h264-test.sample` contains one generated 128 × 128 NV12 picture.
Its layout is a little-endian 32-bit `avcC` length, the `avcC` bytes, then the
key access unit. Regenerate it with
`native/apple/test_media_apple native/apple/h264-test.sample` after the native build.
