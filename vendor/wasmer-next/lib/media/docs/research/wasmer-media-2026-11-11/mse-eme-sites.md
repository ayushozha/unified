# MSE, EME, HTMLMediaElement, and what YouTube and TikTok actually require

Research for the wasmer-media design. Date: 2026-11-11.

Question: does Media Source Extensions (MSE) belong in the host ABI or in the
guest, and what must the ABI look like for real sites (and, one day, DRM)?

Tags: **[V]** = read in a primary source during this research, cited in place.
**[I]** = inferred or from memory, not checked. Local paths are relative to
`<repo root>` unless absolute. `WK/` means
`third_party/WebKit/Source` (pinned checkout `aec9d2ad`, committed 2026-06-07).

## 0. Bottom line

1. MSE is two things: a **bookkeeping algorithm** (parse segments, store coded
   frames per track, compute `buffered`, evict) and a **platform pipeline**
   (decode, render, audio clock). Every current engine implements the
   bookkeeping in portable engine code and only the pipeline per platform
   (section 2). The guest (WebCore in Wasm) already has the bookkeeping.
2. The host ABI should therefore expose, in this order: **(1) WebCodecs-level
   chunk decode plus audio/video output and a clock**, **(2) a demuxed-sample
   renderer** (host-owned decode + sync + layer, the only shape that can carry
   DRM natively), and **(3) MSE byte-stream ingestion only as an optional,
   host-advertised extension**, needed for exactly one case: EME when the host
   is a browser (section 6).
3. YouTube, Shorts, TikTok, Twitch, X, Instagram and Vimeo need no EME for
   their ordinary catalogue. Netflix and the other subscription services are
   unusable without it (sections 4, 5).

## 1. The MSE model

Source: W3C "Media Source Extensions", Working Draft dated 2026-11-09,
<https://www.w3.org/TR/media-source-2/>; the last Recommendation is from
November 2016 [V]. Editors: Jean-Yves Avenard (Apple), Mark Watson (Netflix) [V].

### 1.1 Objects

| Object | Members (all [V], sections of media-source-2) |
|---|---|
| `MediaSource` | `handle` (3.1), `sourceBuffers`, `activeSourceBuffers`, `readyState` = `closed`/`open`/`ended` (3.4, starts `closed`), `duration` (3.5, starts NaN), static `canConstructInDedicatedWorker` (3.6), `addSourceBuffer(type)`, `removeSourceBuffer()`, `endOfStream(error?)`, `setLiveSeekableRange(start,end)`, `clearLiveSeekableRange()`, static `isTypeSupported(type)`. Events: `sourceopen`, `sourceended`, `sourceclose` (3.13). |
| `SourceBuffer` | `mode` (`segments`/`sequence`), `updating`, `buffered`, `timestampOffset`, `appendWindowStart` (starts at presentation start), `appendWindowEnd` (starts +Infinity), `audioTracks`/`videoTracks`/`textTracks` (Window only), `appendBuffer(data)`, `abort()`, `changeType(type)`, `remove(start,end)`. Events: `updatestart`, `update`, `updateend`, `error`, `abort` (5.4). |
| `SourceBufferList` | read-only array; `addsourcebuffer` / `removesourcebuffer` (6). |
| `ManagedMediaSource` | `streaming` (starts false), `startstreaming`, `endstreaming` (7). |
| `ManagedSourceBuffer` | `bufferedchange` event with `addedRanges` / `removedRanges` (8, 9). |
| `MediaSourceHandle` | transferable proxy, attached via `HTMLMediaElement.srcObject` (4, 10.3). |

Per-track state inside a SourceBuffer ("track buffer", 5.3): last decode
timestamp, last frame duration, highest end timestamp, need-random-access-point
flag (starts true), track buffer ranges [V]. Per-SourceBuffer state: group
start timestamp, group end timestamp, buffer full flag, generate timestamps
flag, input buffer, append state [V].

### 1.2 Byte stream formats

Registry: <https://www.w3.org/TR/mse-byte-stream-format-registry/> (Registry
Draft, 2026-11-09) [V].

| MIME | Format spec | Generate timestamps |
|---|---|---|
| `video/mp4`, `audio/mp4` | ISO BMFF | false |
| `video/webm`, `audio/webm` | WebM | false |
| `video/mp2t`, `audio/mp2t` | MPEG-2 TS | false |
| `audio/mpeg`, `audio/aac` | MPEG audio | true |

- The registry is non-normative and does not say which formats a user agent
  must support [V]. In practice: Chromium and Firefox take MP4 and WebM;
  WebKit Cocoa takes MP4 (through the OS parser) and WebM (its own parser);
  MPEG-2 TS in MSE is essentially unimplemented in browsers, which is why
  hls.js and Shaka transmux TS to fMP4 in JavaScript [I for the browser list;
  V for the transmuxing: <https://github.com/video-dev/hls.js/blob/master/README.md>,
  <https://github.com/shaka-project/shaka-player/blob/main/README.md>].
- ISO BMFF rules (<https://www.w3.org/TR/mse-byte-stream-format-isobmff/>,
  Group Note 2026-11-09) [V]:
  - Initialization segment = one `ftyp` + one `moov`. Append error if the
    `moov` has no `mvex`, if any track holds samples (`stts`/`stsc`/`stco`
    entry count non-zero), or if a brand is unsupported.
  - Media segment = optional `styp` + one `moof` + one or more `mdat`. Append
    error if a `traf` lacks `tfdt`, if `moof` does not use movie-fragment
    relative addressing (`default-base-is-moof`, or a single `traf` without
    `base-data-offset-present`), or if `mdat` does not hold every sample the
    `trun` boxes reference.
  - Out-of-band codec configuration (`avc1`) must be supported; in-band
    (`avc3`) should be.
  - Random access point = SAP type 1 or 2.
  - Edit lists: only one `elst` with one edit at rate 1 must be supported.
- Every format must define initialization segments and media segments, and
  the user agent must support seamless playback across video frame-size
  changes; audio channel-count changes are optional (section 14 of
  media-source-2) [V].

### 1.3 `appendBuffer` and the segment parser loop

- `appendBuffer` runs "prepare append" (throws `InvalidStateError` if
  `updating` or removed; reopens an `ended` source; runs coded frame eviction;
  throws `QuotaExceededError` if the buffer full flag is still set), copies
  the bytes into the input buffer, sets `updating`, queues `updatestart`, then
  runs "buffer append" asynchronously (5.2, 5.5.4, 5.5.5) [V].
- Segment parser loop (5.5.1) [V]: states `WAITING_FOR_SEGMENT`,
  `PARSING_INIT_SEGMENT`, `PARSING_MEDIA_SEGMENT`. Appended bytes need not
  align with segment boundaries; the loop returns on "need more data". An
  init segment triggers "initialization segment received" (5.5.7): sets
  duration if NaN, creates or validates tracks (same number, same track IDs,
  supported codecs, else append error), may move `readyState` to
  `HAVE_METADATA`. A media segment before the first init segment, or while the
  `changeType` pending flag is set, is an append error.
- Append error (5.5.3): reset parser, `updating = false`, queue `error` and
  `updateend`, run end of stream with `decode` [V].
- `abort()` aborts the current append, resets the parser and resets the
  append window; it is not allowed while a `remove()` runs [V].
- `changeType(type)` resets the parser, updates the generate-timestamps flag
  and sets a flag that requires the next append to start with an init segment
  (5.2) [V]. It is how a player switches codec or container in one
  SourceBuffer.

### 1.4 Coded frame processing (5.5.8) [V]

For each coded frame of a media segment:

1. Take presentation timestamp (PTS), decode timestamp (DTS) and duration in
   seconds (both 0 when the generate-timestamps flag is set).
2. `sequence` mode with group start timestamp set: `timestampOffset = group
   start - PTS`; group end = group start; need-RAP on all tracks; unset group
   start.
3. If `timestampOffset != 0`, add it to PTS and DTS.
4. **Discontinuity**: if last decode timestamp is set and (DTS < last DTS, or
   DTS - last DTS > 2 x last frame duration): in `segments` mode group end =
   PTS; in `sequence` mode group start = group end; unset last DTS, last frame
   duration and highest end timestamp on **all** track buffers; set need-RAP
   on all; restart with the same frame.
5. Frame end = PTS + duration. Drop the frame and set need-RAP if PTS <
   `appendWindowStart` or frame end > `appendWindowEnd`.
6. If need-RAP is set, drop the frame unless it is a random access point.
7. Overlap: if this frame starts inside an existing frame's interval, audio
   runs the audio splice algorithm (5 ms cross-fade, or silence if
   cross-fading is unsupported; 5.5.11, 5.5.12); video removes the overlapped
   frame if the new PTS is within 1 microsecond of its start.
8. Remove existing frames this frame overwrites (from PTS, or from highest end
   timestamp, up to frame end), then every frame that depended on them up to
   the next random access point.
9. Add the frame; update last DTS, last frame duration, highest end timestamp,
   group end timestamp; with generate-timestamps, `timestampOffset = frame end`.

After the frames: raise `HTMLMediaElement.readyState` to `HAVE_CURRENT_DATA`,
`HAVE_FUTURE_DATA` or `HAVE_ENOUGH_DATA` as `buffered` allows, and extend
`duration` to group end if needed [V].

WebCore implements exactly these numbered steps in portable code:
`WK/WebCore/platform/graphics/SourceBufferPrivate.cpp:953` (`didReceiveSample`),
sequence mode at 1109-1126, discontinuity at 1164-1184, append window at
1201-1233, the 1 microsecond rule at 1285-1286 [V]. It deviates in small,
deliberate ways: it compares against the *greatest* frame duration, and it
treats frames within 1 ms as contiguous (`contiguousFrameTolerance`, line
1342) [V]. It uses rational `MediaTime`, not doubles, because "Media Source
Extension algorithms are very sensitive to small gaps between samples"
(`WK/WebCore/Modules/mediasource/README.md`) [V].

### 1.5 Removal, eviction, `QuotaExceededError`

- Coded frame removal (5.5.9): for each track, remove frames with start in
  [start, end'), where end' is the first random access point at or after
  `end` (or duration); then remove dependants up to the next RAP. If the
  current position is inside the removed range and `readyState` >
  `HAVE_METADATA`, drop to `HAVE_METADATA` and stall [V].
- Coded frame eviction (5.5.10): only runs when the buffer full flag is set;
  which ranges go is implementation-defined, and applications "SHOULD NOT
  depend on a specific behavior" [V].
- Engine limits:
  - Chromium: 150 MiB video and 12 MiB audio per stream by default; 30 MiB /
    2 MiB on low-memory devices; 15 MiB / 1 MiB on 512 MiB Android Go
    (<https://github.com/chromium/chromium/blob/main/media/base/demuxer_memory_limit.h>) [V].
  - WebKit: 318,767,104 bytes (304 MB) per SourceBuffer, split 95% video /
    5% audio; 110,376,422 bytes (105 MB) on iOS
    (`WK/WebCore/page/SettingsBase.cpp:94-99`,
    `WK/WebCore/page/cocoa/SettingsBaseCocoa.mm:80-86`,
    `WK/WebCore/Modules/mediasource/SourceBuffer.cpp:726-745`) [V]. It also
    evicts on a sample-count limit (`hasTooManySamples`,
    `SourceBufferPrivate.cpp:650,702`) [V].
  - Firefox: per-type thresholds (`mVideoEvictionThreshold`,
    `mAudioEvictionThreshold`) in `TrackBuffersManager`; eviction first drops
    data before the playback time, then from the end
    (<https://github.com/mozilla-firefox/firefox/blob/main/dom/media/mediasource/TrackBuffersManager.h>) [V].
    The defaults are about 100 MB video and 20 MB audio [I].
- Players rely on this contract: on `QuotaExceededError` they call `remove()`
  behind the playhead and retry [I].

### 1.6 Duration, end of stream, seeking, `buffered`

- Duration change (3.15.6): setting a duration below the highest buffered PTS
  throws `InvalidStateError` (the page must `remove()` first) [V].
- `endOfStream()` sets `readyState = ended`, queues `sourceended`, and sets
  duration to the largest track buffer end; `endOfStream("network"|"decode")`
  reports a media element error. An `appendBuffer` or `remove` on an `ended`
  source reopens it [V].
- `SourceBuffer.buffered` = intersection of the audio and video track buffer
  ranges of that SourceBuffer (text excluded) (5.1). `HTMLMediaElement.buffered`
  = intersection over `activeSourceBuffers`; when `ended`, the last range is
  extended to the highest end time (10.2) [V].
- `seekable` (10.1): empty if duration is NaN [V]; for infinite duration it
  comes from `setLiveSeekableRange` and the buffered ranges [I].
- Seeking (3.15.3): if the new position is not buffered, the element drops to
  `HAVE_METADATA` and waits; the page reacts to `seeking` by appending data
  for the target [V]. The element then decodes from the previous random access
  point and discards frames before the target [I, HTML spec media element
  seek algorithm].
- SourceBuffer monitoring (3.15.4) maps buffered coverage of the current
  position to `HAVE_METADATA` / `HAVE_CURRENT_DATA` / `HAVE_FUTURE_DATA` /
  `HAVE_ENOUGH_DATA`; `HAVE_CURRENT_DATA` suspends playback [V].
- Events the page observes on the element (HTML spec, not MSE): `loadedmetadata`,
  `loadeddata`, `canplay`, `canplaythrough`, `waiting`, `playing`, `seeking`,
  `seeked`, `timeupdate` (every 15-250 ms), `progress`, `stalled`, `ended`,
  `durationchange`, `ratechange`, `resize`, `error` [I].

### 1.7 ManagedMediaSource (MMS)

- Spec text (7, 9): the user agent may evict content "for any reason"; the
  page listens to `bufferedchange`. `streaming` is the user agent's hint to
  start or stop fetching. Memory cleanup removes everything from a
  SourceBuffer that is not active, and otherwise picks ranges that keep
  playback going from `currentTime` [V].
- Shipped in Safari 17.0 (macOS, iPadOS) and Safari 17.1 (iPhone, 2023-10-25);
  it is the only MSE on iPhone: plain `MediaSource` is "Exposed in Mobile
  Safari on iPad but not on iPhone"
  (<https://webkit.org/blog/14735/webkit-features-in-safari-17-1/>,
  <https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/ManagedMediaSource.json>,
  <https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/MediaSource.json>) [V].
  Chrome and Firefox: not supported [V, same data].
- Safari only fires `sourceopen` on an MMS if `disableRemotePlayback = true`
  or an AirPlay alternative (an HLS `<source>`) exists
  (<https://developer.mozilla.org/en-US/docs/Web/API/ManagedMediaSource>) [V].
- hls.js (1.5.0+) and Shaka use MMS on iOS 17.1+ [V, their READMEs].

### 1.8 MSE in Workers

- `MediaSource` can be constructed in a dedicated worker; `mediaSource.handle`
  is transferred to the window and set as `video.srcObject`. A handle can be
  attached once and not transferred again afterwards (4, 10.3) [V].
- Support (MDN browser-compat-data, read 2026-11-11) [V]: Chrome/Edge 108;
  Safari 18 for `handle` and `canConstructInDedicatedWorker` (iPad only on
  iOS); Firefox: no. The same data lists Safari `worker_support: false`,
  which contradicts the `handle` entry; the pinned WebKit has
  `MediaSourceInWorkerEnabled` with status `stable`, default true
  (`WK/WTF/Scripts/Preferences/UnifiedWebPreferences.yaml:5343-5355`) and
  `MediaSourceInterfaceWorker.cpp` [V]. MDN states MMS is available in
  dedicated workers [V].
- `audioTracks`/`videoTracks`/`textTracks` are not exposed in workers [V].

### 1.9 What is bookkeeping and what needs the platform

| Part | Needs the platform? | Notes |
|---|---|---|
| MediaSource / SourceBuffer state machines, events, exceptions | No | Pure spec logic. |
| Segment parser (fMP4, WebM, ADTS/MP3, TS) | No | Byte parsing. WebKit ships a WebM parser in-engine; Chromium and Gecko ship all of them (section 2). |
| Coded frame processing, track buffers, `buffered`, removal, eviction | No | Needs only sample metadata (PTS, DTS, duration, sync flag, size). |
| `isTypeSupported`, `changeType` validity, MediaCapabilities | **Yes (query)** | The answer depends on host decoders. YouTube picks its formats from these answers (section 5). |
| Decode | **Yes** | Hardware decoders, session limits, reconfiguration at key frames. |
| Video presentation | **Yes** | Vsync, frame timing, overlay/zero-copy, colour (HDR). |
| Audio output and the master clock | **Yes** | The media clock is the audio device clock when audio plays. |
| Audio splice (5 ms cross-fade), gapless trimming | Mostly no | PCM mixing; can be in the guest after decode. |
| Memory pressure | **Yes (signal)** | Eviction policy is portable; the trigger is the host's. |
| EME decrypt + protected decode/render | **Yes, entirely** | Section 4. |

## 2. How the engines implement MSE

### 2.1 WebKit (Cocoa)

- Cross-platform `MediaSource`/`SourceBuffer`/`SourceBufferPrivate` hold the
  samples in a `SampleMap` (decode-order and presentation-order trees) and
  run the spec algorithms (`WK/WebCore/Modules/mediasource/README.md`) [V].
- **Parsing**: `SourceBufferParser::create` tries `SourceBufferParserWebM`
  first, then `SourceBufferParserAVFObjC`
  (<https://github.com/WebKit/WebKit/blob/main/Source/WebCore/platform/graphics/cocoa/SourceBufferParser.cpp>) [V].
  - MP4: bytes go to the OS's `AVStreamDataParser` (`appendStreamData:`,
    `providePendingMediaData`); the delegate returns an `AVAsset` for the init
    segment and one `CMSampleBuffer` per sample
    (`WK/WebCore/platform/graphics/avfoundation/objc/SourceBufferParserAVFObjC.mm:103-125,242-255`) [V].
    The OS only **parses**; the samples come back to WebCore, which stores them.
  - WebM: WebKit's own parser on libwebm (`webm::Callback`,
    `WK/WebCore/platform/graphics/cocoa/SourceBufferParserWebM.h:60`) [V].
- **Decode, render, clock**: WebCore enqueues samples, on demand, into an
  `AudioVideoRenderer` (`WK/WebCore/platform/graphics/AudioVideoRenderer.h`:
  `addTrack` 142, `enqueueSample` 145, `requestMediaDataWhenReady` 148,
  `currentTime` 153, `notifyTimeReachedAndStall` 154, `flushTrack` 160,
  `setRate` 121, `seekTo` 125, `setCDMInstance` 170, `attemptToDecrypt` 172) [V].
  The Cocoa implementation owns an `AVSampleBufferRenderSynchronizer` (the
  clock; `currentTime` reads its timebase), `AVSampleBufferAudioRenderer`s,
  and an `AVSampleBufferDisplayLayer` or `AVSampleBufferVideoRenderer`
  (`WK/WebCore/platform/graphics/avfoundation/AudioVideoRendererAVFObjC.mm:89,463,923,944,1172,1215`) [V].
- Video can alternatively decode through a `VTDecompressionSession`
  (`WebCoreDecompressionSession`) so WebKit gets pixel buffers; **protected
  samples do not take that path** unless a preference forces it: they are
  handed, still encrypted, to the layer
  (`WK/WebCore/platform/graphics/cocoa/VideoMediaSampleRenderer.mm:442-456`) [V].
- With the GPU process, the WebContent process talks to
  `RemoteSourceBufferProxy` over IPC with messages `Append(bytes)`,
  `ResetParserState`, `RemoveCodedFrames`, `EvictCodedFrames`,
  `SetTimestampOffset`, `SetAppendWindowStart/End`
  (`WK/WebKit/GPUProcess/media/RemoteSourceBufferProxy.messages.in:36-61`) and
  receives `sourceBufferPrivateDidReceiveInitializationSegment`,
  `...BufferedChanged`, `...DurationChanged`, `...EvictionDataChanged`
  (`WK/WebCore/platform/graphics/SourceBufferPrivateClient.h:101-107`) [V].
  This is a working precedent for a byte-stream MSE boundary between an
  untrusted and a trusted side.

### 2.2 WebKit (GStreamer)

`AppendPipeline` builds `appsrc -> (typefind/identity) -> qtdemux |
matroskademux -> appsink` and returns demuxed samples to WebCore
(`WK/WebCore/platform/graphics/gstreamer/mse/AppendPipeline.cpp:200-217,273-274`) [V].
Same split: a library demuxes, WebCore keeps the sample store.

### 2.3 Chromium

- `src=` playback uses `FFmpegDemuxer`; MSE uses `ChunkDemuxer`, "where
  JavaScript code provides the muxed bytes"
  (<https://chromium.googlesource.com/chromium/src/+/main/media/README.md>) [V].
- `ChunkDemuxer`: "Demuxer implementation that allows chunks of media data to
  be passed from JavaScript to the media stack." `AppendToParseBuffer` +
  `RunSegmentParserLoop`, `Remove`, `EvictCodedFrames`, per-track
  `ChunkDemuxerStream` owning a `SourceBufferStream`; parsers come from
  `StreamParserFactory` (`media/formats/`: "parsers used by Media Source
  Extensions") (<https://github.com/chromium/chromium/blob/main/media/filters/chunk_demuxer.h>) [V].
  Chromium's own MP4/WebM/ADTS/MP3 parsers, not FFmpeg, parse MSE input [I for
  the "not FFmpeg" part].
- Decoders read `DemuxerStream`s through `DecoderStream`; hardware decoders
  are in `media/gpu`, software in `media/filters` (FFmpeg, libvpx). The
  renderer coordinates audio and video through a `TimeSource` driven by the
  audio renderer; video frames go to `VideoFrameCompositor` [V, media README].
- **MSE for WebCodecs**: `ChunkDemuxer::AddId` overloads that take a decoder
  config, and `AppendChunks()` for "webcodecs encoded chunks", with the same
  append window and timestamp offset semantics [V, chunk_demuxer.h]. This is
  `SourceBuffer.appendEncodedChunks`; it is behind a flag / origin trial, not
  shipped [I].

### 2.4 Gecko

`TrackBuffersManager` implements the segment parser loop
(`SegmentParserLoop`, `InitializationSegmentReceived`, `CodedFrameProcessing`,
`ProcessFrames`, `EvictData`). It owns a `ContainerParser` and creates a
`MediaDataDemuxer` over a `SourceBufferResource` to extract samples [V,
TrackBuffersManager.h above]. `MediaFormatReader` runs a demux/decode state
machine (<https://firefox-source-docs.mozilla.org/media/MediaFormatReader.html>) [V].
Decoders come from platform decoder modules (FFmpeg, WMF, VideoToolbox,
Android MediaCodec) [I].

### 2.5 Legacy Edge / IE11

Media Foundation has an OS-level MSE: `IMFMediaSourceExtension`
(`AddSourceBuffer`, `IsTypeSupported`, `SetDuration`, `SetEndOfStream`, ...)
with `IMFSourceBuffer`. Minimum Windows 8.1; "expected to only be called by
web browsers implementing MSE"
(<https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nn-mfmediaengine-imfmediasourceextension>) [V].
EdgeHTML used it [I]. No current engine does.

### 2.6 What this implies

- 3 of 3 current engines keep the MSE algorithms and the sample store in
  engine code. The OS is asked, at most, to **parse a container** (WebKit +
  AVStreamDataParser for MP4) and then to **decode and render demuxed
  samples**. Nobody hands MSE as a whole to the OS any more [V, 2.1-2.4].
- The natural native boundary is therefore **demuxed samples** (WebKit:
  `AudioVideoRenderer`; Chromium: `DemuxerStream`; Gecko: `MediaTrackDemuxer`)
  or one step lower, **decoder in / frames out** (WebCodecs).
- Demuxing should live in the guest: it is portable, it is where the page's
  bytes are already (WebCore), and it keeps hostile container bytes inside
  the Wasm sandbox. Today the hardware path already parses the page's H.264
  bitstream outside the sandbox (`docs/plans/youtube-playback.md:121-122`) [V];
  adding host-side container parsers would widen that.
- Nauta already has this layering: WebCore's MSE runs in Wasm
  (`docs/plans/youtube-playback.md:14`), a guest fMP4 parser
  (`src/native/media/FragmentedMP4.h`) feeds `didReceiveSample`
  (`src/embedder/BibMediaSource.cpp:205-207`), and decode goes through a
  WebCodecs-shaped provider: `configureCodec(id, codec, description, ...)`,
  `reconfigureCodec`, `decodeSample(id, bytes, pts, duration, sync, display)`,
  `presentCodec(id, seconds, playing)`, `drainCodec`
  (`src/embedder/BibMediaCodec.h:11-26`) [V]. It supports only `avc1.*`
  Baseline/Main/High and `mp4a.40.2`, one codec per SourceBuffer; WebM,
  encryption and muxed A/V are unsupported (`BibMediaSource.cpp:76-90`) [V].
  Audio is decoded and discarded; the clock is a timer
  (`docs/plans/youtube-playback.md:47-48`) [V].

## 3. When the host is a browser

The guest runs in a Web Worker and renders the page into a canvas. Three ways
to play media:

- **(a)** guest demuxes; host shim uses WebCodecs `VideoDecoder`/`AudioDecoder`;
  the guest's renderer draws the frames; the shim plays PCM through Web Audio.
- **(b)** the host shim builds a real `MediaSource` + `<video>` and forwards
  the page's appends (bytes) to it; the browser decodes, syncs and presents.
- **(c)** hybrid: (a) by default, (b) for what (a) cannot do.

### 3.1 Facts that decide it

| Topic | Finding |
|---|---|
| WebCodecs video decode | Chrome/Edge 94, Safari 16.4, Firefox 130 (desktop only; Firefox Android: no) (<https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/VideoDecoder.json>) [V] |
| WebCodecs audio decode | Chrome/Edge 94, Firefox 130, **Safari 26** (2025-09) (<https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/AudioDecoder.json>) [V]. Safari 16.4-18.x has video but no `AudioDecoder`. |
| HEVC in WebCodecs | Safari 17.4 release notes: "Added WebCodecs HEVC support" (reported by search of developer.apple.com release notes) [V, secondary]. Pinned WebKit lists `WebCodecsHEVCEnabled` as `mature`, not `stable` (`UnifiedWebPreferences.yaml:9242-9251`) [V]. Chrome decodes HEVC only with a platform hardware decoder (since Chrome 107, 2022-10) [I]. |
| WebCodecs scope | Non-goals: "Direct APIs for media containers (muxers/demuxers)" (<https://github.com/w3c/webcodecs/blob/main/explainer.md>) [V]. No DRM: there is no key or encryption input on `EncodedVideoChunk` [I]. |
| MSE in a worker | Chrome 108+, Safari 18+ (see 1.8), Firefox none [V]. With Firefox the shim must run MSE on the main thread and receive the bytes by `postMessage`. |
| `<video>` in a worker | Not possible; `HTMLVideoElement` is main-thread only [I]. Option (b) always needs a main-thread element. |
| Frames out of a `<video>` | `requestVideoFrameCallback`: Chrome 83, Safari 15.4, Firefox 132 (<https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/HTMLVideoElement.json>) [V]. `captureStream()`: Chrome 62, Firefox 149 unprefixed (`mozCaptureStream` before), **Safari none** (HTMLMediaElement.json) [V]. `MediaStreamTrackProcessor`: Chrome 94 (Window only), Safari 18, Firefox none [V]. `new VideoFrame(video)` on the main thread, then transfer to the worker [I]. |
| WebGPU import | `importExternalTexture({source})` takes an `HTMLVideoElement` or a `VideoFrame`, is available in workers, and a `VideoFrame`-sourced texture lives until the frame is closed (<https://developer.mozilla.org/en-US/docs/Web/API/GPUDevice/importExternalTexture>) [V]. In a worker only the `VideoFrame` form is usable [I]. |
| EME | Only through `HTMLMediaElement.setMediaKeys` (section 4). `decodingInfo()` with a `keySystemConfiguration` rejects in workers (<https://www.w3.org/TR/media-capabilities/>, WD 2026-11-09) [V]. Frames of protected media "MAY be unavailable" to `drawImage()` etc. (EME 7.6) [V]. |
| Autoplay | Chrome: muted autoplay always allowed; sound needs a user interaction with the domain, or the Media Engagement Index on desktop, or an installed PWA; an `AudioContext` created before a gesture starts `suspended` (<https://developer.chrome.com/blog/autoplay>) [V]. |
| Background tabs | Chrome: timers in hidden pages run at most once per second, once per minute after 5 minutes hidden and 30 s silent; a page that played sound in the last 30 s is exempt (<https://developer.chrome.com/blog/timer-throttling-in-chrome-88>) [V]. The article does not cover worker timers [V]. `requestAnimationFrame` stops in hidden tabs [I]. |
| Nauta today, option (a) | About 10% of frames dropped at 480p60 because each frame is copied `copyTo` RGBA -> NAPI -> Skia -> GPU upload; the planned fix is to import the `VideoFrame` on the shared GPU worker (`docs/plans/youtube-playback.md:16-18,150-155`) [V]. |

### 3.2 Comparison

| | (a) WebCodecs + guest renderer | (b) real MSE + `<video>` |
|---|---|---|
| Codec coverage | What `isConfigSupported` reports. Gaps: Safari < 26 audio; Firefox Android; HEVC where no hardware decoder; AC-3/E-AC-3 [I] | Everything the browser plays, including what only its media element supports |
| `isTypeSupported` truthfulness | Guest must combine "my demuxer parses it" and "host decoder supports it" | Forward to the host's `MediaSource.isTypeSupported` |
| Power | Hardware decode, but every frame is drawn by the guest's compositor into the canvas; no OS video overlay [I] | Browser can promote video to an overlay and stop compositing the page [I] |
| A/V sync | Guest's job. Needs an audio clock from the shim (`AudioContext.getOutputTimestamp`/`outputLatency` on the main thread, or an AudioWorklet fed from a SharedArrayBuffer ring) [I] | Browser's job; best quality |
| Video timing | Guest presents on its rAF/refresh tick; a busy guest main thread drops frames (`docs/plans/youtube-playback.md:281-283`) [V] | Browser compositor thread |
| DRM | **Impossible** | Works (Widevine/PlayReady/FairPlay as the browser has them) |
| Page effects on video (CSS transform, opacity, filters, `drawImage` to canvas, WebGL texture) | All work: frames are ordinary textures | Only by pulling frames back (rVFC + `VideoFrame`), which fails for protected media and on Safari has no `captureStream` |
| Compositing with the canvas page | Trivial | Punch-through: `<video>` under a transparent hole in the canvas, positioned by the shim each frame. Scroll/animation lag by one cross-thread hop; content over the video needs canvas alpha; rounded corners and clips need the hole shape [I] |
| Worker constraints | All in the worker (`VideoDecoder`, `AudioDecoder` are worker-exposed [I]); audio output needs a main-thread or worklet hop | MSE in worker on Chrome/Safari 18; main-thread proxy on Firefox; element on main thread |
| Two MSE implementations | One (the guest's) | Two: WebCore's in the guest and the browser's. The browser's `buffered`, eviction and errors are authoritative, so the guest's SourceBuffer must become a proxy (WebKit's `SourceBufferPrivateRemote` is the model, 2.1) |
| Background tab | Decode continues if the worker is not throttled; presentation stops with rAF; audio keeps the tab unthrottled [I] | Browser handles it (keeps audio, may drop video decode) [I] |
| Autoplay | Shim must resume the `AudioContext` on the first user gesture; muted video is unaffected | `video.play()` with sound rejects with `NotAllowedError` until a gesture; must be surfaced to the guest page as the same rejection |
| PiP, AirPlay/Cast, media keys, `setSinkId` | Must be rebuilt | Free |

### 3.3 Conclusion for the browser host

- (a) is the default: it is what the guest's renderer needs for a page that
  treats video as pixels (YouTube ambient mode, canvas capture, CSS effects),
  it works wholly in a worker, and Nauta already does it.
- (b) is required for DRM and is the efficient path for full-window playback.
  It needs a byte-level or sample-level feed to a real `<video>`:
  - bytes: forward the page's `appendBuffer` data unchanged (requires an
    MSE-shaped ABI extension), or
  - samples: the shim re-muxes demuxed samples into fMP4 and appends them to
    host MSE (what hls.js does for TS input [V]); for encrypted samples it
    must re-emit `pssh`/`tenc`/`senc` boxes [I], or
  - samples, Chrome only: MSE for WebCodecs (`appendEncodedChunks`) when it
    ships (2.3).
- So (c), with one renderer object in the ABI that the host may back by
  either path.

## 4. EME

Source: W3C "Encrypted Media Extensions", Working Draft 2026-11-08,
<https://www.w3.org/TR/encrypted-media-2/>; last Recommendation September
2017 [V].

### 4.1 What a CDM integration needs

1. **Key system access**: `navigator.requestMediaKeySystemAccess(keySystem,
   configs)`, secure contexts only, gated by the `encrypted-media` permissions
   policy. A configuration lists `initDataTypes`, `audioCapabilities` /
   `videoCapabilities` (each `contentType`, `encryptionScheme` =
   `cenc`/`cbcs`/`cbcs-1-9`, `robustness`), `distinctiveIdentifier`,
   `persistentState`, `sessionTypes` (3.2-3.4) [V].
2. **MediaKeys**: `createSession(type)`, `setServerCertificate(cert)`,
   `getStatusForPolicy({minHdcpVersion})` -> `usable` or `output-restricted`
   (5.1) [V].
3. **Sessions**: `generateRequest(initDataType, initData)` -> `message` event
   (`license-request`, `license-renewal`, `license-release`,
   `individualization-request`) -> the page POSTs it to its licence server ->
   `update(response)` -> `keystatuseschange`. Also `load(sessionId)`,
   `close()`, `remove()` (6) [V]. Key statuses: `usable`, `expired`,
   `released`, `output-restricted`, `output-downscaled`, `usable-in-future`,
   `status-pending`, `internal-error` (6.3) [V]. Implementations must support
   multiple keys per session and seamless key switching (8.7) [V].
4. **Element binding**: `video.setMediaKeys(mediaKeys)`; the element fires
   `encrypted` (init data found in the stream, e.g. `pssh`) and
   `waitingforkey`; playback blocks until a usable key exists (7) [V].
5. **Decrypt and decode**: the CDM decrypts blocks by key ID ("Attempt to
   Decrypt", 7.5.4) [V]. The container is never encrypted; samples use Common
   Encryption (8.9) [V]. Per sample the pipeline needs: scheme (`cenc`
   AES-CTR / `cbcs` AES-CBC with pattern), key ID, IV, subsample
   clear/encrypted byte counts, crypt/skip pattern [I, ISO/IEC 23001-7].
6. **Isolation**: the CDM must not touch network, storage or user data
   directly; all messages pass through the user agent; persistent data is per
   origin and clearable (8.1-8.3) [V].
7. **Clear Key** (`org.w3.clearkey`) is mandatory for all user agents: JSON
   licence request `{kids, type}`, JWK Set licence, `cenc` scheme, empty
   robustness only (9.1) [V]. It gives no content protection, but it is the
   interoperable test vehicle and can be implemented entirely in the guest.

### 4.2 Robustness levels

| System | Levels | Source |
|---|---|---|
| Android MediaDrm (Widevine's native model) | `SW_SECURE_CRYPTO` (1): "DRM key management uses software-based whitebox crypto." `HW_SECURE_CRYPTO` (3): key management and crypto in a hardware-backed TEE. `HW_SECURE_DECODE` (4): plus decoding in the TEE. `HW_SECURE_ALL` (5): "decoding of content and all handling of the media (compressed and uncompressed) is handled within a hardware backed trusted execution environment." | <https://developer.android.com/reference/android/media/MediaDrm> [V] |
| Widevine marketing levels | L1 = decrypt and decode in the TEE; L2 = crypto in the TEE, decode outside; L3 = software only. Services reserve HD/UHD for L1. | Vendor write-ups only (e.g. <https://developer.bitmovin.com/playback/docs/widevine-security-levels-in-web-video-playback>); one source contradicts the L1 definition. Google's own spec is not public [I]. |
| Widevine EME robustness strings | `SW_SECURE_CRYPTO`, `SW_SECURE_DECODE`, `HW_SECURE_CRYPTO`, `HW_SECURE_DECODE`, `HW_SECURE_ALL` | [I]; Chromium uses `HW_SECURE_ALL` for hardware security and PlayReady `"3000"` with the OS CDM (search result quoting `components/cdm/renderer/widevine_key_system_info.cc`) [V, secondary] |
| PlayReady | SL150 (test), SL2000 ("Software-DRM"), SL3000 ("Hardware-DRM": "decrypted compressed and uncompressed video samples are protected by leveraging hardware security"). Licences carry `MinimumSecurityLevel`; "a SL3000 Client will have access to a higher resolution than the SL2000 Client". | <https://learn.microsoft.com/en-us/playready/overview/security-level> [V] |
| FairPlay Streaming | Apple platforms only; WebKit drives it with `AVContentKeySession` and its delegate (`WK/WebCore/platform/graphics/avfoundation/objc/CDMInstanceFairPlayStreamingAVFObjC.mm:46-159`) [V]. Hardware-backed on Apple silicon / T2 [I]. |

Effect on what a site will serve, Netflix as the example
(<https://help.netflix.com/en/node/30081>, read 2026-11-11) [V]: Windows Edge
and Chrome up to 2160p; Windows Firefox 1080p; macOS Safari 2160p, macOS
Chrome 1080p, macOS Edge 720p; Linux (any browser) 1080p and "not guaranteed".

### 4.3 Why hardware-secure paths cannot give frames to the app

- By definition (4.2), at `HW_SECURE_ALL` / SL3000 the **uncompressed** frames
  stay inside the TEE / protected path. The application process never has
  them [V, definitions above].
- EME 7.6 (non-normative): media processed by a CDM "MAY be unavailable
  through web platform APIs" such as `drawImage()` and
  `MediaElementAudioSourceNode`; with hardware pipelines, rendering features
  "MAY be unavailable" and video may be limited to rectangular, unrotated
  regions [V].
- Chromium on Windows shows the resulting architecture
  (<https://github.com/MicrosoftEdge/MSEdgeExplainers/blob/main/Media/MFCdm/explainer.md>) [V]:
  protected content is not decoded by Chromium's pipeline. A
  `MediaFoundationRenderer` ("bridges the Renderer and Windows MFMediaEngine
  interfaces",
  <https://chromium.googlesource.com/chromium/src/+/main/media/renderers/win/media_foundation_renderer.h>)
  runs in a sandboxed utility process, feeds the still-encrypted stream to
  `IMFMediaEngine` as a custom media source, and gets back only a
  **DirectComposition surface handle**, which the GPU process attaches to the
  video element's visual. Chromium handles a handle, not pixels.
- Android: a `MediaCrypto` is registered with `MediaCodec.configure(format,
  surface, crypto, flags)`; samples "remain encrypted, they are only decrypted
  when the samples are delivered to the decoder"; `requiresSecureDecoder(mime)`
  says whether a secure decoder (output to a Surface only) is needed [V,
  MediaDrm reference].
- WebKit Cocoa: protected samples are enqueued, encrypted, into
  `AVSampleBufferDisplayLayer`; the pixel-returning decompression session is
  skipped for them (2.1) [V].
- Output protection (HDCP) is enforced by the OS compositor/display path, not
  the app; EME exposes only the query `getStatusForPolicy` and the statuses
  `output-restricted` / `output-downscaled` [V].

### 4.4 The ABI shape DRM would need

Derived from 4.1-4.3 and the three native precedents (AVSampleBufferDisplayLayer
+ AVContentKeySession; MediaCodec + MediaCrypto + Surface; MF Media Engine +
content protection manager):

1. A **host-owned renderer object** (not a decoder) that accepts samples and
   presents them itself. The guest never receives frames from it.
2. Its video output is an **opaque layer**: the guest gives rectangle,
   z-order (above or below the guest's WebGPU surface), clip and visibility;
   the host compositor places it. Transforms beyond translate/scale may be
   refused. No readback, no WebGPU import.
3. **Key system objects** mirroring EME 1:1 (query access with
   contentType/robustness/encryptionScheme; sessions with
   generateRequest/update/close/remove; message and key-status events as byte
   blobs), attached to the renderer. Licence traffic stays in the guest (the
   page fetches it); the host only moves blobs.
4. **Encrypted sample metadata** on each enqueued sample: scheme, key ID, IV,
   subsample map, crypt/skip pattern. Or, where the host can only take bytes
   (a browser), the original byte stream.
5. **Policy queries**: HDCP status, supported robustness.
6. Capability honesty: a host that cannot do a key system must say so in the
   access query, so the page falls back or shows its own error.

Practical limits [I]:
- Widevine's desktop CDM is licensed to browser vendors; a third-party native
  host cannot simply load it. Realistic native DRM is FairPlay on Apple
  (needs content packaged for FairPlay and the app's entitlement to use it)
  and PlayReady on Windows via Media Foundation. Linux has no hardware path.
- In a browser host, DRM is available only through option (b) of section 3,
  using the hosting browser's CDM. Licences are bound to the hosting page's
  origin, not the guest page's origin, which licence servers may reject.
- Clear Key can be done fully in the guest (decrypt in Wasm, then use the
  ordinary decode path), so it needs nothing from the host.

### 4.5 Who is unusable without EME

- Unusable: Netflix [V, it publishes per-DRM resolution limits], Disney+,
  Prime Video, Max, Hulu, Apple TV+, Peacock, Paramount+, YouTube TV,
  YouTube purchased/rented films, Spotify web player (Widevine for audio) [I].
- YouTube's TV client (`tv`): "All formats are DRM'd without cookies"
  (<https://github.com/yt-dlp/yt-dlp/wiki/PO-Token-Guide>, edited 2026-07-12) [V].
  The desktop web client's ordinary videos are not encrypted [I; consistent
  with Nauta playing them without EME, `docs/plans/youtube-playback.md:11-36`].
- Not needed: YouTube watch/Shorts/live, TikTok, Twitch, X, Instagram,
  Facebook, Vimeo (public videos), Reddit, news sites [I].

## 5. What each site requires

### 5.1 YouTube (desktop web client)

- **Transport**: SABR ("server ABR"). The player POSTs a binary protobuf
  request (selected and preferred format ids, buffered ranges per format,
  player time, a continuity cookie, attestation data) to a `videoplayback`
  URL and receives a UMP body: length-prefixed typed parts, namely format
  initialization metadata, media header / media / media end, next request
  policy, stream protection status. Each selected format arrives as an init
  segment followed by media segments
  (<https://priveetee.github.io/Docs-PipePipe/developer-guide/sabr-protocol.html>,
  <https://unpkg.com/googlevideo@3.0.0/README.md>; both reverse-engineered,
  not official) [V, secondary]. The `web` client has "Only SABR formats
  available" [V, yt-dlp PO Token Guide]. Nauta observes the same POSTs
  (`docs/plans/youtube-playback.md:12-13`) [V].
- **All of SABR/UMP is page JavaScript.** The engine needs `fetch`/XHR with
  binary bodies and MSE; nothing SABR-specific reaches the media ABI [I,
  follows from the above].
- **Attestation**: stream protection status 1 = open, 2 = attestation about
  to be required, 3 = no media until a valid Proof-of-Origin token is sent
  [V, secondary]. The token comes from BotGuard on the web [V, yt-dlp guide].
  Nauta's playback stops at about 60 s with `ump.spsrejectfailure` for this
  reason; it is an engine-fidelity problem, not a media problem
  (`docs/plans/youtube-playback.md:19-25,79-102`) [V].
- **MSE usage**: one `SourceBuffer` for video and one for audio [I]. Nauta's
  engine, which only accepts single-codec buffers, is selected with itag 135
  (H.264 480p) + itag 140 (AAC), and 299 (H.264 1080p60) in a large window
  (`docs/plans/youtube-playback.md:12,31-35`) [V].
- **Codec selection**: the player probes `MediaSource.isTypeSupported` (and
  `canPlayType`) with strings that can carry extra parameters such as
  `framerate=60`; extensions that force H.264 work by making those return
  false for `webm`, `vp8`, `vp9`, `av01`
  (<https://github.com/erkserkserks/h264ify/blob/master/src/inject/inject.js>) [V].
  It also uses `navigator.mediaCapabilities.decodingInfo({type:
  "media-source", ...})` and prefers AV1/VP9 when `smooth`/`powerEfficient`
  [I]. So the answers the guest gives decide the formats: claim only what the
  host decodes well.
- **Formats** [I unless noted]:

  | Kind | Codec string | Container | Typical itags |
  |---|---|---|---|
  | H.264 | `avc1.4d40xx` / `avc1.64xxxx` | fMP4 | 160, 133, 134, 135 [V local], 136, 137; 60 fps: 298, 299 [V local] |
  | VP9 | `vp09.00.xx.08` | WebM | 278, 242-248, 271, 313; 60 fps: 302, 303, 308, 315 |
  | VP9 HDR | `vp09.02.xx.10` (PQ/HLG) | WebM | 330-337 |
  | AV1 | `av01.0.xxM.08` / `.10` HDR | fMP4 | 394-401, 571 (8K), 694-701 HDR |
  | AAC-LC | `mp4a.40.2` | fMP4 | 139, 140 [V local], 141 |
  | Opus | `opus` | WebM | 249, 250, 251 |
  | Surround / spatial | AAC 5.1, AC-3/E-AC-3, Opus quad (ambisonics for 360 video) | fMP4 / WebM | 256, 258, 327, 328, 380, 338 |
  | Premium 1080p | VP9 / AV1 "enhanced bitrate" | WebM / fMP4 | 356, 616, 721 |
  | Legacy muxed | H.264 + AAC, 360p | progressive MP4 | 18 |

- **Resolutions**: 144p to 2160p, 4320p in AV1/VP9; 24-60 fps; above 1080p
  there is no H.264 [I]. Without VP9 or AV1 the ceiling is 1080p.
- **WebM matters**: most Opus and all VP9 formats are WebM, so a guest that
  wants more than H.264+AAC needs a WebM demuxer and `changeType` [I].
- **Safari**: the `web_safari` client "Provides HLS formats" [V, yt-dlp
  guide]; on iPhone the MSE path needs `ManagedMediaSource` [I].
- **Live**: same MSE path with short segments and `setLiveSeekableRange`;
  low-latency modes [I].
- **EME**: no for ordinary videos; yes for purchased films, YouTube TV,
  and the TV client (4.5).
- **Quality metrics**: the player reads `getVideoPlaybackQuality()`
  (dropped/total frames) and reads `video.buffered` several times a second
  (`docs/plans/youtube-playback.md:66-68,239-243`) [V]. Those must be cheap
  and correct or the player downshifts.

### 5.2 Other sites

All cells [I] unless tagged.

| Site | Container / transport | Video codecs | Audio | MSE / progressive / HLS | EME | Typical | Exotic |
|---|---|---|---|---|---|---|---|
| **YouTube** | fMP4 + WebM over SABR/UMP | avc1, vp09, av01 | mp4a.40.2, opus | MSE, 2 SourceBuffers | No (yes for films/TV) | 144p-2160p, 24-60 fps, HDR | SABR, PO-token attestation, 5.1/ambisonics, MMS on iPhone, HLS for Safari client [V] |
| **YouTube Shorts** | Same player and formats as watch | avc1, vp09, av01 | mp4a, opus | MSE | No | Vertical, up to 1080x1920, 30-60 fps | Rapid player reuse between items; Shorts played in the Emscripten bring-up (`docs/plans/youtube-playback.md:318-319`) [V]; `consent.youtube.com` redirect breaks in-tab today (lines 157-160) [V] |
| **TikTok** | MP4 files by URL; `ext: mp4`, `vcodec: h264`, `acodec: aac` defaults; a `bitrateInfo` list of alternates with `PlayAddr` URLs (<https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/tiktok.py>) [V] | H.264; HEVC labelled `bytevc1` ("'h265' if codec == 'bytevc1'"); `bytevc2` = ByteDance VVC, "as-of-yet unplayable" [V] | AAC, muxed in the same MP4 [V]; some `media-video-hvc1` HEVC formats are video-only [V] | Progressive `<video src>` with range requests for the muxed files; MSE where the player picks split or HEVC streams | No | 540p-1080p vertical, 30 fps (some 60) | HEVC chosen via `canPlayType`/`isTypeSupported`; a Firefox bug reports frame drops on TikTok HEVC (<https://bugzilla.mozilla.org/show_bug.cgi?id=1955763>, seen in search results only) [V, secondary]; live uses FLV/HLS |
| **Twitch** | HLS, H.264/AAC, 2 s segments; player core is a WebAssembly module in a worker that transmuxes to fMP4 for MSE (Amazon IVS is the same player family) | avc1 (HEVC/AV1 for enhanced broadcasting above 1080p) | mp4a.40.2 | MSE (native HLS on iOS) | No | 160p-1080p60 | Low latency: IVS documents "under five seconds" and requires its own player for it; low latency unsupported on iOS browsers (<https://docs.aws.amazon.com/ivs/latest/LowLatencyUserGuide/player.html>) [V]; server-side ad insertion gives discontinuities; needs small-buffer playback and `playbackRate` catch-up |
| **Netflix** | fMP4 (CMAF), custom ABR | avc1, hvc1/dvh1, av01, vp09 | HE-AAC, E-AC-3 (Atmos) | MSE | **Always** (Widevine / PlayReady / FairPlay) | 720p-2160p by browser and DRM level [V, 4.2] | HDR/Dolby Vision, HDCP checks via `getStatusForPolicy`, MediaCapabilities with `keySystemConfiguration` |
| **Vimeo** | DASH (segmented fMP4) and HLS | avc1; av01 / hvc1 on capable clients | mp4a, opus | MSE; progressive MP4 fallback | No (OTT products: yes) | 240p-2160p, HDR on Apple | — |
| **X** | HLS playlists (`.m3u8`) plus direct MP4 variants with bitrates; audio-only HLS renditions exist (<https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/twitter.py>) [V] | avc1 (some hevc) | mp4a | MSE via the site's HLS player; native HLS in Safari; MP4 fallback | No | 270p-1080p, 30-60 fps | Live broadcasts/Spaces via Periscope HLS [V, extractor imports] |
| **Instagram** | A DASH manifest embedded in the page data (`video_dash_manifest`) plus direct `video_versions` URLs (<https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/instagram.py>) [V] | avc1; vp09/av01 alternates | mp4a | MSE for DASH; progressive MP4 fallback | No | up to 1080x1920, 30 fps | Many players alive at once in a feed; muted autoplay |

Player libraries used by the long tail confirm the same floor: hls.js needs
"MSE or MMS, with inputs using the video/MP4 MIME type", transmuxes TS/AAC/MP3
to fMP4 in a worker, and does DRM only through EME with fMP4 [V]; Shaka needs
MSE + EME and uses native HLS (`src=`) on iOS for FairPlay [V].

### 5.3 What the table says the engine must have

1. **fMP4 with H.264 + AAC over MSE** covers the baseline of every site above
   except Netflix [I, from the table].
2. **Progressive MP4 with range requests** is needed for TikTok and the
   fallbacks; Nauta has it (`ProgressiveMP4`, plan line 36) [V].
3. **WebM (VP9 + Opus) and AV1** raise YouTube above 1080p and cut bitrate;
   **HEVC** is the efficient TikTok path. These need host decoders with
   honest capability answers.
4. **Audio output with a real clock** is the largest functional gap today.
5. **HLS** is a manifest format handled by page JavaScript over MSE everywhere
   except Safari, where pages use native HLS. A guest that claims to be
   Safari must implement native HLS (`application/vnd.apple.mpegurl` on
   `<video src>`) in the guest; claiming Chrome avoids it [I].
6. **Low latency** needs small buffers, accurate `currentTime`, and
   `playbackRate` near 1.0 with pitch preservation, i.e. time-stretching in
   the audio path [I].
7. **Many concurrent players** (feeds) need cheap idle players and a host
   limit on hardware decoder sessions, reported as a recoverable error [I].

## 6. Recommendation: what the host ABI should expose, and in what order

### 6.1 The three candidates

| | MSE byte-stream ingestion | Demuxed sample ingestion (renderer) | WebCodecs-level chunk decode |
|---|---|---|---|
| Host does | parse, buffer, evict, decode, sync, render | decode, sync, render | decode only (plus separate outputs) |
| Guest does | forward bytes, mirror state | parse, buffer, evict | parse, buffer, evict, sync, render |
| Native mapping | none ready-made except legacy MF MSE [V 2.5]; host must ship fMP4/WebM/ADTS/TS parsers | AVSampleBufferDisplayLayer + AudioRenderer + RenderSynchronizer [V]; MediaCodec + Surface + AudioTrack; MF Media Engine with a custom source [V 4.3] | VTDecompressionSession, MF transforms, VA-API, AudioToolbox; exactly Nauta's `/bib-media/h264` device today [V] |
| Browser mapping | real `MediaSource` (direct) | re-mux to fMP4 into real MSE, or WebCodecs + shim sync | `VideoDecoder` / `AudioDecoder` (direct) |
| DRM possible | Yes (browser host only, via the hosting browser's CDM) | Yes natively (protected layer); browser host needs re-mux | No |
| Frames available to guest (CSS effects, canvas, WebGPU) | No (or via pull-back) | Optional per renderer (clear content) | Yes |
| Cross-host determinism | Poor: eviction, parser strictness and `buffered` rounding differ per host | Good | Best |
| Sandbox | Hostile container bytes parsed by the host | Hostile elementary streams decoded by the host | Same |
| Spec volatility | MSE is still a moving Working Draft (2026-11-09) [V] | Stable concept | WebCodecs is the model the user asked for |

### 6.2 Order

1. **First: WebCodecs-level decode + outputs.** Decoder objects for video and
   audio (configure with codec string + description bytes; decode chunk with
   timestamp, duration, key flag; flush; reset; close; an `isConfigSupported`
   style query returning supported / smooth / power-efficient). Video frames
   are handles that can be imported into the guest's WebGPU device without a
   copy, or copied out. Plus an **audio output** (PCM sink with a
   latency/timestamp query, so it can be the master clock) and reuse of
   wasmer-gui's per-refresh redraw event for video pacing. This is the shape
   Nauta already uses (`BibMediaCodec.h`), it maps 1:1 to the browser host's
   WebCodecs, and with the guest's existing MSE it plays YouTube, Shorts,
   TikTok, Twitch, X, Instagram and Vimeo.
2. **Second: a demuxed-sample renderer.** A host-owned player sink modelled
   on WebKit's `AudioVideoRenderer` [V 2.1]: add track (with codec config),
   enqueue sample (PTS, DTS, duration, sync flag, bytes, optional encryption
   info), "ready for more data" back-pressure, flush track, set rate, seek/
   set time, current time, stall-at-time notification, volume, and a video
   target that is either frame output or a host-composited layer. It gives
   OS-quality A/V sync, overlay-level power use and off-main-thread
   presentation (fixing the dropped frames while the guest main thread is
   busy), and it is the only shape that can later carry DRM natively (4.4).
   The guest's MSE stays as it is and feeds this instead of decoders.
3. **Third, optional: MSE byte-stream ingestion** as a host-advertised
   extension of the renderer ("append bytes of type T to this track group"),
   for one purpose: EME in a browser host, where a CDM can only be reached
   through `HTMLMediaElement` + container bytes. Shape it after WebKit's
   `RemoteSourceBufferProxy` messages [V 2.1], with the host authoritative for
   `buffered`. Do not make it the primary path and do not require native
   hosts to implement it.

EME objects (key system access, sessions, message/key-status events) come
with step 2 or 3, never with step 1. Clear Key needs none of it.

## Implications for the wasmer-media design

1. **Keep MSE out of the core ABI.** All three engines implement the segment
   parser loop, coded frame processing and eviction in portable code (2.1-2.4),
   and Nauta already runs WebCore's in Wasm (2.6). A host MSE would duplicate
   it with host-specific eviction and `buffered` behaviour (1.5).
2. **The v1 ABI is WebCodecs-shaped**: `VideoDecoder` / `AudioDecoder`
   analogues with `configure`, `decode`, `flush`, `reset`, `close` and an
   `isConfigSupported` query. Codec strings and `description` bytes use the
   WebCodecs codec registry forms (`avc1.*` + avcC, `hvc1.*` + hvcC, `vp09.*`,
   `av01.*`, `mp4a.40.2` + AudioSpecificConfig, `opus` + OpusHead), because
   that is what a guest demuxer has in hand and what the browser host passes
   through unchanged (2.6, 3.1).
3. **Capability queries must be synchronous, cheap and honest.** YouTube picks
   formats from `isTypeSupported`/`decodingInfo` answers (5.1). Expose a
   query that returns supported, smooth and power-efficient for (codec,
   width, height, bitrate, framerate, HDR metadata), and let the guest cache
   it. A host should report hardware-only codecs (HEVC in Chrome) as
   unsupported when no hardware decoder exists (3.1).
4. **Reconfiguration at a key frame without tearing down** must be a decoder
   operation (MSE quality switches; Nauta's `reconfigureCodec`), and decode
   must accept "decode but do not output" for seek pre-roll (Nauta's
   `display` flag) (2.6).
5. **Video frames must be importable into WebGPU without a CPU copy**
   (IOSurface / D3D11 texture / dmabuf natively; `VideoFrame` ->
   `importExternalTexture` in the browser). The CPU-copy path costs about 10%
   dropped frames at 480p60 in-tab today (3.1). Frame handles need explicit
   close, like `VideoFrame.close()`, because an external texture lives until
   then (3.1).
6. **Audio output and a clock are part of the project, not an afterthought.**
   Provide a PCM sink with a query for "media time T is being heard at host
   time H" (the `AudioContext.getOutputTimestamp` model) so the guest can
   slave video to audio (1.9, 3.2). Include rate change with pitch
   preservation, needed by low-latency live players (5.3).
7. **Add a demuxed-sample renderer as the second tier** (6.2 step 2), shaped
   like WebKit's `AudioVideoRenderer`: tracks, `enqueueSample`,
   `requestMediaDataWhenReady`, `flushTrack`, `setRate`, `seekTo`,
   `currentTime`, `notifyTimeReachedAndStall`. Native hosts map it to
   AVSampleBufferRenderSynchronizer + display layer, MediaCodec + Surface, or
   MF Media Engine; the browser host maps it to WebCodecs + Web Audio, or to
   re-muxed fMP4 into a real `<video>`.
8. **Give the renderer two video output modes**: frames (guest composites;
   CSS effects, canvas and WebGPU work) and **opaque host layer** (guest
   supplies rectangle, z-order relative to its WebGPU surface, clip,
   visibility). The layer mode is the power-efficient full-window path and
   the only possible output for hardware DRM (4.3, 4.4). This needs a
   coordinated extension in wasmer-gui/wasmer-webgpu, which today expose one
   surface per window (`gui.h:2468-2476`, `wguiWindowGetSurfaceSelector`, and
   `webgpu_wasix.h:20-29`, `WGPUWasixSurfaceSourceCanvas`, in the reference
   checkouts under
   `$SCRATCH/refs/gui/include/wasmer/`
   and `.../refs/webgpu/include/webgpu/`) [V].
9. **Design the sample struct now with optional encryption fields** (scheme,
   key ID, IV, subsample map, crypt/skip pattern), and reserve EME-shaped key
   system objects (access query with robustness and encryption scheme,
   sessions with generateRequest/update/close/remove, message and key-status
   events, HDCP policy query), even if v1 implements none. Retrofitting them
   would change every enqueue call (4.1, 4.4).
10. **Reserve an optional byte-stream append on the renderer**, advertised by
    the host, for browser-host DRM only (6.2 step 3). Model: WebKit's
    `RemoteSourceBufferProxy` (`Append`, `ResetParserState`,
    `RemoveCodedFrames`, `EvictCodedFrames`, `SetTimestampOffset`,
    `SetAppendWindowStart/End`; replies: init segment, buffered ranges,
    duration, eviction data).
11. **Expose a memory-pressure signal and decoder-session limits.** MSE
    buffers are 100-300 MB per SourceBuffer in browsers (1.5), the guest is
    wasm32 with a 4 GB ceiling (CLAUDE.md), and feeds create many players
    (5.3). The guest can then implement `ManagedMediaSource`-style eviction
    (1.7) and report `QuotaExceededError` early. Hosts should fail decoder
    creation with a distinct, recoverable "resources exhausted" error.
12. **Keep demuxers in the guest and plan for more of them**: fMP4 exists;
    WebM (VP9/Opus), ADTS/MP3 (generate-timestamps formats) and progressive
    MP4 are guest work, not ABI work (1.2, 5.3). The ABI only needs the
    matching decoders.
13. **Browser host: implement decode with WebCodecs in the worker and audio
    through an AudioWorklet fed by a SharedArrayBuffer ring** (COOP/COEP are
    already required), with a main-thread hook to resume the `AudioContext`
    on the first user gesture; surface a "blocked by autoplay policy" state
    to the guest so `play()` can reject as on a real browser (3.1).
14. **Browser host fallbacks must be explicit**: Safari 16.4-18.x has no
    `AudioDecoder`, Firefox Android has no WebCodecs, Firefox has no MSE in
    workers (3.1). The capability query should report these so the guest can
    fall back to its own software decoder (FFmpeg in Wasm, already built for
    H.264/AAC) rather than fail.
15. **Do not put anything YouTube-specific in the ABI.** SABR/UMP, PO tokens
    and format choice are page JavaScript; what YouTube needs from the
    platform is MSE semantics, truthful capability answers, accurate
    `buffered`/`getVideoPlaybackQuality`, and engine fidelity for attestation
    (5.1).

## Open questions

1. **YouTube internals not verified from a primary source**: the exact itag
   table, whether the web player calls `changeType`, how it weighs
   `decodingInfo` `smooth`/`powerEfficient`, and which `isTypeSupported`
   parameters it sends in 2026. A trace of the calls from the in-tab guest
   would settle this.
2. **TikTok web transport**: is the default player progressive `<video src>`
   or MSE (`blob:`), and when does it pick `bytevc1`? No primary source found;
   needs a network trace.
3. **Widevine level definitions and licensing**: no public Google document
   was found for L1/L2/L3; can a non-browser native host obtain any Widevine
   CDM at all, even L3?
4. **Origin binding of EME in a browser host**: licences are requested from
   the hosting page's origin with the hosting browser's CDM identity. Will
   Netflix-class licence servers accept that, and does the hosting page's
   `encrypted-media` permissions policy suffice?
5. **Opaque-layer compositing**: how do wasmer-gui and wasmer-webgpu express a
   second, host-owned layer under or over the guest surface (native: CALayer
   / DirectComposition visual / Wayland subsurface; browser: a `<video>`
   under a canvas with alpha)? What transforms and clips are guaranteed?
6. **MSE for WebCodecs** (`SourceBuffer.appendEncodedChunks`): shipping
   status in Chrome and whether other engines will adopt it. If it ships, the
   browser host can feed demuxed samples to a real `<video>` without
   re-muxing.
7. **Safari MSE-in-worker data conflict**: MDN data says `handle` since
   Safari 18 but `worker_support: false`; the pinned WebKit enables
   `MediaSourceInWorkerEnabled`. Needs a test on current Safari, including
   whether only `ManagedMediaSource` works in workers.
8. **Clock ownership in tier 1**: should the audio sink own the media clock
   (pull model, host callback thread) or should the guest push PCM with
   timestamps and query latency? Affects A/V sync quality under a busy guest
   thread.
9. **HDR and wide colour**: what colour metadata the frame handle must carry
   (primaries, transfer, matrix, mastering/CLL) and whether the WebGPU surface
   path can present PQ/HLG; not researched here.
10. **Firefox eviction thresholds** (about 100 MB video / 20 MB audio) and
    MPEG-2 TS MSE support per browser were not verified.
11. **Hardware decoder session limits** per platform (how many concurrent
    VideoToolbox / MF / VA-API sessions) and how Chrome reports exhaustion
    through WebCodecs; matters for feed pages.
