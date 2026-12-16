# AudioToolbox decode and the Apple presentation objects: experiments

Research date: 2026-11-11. Second pass over `../apple.md` sections 4, 5 and 7 and its open
question 10. The first pass was read from headers and other engines' source. This pass ran
code.

## 0. Method, tags, probes

Tags:

- **[V-run]**: observed in a probe on this machine. It holds for **macOS 27.0 (26A428), Apple M5 Max** only.
- **[V-hdr]**: read in an SDK header or primary document, cited as file:line.
- **[I]**: inferred or from memory. Not checked.

Citation prefixes:

| Prefix | Meaning |
|---|---|
| `SDK:` | `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/` |
| `WK:` | `third_party/WebKit/Source/` |
| `P:` | `docs/research/wasmer-media-2026-11-11/videotoolbox/probes/audio-sync/` |
| `OUT` | `$SCRATCH/vt/audio-sync` (binaries and saved outputs) |

Probe sources (all in `P:`), each a single-purpose program that finishes in under 10 s:

| Probe | What it answers |
|---|---|
| `p1_codecs_list.c` | decoders/encoders visible with no registration call |
| `p2_aac_file_decode.c` + `fmp4.h` | AAC-LC from the repository's fMP4: cookie layouts, output formats, rate conversion |
| `p3_roundtrip.c` + `acutil.h` | encode AAC-LC, Opus, FLAC, HE-AAC, ALAC; cookies; real delay by cross-correlation; throughput |
| `p4_multichannel.c` | 5.1 AAC: encoder layouts, decoder channel order, downmix |
| `p5_mp3_decode.c` | MP3 decode from an MP3 file that ships with macOS (own frame parser) |
| `p6_prime_reset_perpacket.c` | decoder `PrimeInfo`, `AudioConverterReset`, one-packet-per-call decoding |
| `p7_device_facts.c` | output device latency properties, AUHAL render timestamps, host clocks |
| `p8_cm_clocks.c` | `CMClock`, `CMAudioDeviceClock`, `CMTimebase` anchoring, timebase timers |
| `p9_present.m` | `AVSampleBufferVideoRenderer` / `DisplayLayer` / `AudioRenderer` / `RenderSynchronizer` headless |
| `p10_encoder_shapes.c` | Opus/AAC encoder frame sizes, rates, input PCM formats |

Build commands (run from `P:`; `$OUT` as above):

```
xcrun clang -O2 -Wall -Wno-four-char-constants -Wno-multichar -Wno-unused-function \
  -Wno-misleading-indentation -Wno-deprecated-declarations -o $OUT/NAME NAME.c \
  -framework AudioToolbox -framework CoreAudio -framework CoreFoundation
# p8 adds: -fblocks -framework CoreMedia
xcrun clang -O1 -fobjc-arc -Wall -Wno-four-char-constants -Wno-multichar -Wno-unused-function \
  -Wno-misleading-indentation -Wno-deprecated-declarations -Wno-unused-but-set-variable \
  -o $OUT/p9_present p9_present.m -framework AVFoundation -framework CoreMedia -framework CoreVideo \
  -framework QuartzCore -framework Foundation -framework CoreFoundation -framework IOSurface -framework AppKit
```

Compiler: Apple clang 21.0.0 (clang-2100.3.34.2). Run commands are given with each result.

The probe binaries are plain command-line executables with no entitlements and no sandbox:
`codesign -dv --entitlements - $OUT/p3_roundtrip` prints `flags=0x20002(adhoc,linker-signed)`,
`TeamIdentifier=not set`, and no entitlements block. [V-run]

No sound was produced. Decoding went to memory. The two output paths that were started
(an AUHAL unit, and a muted `AVSampleBufferAudioRenderer` at volume 0) were fed zeros only.
`p9_present ... window-off` creates one borderless, click-through 320x240 window at
(-20000,-20000), ordered behind everything, for about 4 s; nothing appears on screen.

Test inputs: `web/media/mse-aac-audio.mp4` and
`mse-avc-video.mp4`, parsed by `fmp4.h`; PCM synthesized in the probes and encoded with
`AudioConverter`; one MP3 that ships with macOS. Nothing was downloaded.

## 1. Which codecs exist with no registration step

Run: `$OUT/p1_codecs_list`. The probe calls no `AudioComponentRegister`.

```
DecodeFormatIDs (status 0, 50 ids): '.mp1' '.mp2' '.mp3' 'aac ' 'aace' 'aacf' 'aacg' 'aach' 'aacl' 'aacp' 'ac-3' 'alac' 'alaw' 'apac' 'dvi8' 'ec-3' 'flac' 'ilbc' 'ima4' 'lpcm' ... 'opus' ... 'samr' 'sawb' 'ulaw' 'usac' 'vorb' ...
EncodeFormatIDs (status 0, 16 ids): 'aac ' 'aace' 'aacf' 'aacg' 'aach' 'aacl' 'aacp' 'alac' 'alaw' 'apac' 'flac' 'ilbc' 'ima4' 'lpcm' 'opus' 'ulaw'
  sub='opus' manu='appl' flags=0x2  Opus Decoder
  sub='vorb' manu='appl' flags=0x2  Vorbis Decoder
  sub='flac' manu='appl' flags=0x2  FLAC Encoder
  sub='opus' manu='appl' flags=0x2  Opus Encoder
  'opus' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=0(ok)  enc out: fpp=960 rate=48000 flags=0x0
  'flac' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=0(ok)  enc out: fpp=4608 rate=48000 flags=0x3
  '.mp3' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'ac-3' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'ec-3' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'vorb' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'usac' 48000 Hz 2ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'opus' 48000 Hz 6ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=1718449215(fmt?)
  'aac ' 48000 Hz 6ch: decode AudioConverterNew=0(ok)  encode AudioConverterNew=0(ok)  enc out: fpp=1024 rate=48000 flags=0x0
```

- 47 `'adec'` and 13 `'aenc'` components are registered in a plain process. [V-run]
- **Opus and Vorbis decoders are present without WebKit's manual `AudioComponentRegister` step.** `AudioConverterNew` succeeds for both, and Opus decodes end to end (section 2.3). [V-run] WebKit's `dlopen` + `AudioComponentRegister` path (`WK:WebCore/platform/graphics/cocoa/WebMAudioUtilitiesCocoa.mm:71-98`) is not needed on this OS. On which older macOS it is needed was not tested. [I]
- Encoders that exist: AAC (LC, HE, HE v2, LD, ELD, ELD-SBR, ELD v2), **Opus**, **FLAC**, ALAC, APAC, iLBC, IMA4, A-law, mu-law. [V-run]
- Encoders that do not exist: **MP3**, Vorbis, AC-3, E-AC-3, xHE-AAC (`'usac'`), AMR. `AudioConverterNew` returns `'fmt?'` (`kAudioConverterErr_FormatNotSupported`, `SDK:AudioToolbox.framework/Headers/AudioConverter.h:455`). [V-run]
- The Opus encoder refuses 6 channels; the Opus decoder accepts a 6-channel `AudioConverterNew`. The AAC encoder accepts 6 and 8 channels. [V-run]
- `AudioConverterNew` succeeding is weaker than decoding. Only the codecs in section 2 were decoded. **AC-3, E-AC-3, Vorbis, xHE-AAC, MP1/MP2, AMR, multichannel Opus: converter creation succeeds, decode untested** (no system encoder to make input, and no vector was fetched).

## 2. AudioConverter decode

### 2.1 Header facts the probes rely on

- A compressed-to-PCM converter does the PCM conversion too: "the converter will perform any necessary additional conversion between your PCM format and the one created or consumed by the codec". Supported PCM pairs: rate conversion, interleave/deinterleave, 8/16/24/32-bit integer, 32/64-bit float, channel add/remove. [V-hdr] `SDK:AudioToolbox.framework/Headers/AudioConverter.h:530-553`
- The input callback "must provide a whole number of packets" and a packet description per packet. If it returns an error it must return zero packets, and the fill call returns the output produced so far plus that error: "This mechanism can be used when an input proc has temporarily run out of data, but has not yet reached end of stream." [V-hdr] `AudioConverter.h:773-804`
- `AudioConverterReset` "Should be called whenever there is a discontinuity in the source audio stream". [V-hdr] `AudioConverter.h:640-642`
- `AudioConverterPrimeInfo { leadingFrames, trailingFrames }`; default prime method is `Normal`. [V-hdr] `AudioConverter.h:372-428`
- New in macOS 26 / iOS 26: `AudioConverterFillComplexBufferRealtimeSafe` (PCM-only conversions; returns `kAudioConverterErr_OperationNotSupported` otherwise) and `AudioConverterFillComplexBufferWithPacketDependencies`. `AudioConverterPrepare` exists since macOS 15. [V-hdr] `AudioConverter.h:873-894, 896-940, 496-515`
- `kAudioFormatProperty_FormatInfo` takes "a magic cookie, or NULL" as specifier and fills an ASBD "as much as possible". [V-hdr] `SDK:AudioToolbox.framework/Headers/AudioFormat.h:157-165`
- Error codes seen below: `'!dat'` = `kAudioCodecUnsupportedFormatError`, `'bada'` = `kAudioCodecBadDataError`. [V-hdr] `SDK:AudioToolbox.framework/Headers/AudioCodec.h:976, 979`

### 2.2 AAC-LC

Run: `$OUT/p2_aac_file_decode web/media/mse-aac-audio.mp4`

```
file: timescale=44100 entry{rate=44100 ch=2} samples=88 trexDur=1024 elst=0
esds box payload (with version/flags) (31 bytes): 00 00 00 00 03 19 00 01 00 04 11 40 15 00 00 00 00 01 f4 00 00 00 e3 c3 05 02 12 08 06 01 02
AudioSpecificConfig (2 bytes): 12 08
ASC: audioObjectType=2 samplingFrequencyIndex=4 channelConfiguration=1
  FormatInfo(raw AudioSpecificConfig     ) = !dat -> rate=0 ch=0 fpp=0 flags=0x0
  FormatInfo(ES_Descriptor (esds w/o ver/flags)) = ok -> rate=44100 ch=1 fpp=1024 flags=0x0
  FormatInfo(esds payload with ver/flags ) = ok -> rate=0 ch=0 fpp=0 flags=0x0
  no cookie                          setCookie=n/a decode=ok frames=90112 (packets*1024=90112, diff=0) ...
  raw AudioSpecificConfig            setCookie=!dat decode=ok frames=90112 ...
  ES_Descriptor (esds w/o ver/flags) setCookie=ok decode=ok frames=90112 ... prime{lead=0 trail=0 get=ok ...}
  esds payload with ver/flags        setCookie=!dat decode=ok frames=90112 ...
  DecoderConfigDescriptor            setCookie=!dat decode=ok frames=90112 ...
  ASBD says 48000, raw ASC (44100)   setCookie=!dat decode=ok frames=90112 ...
  ASBD says 2ch, ES_Descriptor       setCookie=!dat decode=!dat frames=0 ...
  ASBD says 2ch, no cookie           setCookie=n/a decode=bada frames=0 ...
  ASBD with only mFormatID set: AudioConverterNew=-50
  ASBD from FormatInfo(ES_Descriptor) setCookie=ok decode=ok frames=90112 ...
```

- **The AAC magic cookie is the MPEG-4 `ES_Descriptor`** (tag `0x03`, containing the `DecoderConfigDescriptor` `0x04`, containing the `DecoderSpecificInfo` `0x05` = AudioSpecificConfig). That is the `esds` box payload **after** its 4-byte version/flags. [V-run]
- A **raw AudioSpecificConfig is rejected** (`'!dat'`) by both `kAudioConverterDecompressionMagicCookie` and `kAudioFormatProperty_FormatInfo`. So are the `esds` payload with version/flags, and a bare `DecoderConfigDescriptor`. [V-run] [REFUTED, see Verification]
- An ES_Descriptor built by the probe around a raw ASC (27 bytes, single-byte lengths) is accepted, for AAC-LC and for HE-AAC (run `$OUT/p3_roundtrip 20`):
  ```
  ES_Descriptor rebuilt by the probe from the ASC (27 bytes): 03 19 00 00 00 04 11 40 15 00 00 00 00 01 f4 00 00 01 f4 00 05 02 11 90 06 01 02
    decode[ES_Descriptor rebuilt from ASC    ] setCookie=ok   ... decode=ok   framesOut=962560 ... lag=2112 corr=0.995
  ```
  [V-run]
- **AAC-LC decodes with no cookie at all** when the ASBD carries the right channel count; the frames are identical in count and timing. A rejected cookie leaves the converter usable. [V-run]
- The ASBD **channel count must match the stream**. This file's `mp4a` sample entry says 2 channels while the ASC says 1; an ASBD built from the sample entry fails every packet (`'bada'`), and makes the correct cookie fail (`'!dat'`). The ASBD sample rate being wrong (48000 for a 44100 stream) does not stop decoding. An ASBD with only `mFormatID` is refused (`-50`). [V-run]
- So WebKit's sequence (ask `FormatInfo` with the description, fall back to the config's rate and channels: `WK:WebCore/platform/audio/cocoa/AudioDecoderCocoa.cpp:272-289`) runs **without a cookie** when the description is a raw ASC, on this OS. [V-run for the API behavior; that WebKit passes the raw ASC is read from that source]
- **Priming is not trimmed.** 88 packets give 88 x 1024 = 90112 frames. The decoder's `kAudioConverterPrimeInfo` reads `{0, 0}`. [V-run]

Priming measured with a known signal (`$OUT/p3_roundtrip 20`: 20 s of 48 kHz stereo noise+tone, encoded then decoded, delay found by cross-correlation with the original):

```
=== AAC-LC ('aac ') encode 48000 Hz 2ch, 20.0 s input ===
    default                      kAudioConverterPrimeInfo -> ok leading=2112 trailing=0
    decode[cookie as returned                ] setCookie=ok   primeDefault{ok 0,0} decode=ok   framesOut=962560 (sum of packet frames 962560, input 960000) lag=2112 corr=0.995
    decode[returned cookie + PrimeInfo.lead=enc] setCookie=ok   primeDefault{ok 0,0} setPrime=ok decode=ok   framesOut=960448 (sum of packet frames 962560, input 960000) lag=0 corr=0.995
```

- The decoded signal is **2112 frames late** and all frames are delivered. Setting `kAudioConverterPrimeInfo.leadingFrames = 2112` on the **decoder** makes the converter drop exactly 2112 frames; the output is then aligned (lag 0). [V-run]
- `leadingFrames = N` drops exactly N frames for any N tried (0, 100, 1000, 2112, 5000). [V-run] `$OUT/p6_prime_reset_perpacket`:
  ```
     leadingFrames not set   readback=0 decode=ok framesOut=194560 (dropped 0) lag=2112
     leadingFrames=100   set=ok readback=100 decode=ok framesOut=194460 (dropped 100) lag=2012
     leadingFrames=2112  set=ok readback=2112 decode=ok framesOut=192448 (dropped 2112) lag=0
  ```

HE-AAC v1 (`'aach'`, same run):

```
  output ASBD: rate=48000 ch=2 fpp=2048 bytesPerPacket=0 flags=0x0
  AudioSpecificConfig found inside the cookie (5 bytes): 13 10 56 e5 98
    default                      kAudioConverterPrimeInfo -> ok leading=2112 trailing=0
    decode[cookie as returned                ] ... framesOut=966656 ... lag=4224 corr=0.978
    decode[no cookie                         ] ... framesOut=966656 ... lag=4224 corr=0.978
    decode[returned cookie + PrimeInfo.lead=enc] ... setPrime=ok decode=ok   framesOut=964544 ... lag=2112 corr=0.978
    decode['aac ' ASBD 48000/2048 + cookie   ] AudioConverterNew=fmt?
    decode['aac ' ASBD 24000/1024 + cookie   ] setCookie=ok ... framesOut=966656 ... lag=4224 corr=0.985
```

- The HE-AAC encoder reports `leadingFrames=2112` but the measured delay through Apple's own decoder is **4224 output frames**. `PrimeInfo` under-reports by a factor of two here. [V-run] [REFUTED, see Verification]
- With the format ID `'aach'` the stream decodes with or without a cookie. With `'aac '` at 24000 Hz / 1024 frames per packet it also "works": the converter then resamples 24 kHz to the 48 kHz output. Whether that path decodes SBR was not determined (the test signal is low-passed, so correlation cannot tell). [V-run for the statuses; SBR question open]

### 2.3 Opus

`$OUT/p3_roundtrip 20`:

```
=== Opus ('opus') encode 48000 Hz 2ch, 20.0 s input ===
    default                      kAudioConverterPrimeInfo -> ok leading=312 trailing=0
  cookie after encoding  (28 bytes): 00 00 08 00 00 00 bb 80 00 00 03 c0 ff ff fc 18 00 00 00 02 00 00 00 00 00 00 00 00
  first packet bytes: fc 7a c7 fd 60 f4 2b a6
    decode[cookie as returned                ] setCookie=ok   primeDefault{ok 0,0} decode=ok   framesOut=960840 (sum of packet frames 960960, input 960000) lag=192 corr=0.962
    decode[no cookie                         ] setCookie=n/a  primeDefault{ok 0,0} decode=ok   framesOut=960840 ... lag=192 corr=0.962
    decode[OpusHead (19 bytes, RFC 7845)     ] setCookie=ok   primeDefault{ok 0,0} decode=ok   framesOut=960840 ... lag=192 corr=0.962
    decode[OpusHead + PrimeInfo.lead=preSkip ] setCookie=ok   primeDefault{ok 0,0} setPrime=ok decode=ok   framesOut=960648 ... lag=0 corr=0.962
    decode[dOps box payload (11 bytes, BE)   ] setCookie=!dat ...
    decode[garbage cookie                    ] setCookie=!dat ...
```

`$OUT/p6_prime_reset_perpacket`:

```
=== Opus: 201 packets x 960 frames = 192960; encoder PrimeInfo.leadingFrames=312 ===
     leadingFrames not set   readback=0 decode=ok framesOut=192840 (dropped 120) lag=192
     leadingFrames=0     set=ok readback=0 decode=ok framesOut=192960 (dropped 0) lag=312
     leadingFrames=312   set=ok readback=312 decode=ok framesOut=192648 (dropped 312) lag=0
```

- The decoder **accepts the 19-byte `OpusHead`** (RFC 7845 identification header, little-endian fields) as its cookie. It also accepts the encoder's own 28-byte cookie, and decodes with **no cookie**. It rejects the MP4 `dOps` box payload and garbage. [V-run]
- **The pre-skip in `OpusHead` is not applied.** With `OpusHead` carrying pre-skip 312 the output is the same as with no cookie. [V-run]
- With `PrimeInfo` untouched the Opus decoder **drops 120 frames (2.5 ms) on its own**, although `PrimeInfo` reads back `{0,0}`; the output is then 192 frames late. Setting `leadingFrames = 0` explicitly gives all frames, 312 late. Setting `leadingFrames = 312` gives exact alignment. So the host must always set `PrimeInfo` for Opus, to the pre-skip or to 0, and never rely on the default. [V-run]
- Packets are raw Opus packets (first byte `0xfc` is a TOC byte: CELT fullband 20 ms, stereo). [V-run for the bytes; TOC decoding from RFC 6716 [I]]
- More than 2 channels: not decoded here. WebKit refuses them (`WK:.../AudioDecoderCocoa.cpp:259`). Untested.

### 2.4 FLAC and ALAC

`$OUT/p3_roundtrip 20`:

```
=== FLAC ('flac') encode 48000 Hz 2ch, 20.0 s input ===
  output ASBD: rate=48000 ch=2 fpp=4608 bytesPerPacket=0 flags=0x3
  cookie after encoding  (50 bytes): 00 00 00 32 64 66 4c 61 00 00 00 00 80 00 00 22 12 00 12 00 00 16 02 00 41 dd 0b b8 03 70 00 0e a6 00 f4 e6 59 97 ...
    decode[cookie as returned                ] setCookie=ok   ... decode=ok   framesOut=960000 ... lag=0 corr=1.000
    decode[no cookie                         ] setCookie=n/a  ... decode=bada framesOut=0
    decode[raw STREAMINFO (34 bytes)         ] setCookie=!dat ... decode=bada framesOut=0
    decode['fLaC'+block hdr+STREAMINFO (42 B)] setCookie=!dat ... decode=bada framesOut=0
    decode[dfLa payload (ver/flags+block)    ] setCookie=!dat ... decode=bada framesOut=0
    decode[dfLa BOX rebuilt (size+type+payload)] setCookie=ok   ... decode=ok   framesOut=960000 ... lag=0 corr=1.000
    decode[dfLa BOX, sizes/total/MD5 zeroed  ] setCookie=ok   ... decode=ok   framesOut=960000 ... lag=0 corr=1.000
    decode[dfLa BOX with size field = 0      ] setCookie=!dat ... decode=bada framesOut=0
```

- **The FLAC cookie is a complete ISO-BMFF `dfLa` box**: 4-byte big-endian size, `'dfLa'`, 4-byte version/flags, then the metadata block header (`80 00 00 22`) and the 34-byte STREAMINFO. The size field is checked. [V-run]
- The WebCodecs FLAC description layout (`'fLaC'` + STREAMINFO block) is **rejected**, as are the bare STREAMINFO and the box payload without its header. A host must rewrap. [V-run]
- FLAC **requires** a cookie (no cookie: `'bada'`). STREAMINFO with zeroed frame sizes, total samples and MD5 is accepted. [V-run]
- FLAC is lossless through the round trip (correlation 1.000), no priming, and from float input the encoder writes 24-bit samples (`flags=0x3`; STREAMINFO bits). [V-run]
- ALAC: cookie is 24 bytes (`00 00 10 00 00 20 28 0a 0e 02 00 ff ...`), required (no cookie: `'!dat'`), lossless, no priming. [V-run]

### 2.5 MP3

There is no MP3 encoder, so the probe reads an MP3 that ships with macOS
(`/System/Library/PrivateFrameworks/PersonalAudio.framework/Versions/A/Resources/Enrollment_1.mp3`,
read-only) and splits it into frames itself. Run: `$OUT/p5_mp3_decode <that path>`

```
ID3v2 tag skipped: 6322 bytes
MPEG version id=2 (3=MPEG-1) Layer III, 22050 Hz, 2 ch, 576 frames/packet, packets=1253, first frame is Xing/Info header: no
AudioConverterNew('.mp3' -> f32) = ok
decoder kAudioConverterPrimeInfo: ok leading=0 trailing=0
decode=ok framesOut=721728 packets*spf=721728 diff=0 firstNonSilent=10789 peak=0.023 duration=32.73 s, 1842x realtime
```

- MP3 (here MPEG-2 Layer III, 22.05 kHz) decodes with no cookie; every packet yields its full 576 frames; nothing is trimmed. [V-run]
- The decoder delay of MP3 could not be measured: there is no reference signal for this file and it has no LAME tag. MPEG-1 Layer III at 44.1/48 kHz was not decoded. Untested.

### 2.6 Reset, end of stream, and one packet per call

`$OUT/p6_prime_reset_perpacket` (AAC-LC and Opus behave the same; AAC lines shown):

```
 (2) AudioConverterReset with PrimeInfo.leadingFrames=2112 set once:
     pass 1: decode=ok framesOut=192448 (dropped 2112) lag=0 ; PrimeInfo readback lead=2112 ; AudioConverterReset=ok
     pass 2: decode=ok framesOut=192448 (dropped 2112) lag=0 ; PrimeInfo readback lead=2112 ; AudioConverterReset=ok
     after end-of-stream WITHOUT reset: second pass decode=ok framesOut=0 (first pass 192448)
 (3) one FillComplexBuffer call per packet (capacity 8192 frames, proc returns 'strv' when it has no more):
     PrimeInfo not set  : frames per call: 1024 1024 1024 1024 1024 1024 1024 1024 ... (later calls != 1024: 0) status of calls='strv' total so far=194560 ; end-of-stream call: status=ok frames=0 ; grand total=194560 of 194560
     PrimeInfo.lead=enc: frames per call: 0 0 960 1024 1024 1024 1024 1024 ... total so far=192448 ; end-of-stream call: status=ok frames=0
```

- **One packet in, one packet's frames out, in the same call.** With the input callback returning a private error after one packet, each `AudioConverterFillComplexBuffer` call returns that error as its status together with exactly one packet of PCM (1024 for AAC, 960 for Opus). Nothing is held back: the end-of-stream call returns 0 frames. [V-run] [REFUTED, see Verification]
- **End of stream is sticky.** After the callback has once returned "0 packets, noErr", the converter produces nothing more until `AudioConverterReset`. [V-run]
- **`AudioConverterReset` re-arms the priming trim.** Every pass after a reset drops `leadingFrames` again. [V-run]

### 2.7 Output formats, rate conversion, channels

`$OUT/p2_aac_file_decode ...` (mono 44.1 kHz AAC source):

```
  f32 planar                         ... decode=ok frames=90112 ...
  s16 interleaved                    ... decode=ok frames=90112 ... peak=1.000
  s32 interleaved                    ... decode=ok frames=90112 ...
  f32 @48000 (SRC in converter)      ... decode=ok frames=98081 (packets*1024=90112, diff=7969) ... peak=1.112 prime{lead=0 trail=0 get=ok method=1}
      mono source -> 2ch output: peak(ch0)=1.112 peak(ch1)=1.112 max|ch0-ch1|=0.000000
  s16 @22050                         ... decode=ok frames=45056 ...
```

`$OUT/p4_multichannel` (5.1 AAC made from six tones, input labeled `MPEG_5_1_A` = L R C LFE Ls Rs):

```
AvailableEncodeChannelLayoutTags (ok): (100<<16)|1 (101<<16)|2 (114<<16)|3 (108<<16)|4 (116<<16)|4 (120<<16)|5 (124<<16)|6 (141<<16)|6 (142<<16)|7 (143<<16)|7 (127<<16)|8 (183<<16)|8 (144<<16)|8
ASC: 11 b0 -> objectType=2 freqIndex=3 channelConfiguration=6
[A: 6ch interleaved, nothing set]
  decoder OutputChannelLayout: ok tag=(124<<16)|6 bitmap=0x0 ndesc=0
            in0(300Hz)  in1(400Hz)  in2(500Hz)   in3(60Hz)  in4(700Hz)  in5(800Hz)
  out0           0.000       0.000       0.250       0.000       0.000       0.000
  out1           0.250       0.000       0.000       0.000       0.000       0.000
  out2           0.000       0.250       0.000       0.000       0.000       0.000
  out3           0.000       0.000       0.000       0.000       0.250       0.000
  out4           0.000       0.000       0.000       0.000       0.000       0.250
  out5           0.000       0.000       0.000       0.250       0.000       0.000
[B: 6ch interleaved, output layout MPEG_5_1_A]
  set kAudioConverterOutputChannelLayout tag 121: ok
  out0           0.250 ... (identity matrix: out0..5 = in0..5)
[D: 2ch interleaved, nothing set]
  out0           0.250       0.000       0.177       0.000       0.177       0.000
  out1           0.000       0.250       0.177       0.000       0.000       0.177
```

- f32 interleaved, f32 planar (one `AudioBuffer` per channel), s16 and s32 all work straight out of a decoding converter. [V-run]
- Float output is **not clipped**: peaks of 1.119 came out as float; s16 saturates at full scale. [V-run]
- **Sample-rate conversion in the same converter works** (44100 to 48000: 98081 frames for 90112 in; to 22050: 45056). The prime method then reads `Normal` (1). [V-run]
- **Decoded 5.1 AAC comes out in AAC order: C L R Ls Rs LFE** (`kAudioChannelLayoutTag_MPEG_5_1_D`, tag 124; `SDK:CoreAudioTypes.framework/Headers/CoreAudioBaseTypes.h:1290, 1356`). Setting `kAudioConverterOutputChannelLayout` to `MPEG_5_1_A` (tag 121, `:1287`) reorders to L R C LFE Ls Rs, interleaved or planar. [V-run]
- **Channel-count mismatch is mixed, not truncated**, with nothing set: mono to stereo duplicates the channel; 5.1 to stereo gives L + 0.707 C + 0.707 Ls (and the mirror), LFE dropped. `kAudioConverterPropertyPerformDownmix` and an explicit stereo output layout change nothing in that result. [V-run] The header describes a different default: "When I > O, the first O inputs are routed to the first O outputs", "When O > I ... the remaining outputs are zeroed", and `PerformDownmix` "Defaults to 0 (no channel mixing)". [V-hdr] `AudioConverter.h:121-125, 193-197`. Behavior and header disagree on this OS. [REFUTED, see Verification]
- The 5.1 downmix can exceed full scale (0.25 + 0.177 + 0.177 per input amplitude 0.25). [V-run]

## 3. AudioConverter encode (48 kHz stereo)

`$OUT/p3_roundtrip 20` and `$OUT/p10_encoder_shapes`.

### 3.1 AAC-LC

```
    get kAudioConverterEncodeBitRate                 -> ok 128000
    get kAudioCodecPropertyBitRateControlMode        -> ok 1
    ApplicableEncodeBitRates (ok): 64000 72000 80000 96000 112000 128000 144000 160000 192000 224000 256000 288000 320000
    ApplicableEncodeSampleRates (ok): 8000 11025 12000 16000 22050 24000 32000 44100 48000
    set kAudioCodecPropertyBitRateControlMode(0..3)  -> ok (all four)
    set kAudioConverterEncodeBitRate                 = 128000  -> ok ; readback ok 128000
    set kAudioConverterEncodeBitRate (odd value)     = 100001  -> ok ; readback ok 100001
    delayMode=0 set=ok           kAudioConverterPrimeInfo -> ok leading=2112 trailing=0
    delayMode=2 set=ok           kAudioConverterPrimeInfo -> ok leading=1024 trailing=0
  output ASBD: rate=48000 ch=2 fpp=1024 bytesPerPacket=0 flags=0x0
  cookie after encoding  (39 bytes): 03 80 80 80 22 00 00 00 04 80 80 80 14 40 14 00 18 00 00 01 ec 18 00 01 f4 00 05 80 80 80 02 11 90 06 80 80 80 01 02
    after encoding               kAudioConverterPrimeInfo -> ok leading=2112 trailing=448
  encode status=ok packets=940 bytes: min=221 avg=341.2 max=404; frames/packet min=1024 max=1024 (21.33 ms); sum packet frames=962560 vs input 960000 (extra 2560); measured bitrate=128301 bit/s
```

- Keys that work: `kAudioConverterEncodeBitRate` (any value in CBR mode, not only the listed ones), `kAudioCodecPropertyBitRateControlMode` 0 = constant, 1 = long-term average (the default), 2 = variable constrained, 3 = variable, `kAudioCodecPropertySoundQualityForVBR`, `kAudioConverterCodecQuality`, `kAudioCodecPropertyDelayMode`. [V-run] Constants at `SDK:AudioToolbox.framework/Headers/AudioCodec.h:516-519, 577-638`. [V-hdr]
- **The cookie is an `ES_Descriptor`, not an AudioSpecificConfig.** The ASC (`11 90` = AAC-LC, 48 kHz, 2 channels) is the `DecoderSpecificInfo` inside it, after tag `05` and a 4-byte extended length (`80 80 80 02`). A WebCodecs `description` must be cut out of the cookie. One bitrate field of the cookie changes after encoding, so read it at the end or cut the ASC, which does not change. [V-run]
- Encoder delay: `PrimeInfo.leadingFrames = 2112`, confirmed by measurement (section 2.2). `kAudioCodecDelayMode_Optimal` reports 1024; the header says the same ("For aac this number is 1024", `AudioCodec.h:630-632`). The measured delay in mode 2 was not checked. [V-run for the reported numbers]
- Packets: always 1024 frames (21.33 ms), 221-404 bytes at 128 kbit/s. Output is input + 2560 frames: 2112 priming + 448 padding, and `trailingFrames` reads 448 after the last packet. [V-run]
- Input PCM may be f32 planar or s16; the converter resamples in front of the encoder (48000 in, 44100 out). 96 kHz output and 960-frame packets are refused. [V-run] `p10`

### 3.2 Opus

```
    get kAudioConverterEncodeBitRate                 -> ok 4294966296
    get kAudioCodecPropertyBitRateControlMode        -> ok 3
    get kAudioCodecPropertyDelayMode                 -> prop 0
    ApplicableEncodeBitRates (ok): 6000 7000 8000 12000 16000 20000 24000 28000 32000 40000 50000 60000 80000 100000 120000 160000 256000 512000
    ApplicableEncodeSampleRates (ok): 8000 12000 16000 24000 48000
    set kAudioCodecPropertyBitRateControlMode(1)     = 1       -> !dat ; readback ok 0
    set kAudioConverterEncodeBitRate                 = 96000   -> ok ; readback ok 96000
  output ASBD: rate=48000 ch=2 fpp=960 bytesPerPacket=0 flags=0x0
  cookie after encoding  (28 bytes): 00 00 08 00 00 00 bb 80 00 00 03 c0 ff ff fc 18 00 00 00 02 00 00 00 00 00 00 00 00
    after encoding               kAudioConverterPrimeInfo -> ok leading=312 trailing=648
  encode status=ok packets=1001 bytes: min=240 avg=240.0 max=240; frames/packet min=960 max=960 (20.00 ms); sum packet frames=960960 vs input 960000 (extra 960); measured bitrate=96096 bit/s
```
```
  'opus' out 48000 Hz 2ch fpp=120  ... New=ok -> actual fpp=120 rate=48000 prime.leading=312 maxPacket=1276
  'opus' out 48000 Hz 2ch fpp=2880 ... New=ok -> actual fpp=2880 ...
  'opus' out 48000 Hz 2ch fpp=1024 ... New=fmt?
  'opus' out 44100 Hz 2ch fpp=0    in 44100 Hz f32 interleaved: New=fmt?
  'opus' out 48000 Hz 2ch fpp=0    in 44100 Hz f32 interleaved (SRC before the encoder): New=ok
  'opus' out 24000 Hz 2ch fpp=0    ... actual fpp=480 rate=24000 prime.leading=156
```

- Keys that work: `kAudioConverterEncodeBitRate` (default reads -1000, i.e. automatic), `kAudioCodecPropertyBitRateControlMode` 0, 2, 3 (default 3 = variable; **1 = long-term average is rejected**). `kAudioCodecPropertyDelayMode` is unsupported. `kAudioConverterCodecQuality` accepts a set but reads back 10. [V-run]
- **The cookie is not an `OpusHead`.** It is 28 bytes that read as seven big-endian 32-bit words: 2048, 48000, 960, -1000, 2, 0, 0. [V-run] Their meaning (application, rate, frame size, bitrate, channels) is a guess. [I] A WebCodecs description has to be **built by the host**: `OpusHead`, version 1, channel count, pre-skip = `PrimeInfo.leadingFrames`, input rate, gain 0, mapping family 0. WebKit does exactly that (`WK:.../WebMAudioUtilitiesCocoa.mm:425-446`). The decoder accepts that header (section 2.3). [V-run]
- Encoder delay: `leadingFrames = 312` at 48 kHz (156 at 24 kHz, 52 at 8 kHz), confirmed by measurement: decoding with `leadingFrames = 312` aligns the signal exactly. [V-run]
- Frame durations 2.5, 5, 10, 20 (default), 40 and 60 ms are accepted through `mFramesPerPacket`. Rates: 8, 12, 16, 24, 48 kHz; 44.1 kHz output is refused but 44.1 kHz **input** is accepted (the converter resamples). Mono and stereo only. [V-run]
- CBR at 96 kbit/s: every packet is exactly 240 bytes. Output is input + 960 frames (312 + 648 padding). [V-run]
- Opus-specific controls (complexity, DTX, in-band FEC, packet-loss percentage, signal type): not looked for. Untested.

### 3.3 FLAC, HE-AAC, ALAC

- FLAC: no bitrate keys (`'who?'`/`'prop'`), `kAudioConverterCodecQuality` reads 5, packets of 4608 frames (96 ms) with a shorter last packet, cookie = `dfLa` box whose STREAMINFO is incomplete before encoding and complete after. [V-run]
- HE-AAC v1: bitrates 32-80 kbit/s only (128 is not applicable; an arbitrary value is rejected with `'!dat'`), 2048 frames per packet (42.67 ms), cookie ASC is 5 bytes with the backward-compatible SBR extension. [V-run]
- ALAC: 4096 frames per packet, no bitrate keys. [V-run]

## 4. Throughput

One thread, 48 kHz stereo, one packet per input callback, f32 interleaved output in 4096-frame
chunks, 20 s of signal, two runs of `$OUT/p3_roundtrip 20` (ranges are the spread over cookie
variants and runs). [V-run]

| Codec | Decode, times real time | Encode, times real time |
|---|---|---|
| AAC-LC 128 kbit/s | 2524 - 3847 | 166 - 214 |
| HE-AAC v1 64 kbit/s | 1466 - 1899 | 298 - 315 |
| Opus 96 kbit/s CBR | 627 - 760 | 176 - 179 |
| FLAC | 906 - 1081 | 273 - 296 |
| ALAC | 756 - 920 | 358 - 424 |
| MP3 (MPEG-2 L3, 22.05 kHz, system file) | 1842 | no encoder |

Decoding one stereo stream costs between 0.03% (AAC) and 0.16% (Opus) of one core. It is negligible next to video.

## 5. Output device facts (nothing audible)

Run: `$OUT/p7_device_facts` (device names and UIDs are hidden unless `--names` is passed; they can contain a person's name).

At the time of the run the **default output device was a Bluetooth headset**, already running
for another client, and the built-in speakers were idle. Both were measured.

```
[A] DEFAULT output device: AudioObjectID=92 transport='blue' manufacturer='Apple Inc.'
  kAudioDevicePropertyNominalSampleRate=48000.0 (ok)
  kAudioDevicePropertyAvailableNominalSampleRates (ok): 24000 48000
  kAudioDevicePropertyStreamConfiguration(output): ok buffers=1 total channels=2
  kAudioDevicePropertyBufferFrameSize=512 (ok)  kAudioDevicePropertyBufferFrameSizeRange=[15, 960] (ok)  => 10.667 ms now, range 0.312..20.000 ms
  kAudioDevicePropertyLatency(output)=7680 frames (ok)  kAudioDevicePropertySafetyOffset(output)=0 frames (ok)
  output stream 0: kAudioStreamPropertyLatency=0 frames (ok); virtual format 48000 Hz 2ch 32-bit flags=0x9
  SUM device latency + safety offset + stream latency = 7680 frames = 160.000 ms; + one IO buffer (512) = 8192 frames = 170.667 ms at 48000 Hz
all devices with output channels: [id=92 transport='blue' out_ch=2] [id=71 transport='bltn' out_ch=2] [id=83 transport='virt' out_ch=2]
[A] BUILT-IN output device (not the default): AudioObjectID=71 transport='bltn' manufacturer='Apple Inc.'
  kAudioDevicePropertyNominalSampleRate=48000.0 (ok)
  kAudioDevicePropertyAvailableNominalSampleRates (ok): 44100 48000 88200 96000
  kAudioDevicePropertyStreamConfiguration(output): ok buffers=1 total channels=2
  kAudioDevicePropertyBufferFrameSize=512 (ok)  kAudioDevicePropertyBufferFrameSizeRange=[15, 4096] (ok)  => 10.667 ms now, range 0.312..85.333 ms
  kAudioDevicePropertyLatency(output)=60 frames (ok)  kAudioDevicePropertySafetyOffset(output)=48 frames (ok)
  output stream 0: kAudioStreamPropertyLatency=690 frames (ok); virtual format 48000 Hz 2ch 32-bit flags=0x9; physical format 48000 Hz 2ch 32-bit flags=0x9
  SUM device latency + safety offset + stream latency = 798 frames = 16.625 ms; + one IO buffer (512) = 1310 frames = 27.292 ms at 48000 Hz
```

| | Built-in speakers | Bluetooth headset (the default) |
|---|---|---|
| Nominal rate, available | 48000; 44100 48000 88200 96000 | 48000; 24000 48000 |
| Channels, stream format | 2, 32-bit float | 2, 32-bit float |
| Buffer frame size, range | 512; 15 - 4096 | 512; 15 - 960 |
| `kAudioDevicePropertyLatency` | 60 | 7680 |
| `kAudioDevicePropertySafetyOffset` | 48 | 0 |
| `kAudioStreamPropertyLatency` | 690 | 0 |
| Sum of the three | 798 frames = **16.6 ms** | 7680 frames = **160 ms** |
| Sum + one 512 buffer | 1310 frames = **27.3 ms** | 8192 frames = **170.7 ms** |

All [V-run]. Property meanings: device latency and stream latency add (`SDK:CoreAudio.framework/Headers/AudioHardwareBase.h:688-693, 1094-1098`); the safety offset is "the number for frames in ahead (for output) ... the current hardware position that is safe to do IO" (`:704-706`). [V-hdr]

### 5.1 What the AUHAL render callback's timestamp means

An `'ahal'` unit was created, pointed at each device, given a client format, initialized,
started for 1.2 s with a callback that writes zeros and sets
`kAudioUnitRenderAction_OutputIsSilence`, then stopped and disposed.

```
[C] AUHAL on BUILT-IN device, client rate == device rate, client format 48000 Hz f32 stereo, rendering silence
  kAudioUnitProperty_Latency = 0.000000 s (ok)
  kAudioUnitProperty_MaximumFramesPerSlice = 512 (ok)
  AudioOutputUnitStart = ok (call took 29.557 ms)
  first callback arrived 39.767 ms after AudioOutputUnitStart was called
    #0 inNumberFrames=512 mFlags=0x7 mSampleTime=0.0 mRateScalar=1.000000000 (mHostTime - now)=11.646 ms ioActionFlags=0x0 bufBytes=4096
    #1 inNumberFrames=512 mFlags=0x7 mSampleTime=512.0 ...
  callbacks 2..112: inNumberFrames min=512 max=512 ; (mHostTime - mach_absolute_time at callback entry): min=11.620 mean=11.650 max=11.668 ms
  max |delta mHostTime - delta mSampleTime/clientRate| between consecutive callbacks = 7.042 us
  over 1.173 s of mHostTime: 56320.0 client frames => 47999.8023 Hz (nominal 48000, ratio 0.999995881); last mRateScalar=1.000001870
  COMPARE: one IO buffer 10.667 ms + safety offset 1.000 ms + unit latency 0.000 ms = 11.667 ms ; observed mean (mHostTime - now) = 11.650 ms
  device latency 60 + stream latency 690 frames = 15.625 ms are NOT in mHostTime => first frame of a callback is audible about 27.275 ms after callback entry
[C] AUHAL on BUILT-IN device, client rate != device rate, client format 44100 Hz f32 stereo, rendering silence
  set client format (input scope, bus 0) 44100 Hz (device is at 48000): ok
  kAudioUnitProperty_Latency = 0.000363 s (ok)
    #0 inNumberFrames=471 ... mSampleTime=0.0 ...
    #1 inNumberFrames=470 ... mSampleTime=471.0 ...
  COMPARE: one IO buffer 10.667 ms + safety offset 1.000 ms + unit latency 0.363 ms = 12.029 ms ; observed mean (mHostTime - now) = 12.015 ms
[C] AUHAL on DEFAULT device, client rate == device rate ...
  COMPARE: one IO buffer 10.667 ms + safety offset 0.000 ms + unit latency 0.000 ms = 10.667 ms ; observed mean (mHostTime - now) = 10.642 ms
  device latency 7680 + stream latency 0 frames = 160.000 ms are NOT in mHostTime => first frame of a callback is audible about 170.642 ms after callback entry
```

- `AudioTimeStamp.mHostTime` is documented as "The host machine's time base, mach_absolute_time". [V-hdr] `SDK:CoreAudioTypes.framework/Headers/CoreAudioBaseTypes.h:856-857`
- In the render callback, **`mHostTime` = callback entry + one IO buffer + the safety offset (+ the unit's converter latency)**, within 0.03 ms, on both devices and with and without rate conversion. It does **not** contain `kAudioDevicePropertyLatency` or `kAudioStreamPropertyLatency`. The time the first frame of the buffer is heard is `mHostTime + (device latency + stream latency) / device rate`: about 27.3 ms after callback entry on the built-in speakers and 170.6 ms on the Bluetooth headset, as far as the drivers' own numbers are right. [V-run for the timestamp relation; the audible instant itself was not measured acoustically]
- The device-level callback documents the same split: `inOutputTime` is "the time at which the first frame in the data will be passed to the hardware". [V-hdr] `SDK:CoreAudio.framework/Headers/AudioHardware.h:777-780`
- `mFlags = 0x7`: sample time, host time and rate scalar are all valid. `mSampleTime` starts at 0 at start, counts **client-rate** frames, and is integral. [V-run]
- **The unit converts rates itself** (client 44100, device 48000, no change to the device). The callback then gets **470 or 471 frames, alternating**, not a fixed size, and `kAudioUnitProperty_Latency` reports 0.363 ms. [V-run]
- `mRateScalar` and `kAudioDevicePropertyActualSampleRate` show the real hardware clock on the built-in device (1.0000019; 47999.80-48000.03 Hz within the first seconds). The Bluetooth device reports exactly 1.0 and 48000.0000. [V-run]
- Consecutive timestamps are consistent to 7 us without rate conversion and 14 us with it. [V-run]
- Start-up: `AudioOutputUnitStart` took 4-45 ms and the first callback came 14-55 ms after the call. [V-run]

### 5.2 Overload: `mSampleTime` is a device position, not a count of frames delivered

Same probe, one deliberate 30 ms stall inside callback 40 (still silence):

```
  deliberate 30 ms stall inside callback #40; kAudioDeviceProcessorOverload notifications received: 1
    #40 inNumberFrames=512 mSampleTime=20480.0 (delta 512.0) mHostTime delta=10.667 ms (mHostTime - now)=11.641 ms mFlags=0x7
    #41 inNumberFrames=512 mSampleTime=22456.0 (delta 1976.0) mHostTime delta=41.166 ms (mHostTime - now)=11.645 ms mFlags=0x7
    #42 inNumberFrames=512 mSampleTime=22968.0 (delta 512.0) mHostTime delta=10.667 ms ...
    sum over the run of (mSampleTime delta - frames rendered in previous callback) = 1464.0 frames
```

- After a missed deadline `mSampleTime` jumps (1976 instead of 512) and `mHostTime` jumps with it (41.17 ms). 1464 frames of timeline passed that the callback never filled. One `kAudioDeviceProcessorOverload` notification arrived (`SDK:CoreAudio.framework/Headers/AudioHardware.h:921-925`). [V-run]
- So "frames played" must be the host's own counter of frames it handed over. `mSampleTime` minus that counter is the number of frames lost to overloads. [V-run]

### 5.3 Host clocks, and the guest's monotonic clock

```
[B] host clocks
  mach_timebase_info numer/denom = 125/3  => 1 tick = 41.666667 ns; AudioGetHostClockFrequency() = 24000000.000 Hz; AudioGetHostClockMinimumTimeDelta() = 1 ticks
  AudioConvertHostTimeToNanos(t)=16296160582375 ; t*numer/denom=16296160582375 ; difference=0 ns ; AudioConvertNanosToHostTime(roundtrip) - t = 0 ticks
  sample 0: mach_absolute_time*tb=16296160583375 CLOCK_UPTIME_RAW=16296160583375 CLOCK_MONOTONIC=16283512546000 CLOCK_MONOTONIC_RAW=16296160583375 mach_continuous_time*tb=16296160583375
            UPTIME_RAW - mach*tb = 0 ns ; MONOTONIC - UPTIME_RAW = -12648037375 ns ; MONOTONIC_RAW - UPTIME_RAW = 0 ns ; continuous*tb - MONOTONIC_RAW = 0 ns
  sample 1: ... MONOTONIC - UPTIME_RAW = -12648003166 ns ...
  elapsed between samples: CLOCK_UPTIME_RAW 6369677791 ns, CLOCK_MONOTONIC 6369712000 ns (diff 34209 ns = 5.371 ppm), CLOCK_MONOTONIC_RAW 6369677791 ns (diff 0 ns)
  clock_getres(CLOCK_MONOTONIC) = 1000 ns ; clock_getres(CLOCK_UPTIME_RAW) = 42 ns
```

- `mach_absolute_time` ticks at 24 MHz here (timebase 125/3). `CLOCK_UPTIME_RAW` in nanoseconds **equals** `mach_absolute_time * 125 / 3`, to the nanosecond. `AudioConvertHostTimeToNanos` is the same arithmetic. [V-run] The man page says the same: `CLOCK_UPTIME_RAW` "is identical to the result of mach_absolute_time() after the appropriate mach_timebase conversion", and does not increment during sleep. [V-hdr] `man clock_gettime`
- **`CLOCK_MONOTONIC` is a different clock.** It was 12.648 s **behind** `CLOCK_UPTIME_RAW`, ran **5.37-5.39 ppm faster** in three separate runs (1.6 s, 5.1 s, 6.4 s windows), and has 1 us resolution. The man page: it "will continue to increment while the system is asleep", and `CLOCK_MONOTONIC_RAW` differs from it by being "unaffected by frequency or time adjustments". [V-run] [V-hdr]
- `CLOCK_MONOTONIC_RAW` and `mach_continuous_time` equalled `CLOCK_UPTIME_RAW` at the time of the run. That says only that this machine had not slept since boot. [V-run]
- wasmer-wasix maps the WASI monotonic clock to `clock_gettime(CLOCK_MONOTONIC)`. [V-hdr] `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmer-wasix-0.704.2/src/syscalls/unix/mod.rs:36-59` (the project's lock file pins 0.705.0, whose source was not on disk: `tools/wasix/browser-page/native-launcher.Cargo.lock:6277-6278`) [REFUTED, see Verification]
- **So the host cannot convert `mHostTime` to the guest's monotonic clock with a fixed formula.** There is an offset that changes at every sleep and a rate difference of several ppm (5.4 ppm is 19 ms per hour). It can convert **per snapshot**: read `CLOCK_MONOTONIC` and `mach_absolute_time` back to back, then `guest_time = mono_now + (mHostTime - mach_now) * 125 / 3`. The extrapolation span is 11-170 ms, over which 5.4 ppm is under 1 us, so the error is the 1 us resolution of `CLOCK_MONOTONIC` plus the gap between the two reads. [V-run for the inputs; the error bound is arithmetic]
- If the guest clock were `CLOCK_UPTIME_RAW` instead, the conversion would be exact. [V-run]

## 6. CMClock, CMAudioDeviceClock, CMTimebase

Run: `$OUT/p8_cm_clocks`

```
[1] host time clock
  CMClockGetTime(host) = {value=16407417286791 timescale=1000000000 flags=0x1 => 16407.417286791 s}
  CMClockConvertHostTimeToSystemUnits(that CMTime) = 393778014882 ticks ; within [before, after]: yes
  worst |ticks -> CMTime -> ticks| error over 14286 consecutive tick values = 1 tick(s) (1 tick = 41.667 ns)
[2] audio clocks
  dlsym("CMAudioClockCreate") = 0x1949e4264 (header: API_UNAVAILABLE(macos)) ; dlsym("CMAudioDeviceClockCreate") = 0x194994894
  CMAudioDeviceClockCreate(NULL uid = default device) = 0
  CMAudioDeviceClockGetAudioDevice: status=0 deviceID=92 uid=NULL trackingDefault=1
  CMAudioDeviceClockCreateFromAudioDeviceID(built-in id 71) = 0
  default-device clock               time=16407.519066 s ... host=16407.519066 ; CMSyncGetRelativeRate(clock, host)=1.000000000
  built-in clock @1.0s (actual 47999.917 Hz) ... CMSyncGetRelativeRate(clock, host)=1.000001728
  built-in clock @3.0s (actual 48000.033 Hz) ... CMSyncGetRelativeRate(clock, host)=0.999999313
[3] timebases
  CMTimebaseSetRateAndAnchorTime(rate 1, media T=100 s, host H=now+0.5 s) = 0
    immediately after: timebase time=99.500024 ... rate=1.0
    CMSyncConvertTime(media 101 s, timebase -> host) = 16412.087797 s host = H + 1.000000 s (expected +1.0)
    CMSyncConvertTime(host H+0.25 s, host -> timebase) = 100.250000 s media (expected 100.25)
    rate set to 2.0: media (now+1 s) maps to host now + 0.500000 s (expected ~0.5) ; CMTimebaseGetEffectiveRate=2.000
    rate 0: CMSyncConvertTime(media now+1 s -> host) = {value=0 timescale=0 flags=0x0 => nan s}
  CMTimebaseCreateWithSourceClock(built-in audio device clock) = 0
    media time=0.637577 s ; media 5.0 s maps to host now + 4.360040 s ; CMSyncGetRelativeRate(timebase, host)=0.999999337
[4] CMTimebaseAddTimerDispatchSource (timer on a media timeline)
  rate 1.0 default timer flags, default queue: ... 60 firings at 60 media-fps ; lateness ...: mean=6.257 ms worst=14.023 ms
  rate 2.0 DISPATCH_TIMER_STRICT + user-interactive queue: ... mean=0.142 ms worst=5.027 ms
```

- `CMClockGetHostTimeClock()` is `mach_absolute_time` expressed in nanoseconds (timescale 1000000000). `CMClockMakeHostTimeFromSystemUnits` / `CMClockConvertHostTimeToSystemUnits` round-trip within 1 tick (41.7 ns). [V-run] [V-hdr] `SDK:CoreMedia.framework/Headers/CMSync.h:143-178`
- **`CMAudioClockCreate` is not a macOS API**: `API_AVAILABLE(ios(6.0), ...) API_UNAVAILABLE(macos)`. [V-hdr] `SDK:CoreMedia.framework/Headers/CMAudioClock.h:22-38`. The symbol is exported by the framework all the same; it was not called. [V-run]
- The macOS API is `CMAudioDeviceClockCreate(allocator, deviceUID or NULL for the default device, &clock)` and `CMAudioDeviceClockCreateFromAudioDeviceID`, macOS 10.8, unavailable on iOS. "When the device is stopped, the clock continues to tick, tracking HostTime until the device starts up again." [V-hdr] `SDK:CoreMedia.framework/Headers/CMAudioDeviceClock.h:26-51`. Both create fine in a plain process; the NULL-UID clock reports `trackingDefault=1`. [V-run]
- While the device is idle the audio clock equals the host clock (relative rate 1.000000000). While an AUHAL renders on the built-in device, `CMSyncGetRelativeRate(audioClock, hostClock)` moves off 1.0 (1.0000017, then 0.9999993) and follows `kAudioDevicePropertyActualSampleRate`. [V-run]
- **"Media time T happens at host time H"** is one call: `CMTimebaseSetRateAndAnchorTime(timebase, rate, T, H)` on a timebase whose source is the host clock (or the audio device clock, with H in that clock). `CMSyncConvertTime(t, timebase, CMClockGetHostTimeClock())` then answers "at which host time is media time t", and the reverse; both were exact to the printed microsecond, at rate 1 and 2. A future anchor extrapolates backwards (99.5 s read 0.5 s before the anchor). At rate 0 the conversion returns an invalid `CMTime`. [V-run] [V-hdr] `CMSync.h:676-697, 880-946`
- A timebase on the audio device clock converts through measured drift: "this calculation also compensates for measured drift between the clocks". [V-hdr] `CMSync.h:925-932`
- `CMTimebaseAddTimerDispatchSource` timers are **not frame-accurate** in this command-line process: mean lateness 0.1-7.4 ms and worst 5-20 ms over 60 firings each, in six passes over two runs, with default and with strict timer flags. [UNSUPPORTED, see Verification] No plain `dispatch` timer baseline was run, so this is not attributed to CoreMedia specifically. [V-run]

### 6.1 Can the audio position snapshot be produced exactly from an AUHAL callback?

The design's snapshot is (frames played, host time, latency).

| Field | Source | Exactness |
|---|---|---|
| frames played | the host's own count of frames it copied into callback buffers | exact integer. Not `mSampleTime` (section 5.2) |
| host time | `inTimeStamp->mHostTime` of that callback, in `mach_absolute_time` ticks | exact; it is the time the buffer's first frame is handed to the hardware (section 5.1) |
| latency | `(kAudioDevicePropertyLatency + kAudioStreamPropertyLatency) / device rate` | the driver's constant: 15.6 ms built-in, 160 ms Bluetooth here. Not a measurement |
| rate | `mRateScalar` | measured by the HAL on real hardware; exactly 1.0 on the Bluetooth device |

- All four are available inside the callback or as device properties, and reading them needs no lock. [V-run] [UNSUPPORTED, see Verification]
- With a client rate different from the device rate the unit resamples, `mSampleTime` and the frame count are in **client** frames, and the unit's own latency (0.363 ms) is already inside `mHostTime`. [V-run]
- The same statement in CoreMedia terms: anchor a host-clock `CMTimebase` at (media time of frame N, `mHostTime` + latency) with rate 1.0; `CMSyncConvertTime` then gives the audible host time of any media time. The host does not need CoreMedia for this; it is two additions and a multiply. [V-run for the API; the equivalence is arithmetic]
- What is not exact: the latency constant on Bluetooth and AirPlay-class devices, and any change of device, rate or buffer size, which needs the property listeners and a new snapshot epoch. [I]

## 7. The presentation tier

### 7.1 What the headers say (27.0 SDK)

- `AVSampleBufferVideoRenderer` (macOS 14) conforms to `AVQueuedSampleBufferRendering`; `AVSampleBufferDisplayLayer` exposes one as `sampleBufferRenderer` and says the layer's own enqueue methods should not be used alongside it. [V-hdr] `SDK:AVFoundation.framework/Headers/AVSampleBufferVideoRenderer.h:54-57`; `AVSampleBufferDisplayLayer.h:241-246`
- No public method attaches a bare renderer to anything on macOS: there is no "video target" symbol in the AVFoundation or AVKit headers (`grep -rn VideoTarget` over both `Headers` directories finds nothing). [V-hdr] [REFUTED, see Verification]
- The synchronizer's timebase "will be driven by the clock of an added AVSampleBufferAudioRenderer"; with none, "the source clock will be the host time clock". `setRate:time:atHostTime:` (macOS 11.3) pins the start; "this method updates the rate property synchronously, but the timebase is updated asynchronously". [V-hdr] `AVSampleBufferRenderSynchronizer.h:30-37, 65-94`
- `readyForMoreMediaData` tracks "the occupancy levels of its internal queues"; "It is safe to call enqueueSampleBuffer: when readyForMoreMediaData is NO, but it is a bad idea to enqueue sample buffers without bound". `requestMediaDataWhenReadyOnQueue:usingBlock:` calls the block "repeatedly, at its convenience". [V-hdr] `AVQueuedSampleBufferRendering.h:76-100`
- `copyDisplayedPixelBuffer` (macOS 14.4): "This will return NULL if the displayed pixel buffer is protected, no image is currently being displayed, or if the image is unavailable. This will return NULL if the rate is non-zero." [V-hdr] `AVSampleBufferVideoRenderer.h:216-221`
- Uncompressed frames must be IOSurface-backed. [V-hdr] `AVSampleBufferDisplayLayer.h:107-109`
- **New in 27.0, Swift only:** the whole polling surface (`status`, `error`, `enqueueSampleBuffer:`, `flush`, `readyForMoreMediaData`, `requestMediaDataWhenReadyOnQueue:`, `stopRequestingMediaData`, the failure notifications, and the `AVQueuedSampleBufferRendering` protocol itself) is `API_DEPRECATED` under `#if defined(__swift__)` in favor of a receiver object ("Attach renderer to a render synchronizer with sampleBufferReceiver(adding:) and use the receiver's enqueue(_:) async or enqueueImmediately(_:) methods"). The Objective-C declarations stay available. [V-hdr] `AVSampleBufferVideoRenderer.h:19-52, 63-70, 125-197`; `AVQueuedSampleBufferRendering.h:26-41`
- The audio renderer: `audioOutputDeviceUniqueID` (macOS only), "On macOS, the audio device clock may be used as the AVSampleBufferRenderSynchronizer's ... timebase's clocks"; `flushFromSourceTime:completionHandler:`; automatic flush notification on route or rate change; `allowedAudioSpatializationFormats` (macOS 12). [V-hdr] `AVSampleBufferAudioRenderer.h:58-69, 86, 190-212`

### 7.2 Video, driven headless

Runs (each about 4 s):

```
$OUT/p9_present pb renderer            # bare AVSampleBufferVideoRenderer, IOSurface NV12 buffers
$OUT/p9_present pb renderer force      # same, enqueue although not ready
$OUT/p9_present pb layer               # AVSampleBufferDisplayLayer in no layer tree
$OUT/p9_present pb window-off          # the layer inside an off-screen borderless window
$OUT/p9_present h264 web/media/mse-avc-video.mp4 layer
$OUT/p9_present h264 web/media/mse-avc-video.mp4 window-off
```

**A bare renderer does not work.** [V-run]

```
[  0.076] renderer.timebase == synchronizer.timebase: different object ; status=0 readyForMoreMediaData=0 ...
[  0.579] after 0.5 s at rate 0: enqueued=0 callbacks=0 status=0 error=nil readyForMoreMediaData=0 ...
*** Terminating app due to uncaught exception 'NSInvalidArgumentException', reason: '*** -[AVSampleBufferVideoRenderer enqueueSampleBuffer:] An AVSampleBufferDisplayLayer or video target must be added to the AVSampleBufferVideoRenderer prior to enqueueing sample buffers.'
```

- `[[AVSampleBufferVideoRenderer alloc] init]` succeeds and can be added to a synchronizer, but `readyForMoreMediaData` stays NO, the request block is never called, and `enqueueSampleBuffer:` **throws**. The only public way to a working renderer is `AVSampleBufferDisplayLayer.sampleBufferRenderer`. [V-run] [REFUTED, see Verification]

**A layer that is in no layer tree accepts and schedules frames, but shows nothing that can be read back.** [V-run]

```
[  0.027] AVSampleBufferDisplayLayer created (superlayer=0x0, not in any window); sampleBufferRenderer=0x1033e8080
[  0.097] synchronizer.timebase (video-only): source is a CMClock; ultimate source clock IS the host time clock; ...
[  0.097] recommendedPixelBufferAttributes = {     IOSurfaceCoreAnimationCompatibility = 1;     IOSurfaceProperties =     {     };     PreferRealTimeCacheModeIfEveryoneDoes = 1; }
[  0.111] requestMediaData block call #1: enqueued samples 0..1 (2 this call); readyForMoreMediaData now 0; timebase=0.0000
[  0.602] after 0.5 s at rate 0: enqueued=5 callbacks=3 status=1 error=nil readyForMoreMediaData=0 hasSufficientMediaData=1 timebase=0.0000 layer.readyForDisplay=1
[  0.673] requestMediaData block call #4: enqueued samples 5..5 (1 this call); readyForMoreMediaData now 0; timebase=0.0711
[  0.708] requestMediaData block call #5: enqueued samples 6..6 (1 this call); readyForMoreMediaData now 0; timebase=0.1065
[  1.103] playing: host elapsed=0.5014 synchronizer.currentTime=0.5013 timebase rate=1.00 enqueued=18 status=1 ready=0
[  2.257] copyDisplayedPixelBuffer (rate 0, after pause) = NULL
[  2.257] AVVideoPerformanceMetrics: totalNumberOfFrames=48 dropped=10 corrupted=0 optimizedCompositing=0 totalAccumulatedFrameDelay=0.0000
```

- The video-only synchronizer's timebase runs on the host time clock and **advances headless**; `currentTime` tracks host elapsed time within 0.1 ms. [V-run]
- **Back pressure is real and shallow for decoded frames.** At rate 0 the renderer took 5 frames (7 in the window case) and then reported not ready. While playing, the block was called about once per displayed frame and took one frame each time (46 calls for 48 frames in 1.5 s). The queue holds roughly 5-7 decoded 320x240 frames. [V-run]
- `copyDisplayedPixelBuffer` returned **NULL at every point**, and the metrics counted 10 of 48 frames dropped. [V-run]

**The same layer inside a window that is on no screen works fully.** [V-run]

```
[  0.269] layer hosted in a borderless window at (-20000,-20000) 320x240, ordered back; window.isVisible=1 occlusionState visible=0 screen=nil
[  0.856] copyDisplayedPixelBuffer (rate 0, before play) = 0x7aeb089ea0: 320x240 '420v' IOSurface=yes ; first two luma bytes decode to frame id 0 ; same CVPixelBuffer object as enqueued frame -1 ; same IOSurfaceID as enqueued frame 0 (-1 = none)
[  1.359] copyDisplayedPixelBuffer (while rate=1) = 0x7aeb08a6c0: 320x240 '420v' IOSurface=yes ; first two luma bytes decode to frame id 15 ; ... same IOSurfaceID as enqueued frame 15 (-1 = none)
[  2.513] copyDisplayedPixelBuffer (rate 0, after pause) = 0x7aeb08ba20: ... frame id 45 ; ... same IOSurfaceID as enqueued frame 45 (-1 = none)
[  2.514] AVVideoPerformanceMetrics: totalNumberOfFrames=51 dropped=0 corrupted=0 optimizedCompositing=0 totalAccumulatedFrameDelay=0.0000
[  2.564] setRate:1 time:1.0 atHostTime:(now + 0.3 s) called
[  2.765]   host elapsed since call=0.2014 currentTime=1.0000 (1.0 + elapsed - 0.3 = 0.9014) timebase rate=1.00
[  2.966]   host elapsed since call=0.4025 currentTime=1.1025 (1.0 + elapsed - 0.3 = 1.1025) timebase rate=1.00
[  3.671] copyDisplayedPixelBuffer (after flush with removal) = 0x7aeb08ba20: ... frame id 45 ...
```

- With the layer in a window's layer tree, even a window on no screen (`screen=nil`, not visible by occlusion state), `copyDisplayedPixelBuffer` returns the frame that the timebase says is current: frame 0 before play, 15 at 0.50 s, 45 after pausing at 1.504 s (30 fps content). No frames dropped. [V-run]
- The returned buffer is a new `CVPixelBuffer` object over the **same IOSurface** (same `IOSurfaceID`) that was enqueued: the renderer does not copy decoded frames. [V-run]
- It returned a buffer **while the rate was 1**, which the header says it will not. [V-run] vs [V-hdr] `AVSampleBufferVideoRenderer.h:218`
- 0.2 s after `flushWithRemovalOfDisplayedImage:YES` completed, the call still returned frame 45. [V-run]
- `setRate:time:atHostTime:` works as documented: `currentTime` holds at the given media time until the host time arrives, then tracks `time + (host - hostTime)` to 0.1 ms. [V-run] [REFUTED, see Verification]

**Compressed samples** (60 H.264 samples, 2 s, from the repository's fMP4, built into `CMSampleBuffer`s with `CMVideoFormatDescriptionCreateFromH264ParameterSets`):

```
[  0.367] H.264 source: 60 samples, 320x240, timescale 15360, NAL length size 4, first sample pts=0.0667 dur=0.0333
[  0.370] requestMediaData block call #1: enqueued samples 0..59 (60 this call); readyForMoreMediaData now 1; timebase=0.0000
[  0.867] after 0.5 s at rate 0: enqueued=60 callbacks=1 status=1 error=nil readyForMoreMediaData=1 hasSufficientMediaData=0 ...
[  0.867] copyDisplayedPixelBuffer (rate 0, before play) = 0x7bcb08a300: 320x240 '&8v0' IOSurface=yes ; ...
[  2.524] AVVideoPerformanceMetrics: totalNumberOfFrames=60 dropped=0 corrupted=0 optimizedCompositing=0 totalAccumulatedFrameDelay=0.0000
[  3.480] final: status=1 error=nil decodeFailures=0 enqueued=60 of 60, requestMediaData callbacks=1
```

- The layer decodes H.264 itself, headless: 60 frames counted, no decode-failure notification. Unattached it dropped 17 of 60; in the off-screen window it dropped none. [V-run]
- The compressed queue is deeper than the decoded one: all 60 samples (2 s) went in at once and the renderer still reported ready. Its high-water mark was not reached with this clip. Untested beyond 60 samples.
- **The system decoder's output format is `'&8v0'`**, the lossless-compressed form of `'420v'` (`SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:155`). A frame read back from the system-decoded path is not plain NV12 bytes. [V-run]
- `recommendedPixelBufferAttributes` on a layer's renderer: `IOSurfaceCoreAnimationCompatibility = 1`, empty `IOSurfaceProperties`, `PreferRealTimeCacheModeIfEveryoneDoes = 1`; on a bare renderer: empty `IOSurfaceProperties`, `MetalCompatibility = 1`. These are the attributes WebKit hand-writes (`../apple.md` 2.5). [V-run]

### 7.3 Audio renderer (muted, volume 0, digital silence)

Run: `$OUT/p9_present audio`. Default output device at the time: the Bluetooth headset.

```
[  0.104] synchronizer.timebase after adding the audio renderer: source is a CMClock; ultimate source clock IS the host time clock; ...
[  0.118] audio requestMediaData call #1: enqueued 1.00 s this call, 1.00 s total; readyForMoreMediaData=0; timebase=0.0000
[  0.618] RateDidChange notification: sync.rate=1.00 timebase rate=0.00 time=0.0000
[  0.618] setRate:1 time:0 called (returned after 10.706 ms); sync.rate=1.0 timebase rate=0.00
[  0.619] audio requestMediaData call #2: enqueued 0.80 s this call, 1.80 s total; readyForMoreMediaData=0; timebase=0.0000
[  0.867] timebase first observed moving 259.3 ms after setRate (timebase=0.0083)
[  1.157] playing: host elapsed=0.5489 currentTime=0.2979 timebase rate=1.00 relative rate to host=1.000000000 enqueued=1.80 s
[  2.227] synchronizer.timebase while playing audio: source is a CMClock; ultimate source clock is NOT the host time clock; ... clock: FigClock[AudioDeviceClock(deviceUID='(null)', deviceID=92, trackDefaultDevice=true)]: ...
[  2.228] CMSyncConvertTime(media 5.0 s -> host clock) = host now + 3.6311 s (currentTime=1.3690)
[  2.678] synchronizer.timebase after removing the audio renderer: ... ultimate source clock IS the host time clock; ...
```

- With an audio renderer attached and playing, the synchronizer's timebase source **becomes an audio device clock that tracks the default device**, the same object `CMAudioDeviceClockCreate(NULL, NULL, ...)` makes. [UNSUPPORTED, see Verification] Before play and after the renderer is removed it is the host clock. [V-run]
- **The clock does not start when `setRate:1` returns.** `rate` reads 1 at once, the timebase rate stays 0, and the timebase began to move 259 ms later (Bluetooth output). `currentTime` then stays 251 ms behind host time elapsed since the call. A video-only synchronizer starts at once (section 7.2). [V-run]
- Audio queue depth: 1.00 s of PCM accepted at rate 0, then not ready; topped up in 0.6-0.8 s steps while playing. [V-run]
- `CMSyncConvertTime(mediaTime, synchronizer.timebase, hostClock)` gives the host time of a media time. Whether that host time already includes the output latency (so that it is the audible instant) was not determined. Untested.

### 7.4 What this tier costs and what it gives, on macOS

Cost, as built in `p9_present.m` (about 200 lines of Objective-C for video + audio):

1. An `AVSampleBufferDisplayLayer` that sits in a window's layer tree. A bare renderer throws; an unattached layer drops frames and cannot be read back (7.2). So the host needs the wasmer-gui window and a sublayer in it. [V-run]
2. One `CMSampleBuffer` per sample (`CMBlockBuffer` copy + timing + sync attachment for compressed; `CMSampleBufferCreateReadyWithImageBuffer` for decoded). [V-run]
3. One `AVSampleBufferRenderSynchronizer`, `requestMediaDataWhenReadyOnQueue:` per renderer, and the notifications (decode failure, requires-flush, automatic audio flush, rate change). [V-hdr] 7.1
4. Position of the video is a `CALayer` frame. Clipping, transforms and z-order against the guest's own surface are Core Animation's, not the guest compositor's. [I]

What it gives over `VTDecompressionSession` + the application's own presentation:

| Feature | Sample-buffer tier on macOS | Evidence |
|---|---|---|
| Decode + schedule + drop accounting by the system | yes; frame-accurate against the timebase | [V-run] 7.2 |
| Audio/video on one clock, device-clock driven | yes; with a 259 ms start delay on Bluetooth | [V-run] 7.3 |
| Decoded frames back to the application | `copyDisplayedPixelBuffer` only: the current frame, on demand, `'&8v0'` when the system decoded it, NULL when protected | [V-run] 7.2; [V-hdr] `AVSampleBufferVideoRenderer.h:216` |
| FairPlay | yes: layer and audio renderer are `AVContentKeyRecipient`s [REFUTED, see Verification]; `AVContentKeySystemFairPlayStreaming` macOS 10.12.4 | [V-hdr] `SDK:AVFoundation.framework/Headers/AVContentKeySession.h:27, 179-184` |
| HDCP state, capture protection | `outputObscuredDueToInsufficientExternalProtection` (11.3), `preventsCapture` (10.15) | [V-hdr] `AVSampleBufferDisplayLayer.h:192, 221-237` |
| Picture in Picture | yes, layer-based: `AVPictureInPictureControllerContentSource initWithSampleBufferDisplayLayer:playbackDelegate:`, macOS 12 | [V-hdr] `SDK:AVKit.framework/Headers/AVPictureInPictureController_AVSampleBufferDisplayLayerSupport.h:108-125` |
| AirPlay | **not through this tier on macOS.** "Media from an AVPlayer, or from an AVSampleBufferAudioRenderer on iOS and tvOS, can be routed to compatible AirPlay destinations"; on macOS the picker's only source property is `player` (an `AVPlayer`) | [V-hdr] `SDK:AVKit.framework/Headers/AVRoutePickerView.h:78, 96` |
| System HDR tone mapping | yes for the layer [I]. **Not exclusive**: a `CAMetalLayer` with `EDRMetadata` "may be tone mapped to match the current display characteristics" (macOS 10.15), and `CALayer.toneMapMode` (macOS 15) covers "PQ, HLG and extended-range contents for CALayer and CAMetalLayers" | [V-hdr] `SDK:QuartzCore.framework/Headers/CAMetalLayer.h:124-137`; `CALayer.h:39-57, 461-470` |
| Power hints, spatial audio, time-pitch | `expectMinimumUpcomingSampleBufferPresentationTime:` (14.4), `allowedAudioSpatializationFormats` (12), `audioTimePitchAlgorithm` | [V-hdr] `AVSampleBufferVideoRenderer.h:226-250`; `AVSampleBufferAudioRenderer.h:71-86` |

None of FairPlay, PiP, HDCP or HDR was exercised in a probe.

## Implications for the wasmer-media design

Numbers refer to `../apple.md` "Implications" where a prior item exists.

1. **CORRECTS apple.md 17 and closes its open question 10: no manual codec registration on this OS.** Opus and Vorbis decoders, and Opus and FLAC encoders, are registered for a plain unentitled process (section 1), and Opus decodes end to end (2.3). Drop "the host must register the Opus/Vorbis component factories ... or bundle libopus" as a requirement for macOS 27; keep a runtime check (`AudioConverterNew` at `isConfigSupported` time), since older systems were not tested.
2. **EXTENDS 17: the host must translate every WebCodecs `description` into Apple's cookie; none passes through unchanged except `OpusHead`.**
   - AAC: wrap the AudioSpecificConfig in an `ES_Descriptor` (27 bytes for a 2-byte ASC; the probe's layout is accepted). A raw ASC is rejected (2.2).
   - FLAC: rewrap `'fLaC'` + metadata blocks into a full `dfLa` box with a correct size field (2.4).
   - Opus: pass `OpusHead` as is (2.3).
   - A rejected cookie leaves an AAC or Opus converter working without it, so the host must check the status of the set call and fail `configure` itself, or errors become silent misconfiguration.
3. **EXTENDS 17: take channels from the codec config, never from the container.** The repository's own fixture has `channelcount=2` in `mp4a` and a mono ASC; an ASBD with the wrong channel count fails every packet with `'bada'` (2.2). The host should parse the ASC (2 to 5 bytes) for object type, rate and channel configuration, pick `'aac '` versus `'aach'`/`'aacp'` from it, and treat `sampleRate`/`numberOfChannels` in the guest's config as hints.
4. **CORRECTS apple.md section 4 ("AAC decoder priming is 2112", [I]) and item 17 ("AAC priming is left to the container's edit list"): priming is neither trimmed nor reported by the decoder; the host decides, with one property.** Decoders deliver every frame and report `PrimeInfo {0,0}`. `kAudioConverterPrimeInfo.leadingFrames = N` on a decoder drops exactly N leading frames (2.2, 2.3). The ABI should carry an explicit "frames to discard at stream start" (from the edit list / `OpusHead` pre-skip / encoder delay), default 0 for AAC and pre-skip for Opus, and the host must **always set `PrimeInfo` for Opus**, because the untouched default silently drops 120 frames (2.3).
5. **New: `reset()` must clear the trim; `flush()` must be followed by a reset.** `AudioConverterReset` re-arms the leading-frame trim (2.6), so after a seek the host must set `leadingFrames = 0` (Opus: and discard its own 80 ms pre-roll if it wants one). End of stream is sticky (2.6), so WebCodecs `flush()` cannot be "signal end of input" unless the host resets afterwards; since decoders hold nothing back (next item), `flush()` can simply resolve once the queue is empty. [REFUTED, see Verification]
6. **CONFIRMS apple.md 4 for audio, with a simpler shape than video: decode is synchronous, one chunk in, one `AudioData` out, no reordering, no tail.** [REFUTED, see Verification] One `AudioConverterFillComplexBuffer` call per packet returns exactly that packet's frames (2.6). An audio decoder needs no output queue deeper than the guest's own, and its cost (0.03-0.16% of a core, section 4) does not justify a thread per decoder.
7. **EXTENDS apple.md 16: let the converter do format, rate and layout work, and pin the layout explicitly.** f32 interleaved, f32 planar and s16 come straight out of the decoder; rate conversion works in the same converter (2.7). The ABI can offer WebCodecs' `AudioData.copyTo({format, planeIndex})` formats without host code. Two traps: decoded 5.1 AAC is in C L R Ls Rs LFE order until `kAudioConverterOutputChannelLayout = MPEG_5_1_A` is set (2.7), and a channel-count mismatch is silently mixed (5.1 to stereo, mono to stereo) in contradiction to the header. [REFUTED, see Verification] The host should always set the output layout and never create a converter whose output channel count differs from the stream's unless the guest asked for a downmix.
8. **CONFIRMS apple.md 18 for audio encode, with the cookie caveat.** AAC-LC and Opus encode at 48 kHz stereo with working bitrate and mode keys (3.1, 3.2). `decoderConfig.description` must be produced by the host: cut the ASC out of the AAC `ES_Descriptor`; build `OpusHead` from `PrimeInfo.leadingFrames` (312) because Apple's Opus cookie is a private 28-byte block. Opus `bitrateMode: "variable"` maps to mode 3, `"constant"` to 0; long-term-average does not exist for Opus. Opus frame duration maps to `mFramesPerPacket` (120-2880). No MP3, Vorbis or multichannel-Opus encoder: `isConfigSupported` answers false.
9. **New: report encoder delay from measurement, not from `PrimeInfo`, for HE-AAC.** [REFUTED, see Verification] `PrimeInfo` says 2112 and the real delay through Apple's decoder is 4224 output frames (2.2). AAC-LC (2112) and Opus (312) are right.
10. **CONFIRMS apple.md 15, and fixes its timestamp semantics.** The pull callback's `mHostTime` is callback entry + one buffer + safety offset (+ converter latency); the device and stream latency come on top (5.1). The audio position snapshot should be defined as: `frames` = frames the host has handed to the device (its own counter), `host_time` = the `mHostTime` of the callback that took frame `frames`, `latency` = (device + stream latency) / rate, read at stream start and on every device-change event. All of it is available exactly in the callback (6.1). `mSampleTime` must not be the frame counter: it skips on overload (5.2); expose the skipped amount as an underrun/overload count.
11. **CORRECTS the assumption that the host can convert host time to the guest clock exactly.** The WASI monotonic clock is `CLOCK_MONOTONIC` in wasmer-wasix 0.704.2, which on macOS is offset from `mach_absolute_time` (by -12.6 s here), runs 5.4 ppm apart, and has 1 us resolution (5.3). Two workable designs: (a) the host returns snapshots **already in the guest's clock domain**, converting per snapshot with a back-to-back read of both clocks (error about 1 us); or (b) the WASIX monotonic clock on macOS moves to `CLOCK_UPTIME_RAW`, which is `mach_absolute_time` in nanoseconds exactly. The ABI should not expose raw `mach_absolute_time` values and let the guest subtract.
12. **EXTENDS apple.md 16: fixed callback sizes cannot be assumed, and the device may be slow and coarse.** With the unit resampling, the callback asks for 470/471 frames alternately (5.1); the ring buffer must serve arbitrary frame counts. Bluetooth reports 160 ms of latency and a clock that reads exactly 1.0, the built-in speakers 15.6 ms and a measurable ppm offset (5, 5.1). The guest must read latency from the snapshot per device, and a device-change event must carry rate, channels and latency. Buffer frame size is a device-global property (range 15-4096 built-in, 15-960 Bluetooth) that other applications share [UNSUPPORTED, see Verification]; the host should not shrink it by default.
13. **CORRECTS apple.md 13 (Tier B): narrower gains and a firmer cost than stated.**
    - Cost: the renderer cannot be used without an `AVSampleBufferDisplayLayer` in a window's layer tree (a bare `AVSampleBufferVideoRenderer` throws on enqueue; an unattached layer drops frames) (7.2). This answers apple.md open question 6 for the public API: **no layerless renderer.** [REFUTED, see Verification] Tier B therefore depends on wasmer-gui exposing a sublayer.
    - It does not need to be visible: a layer in an off-screen window presents, drops nothing, and returns frames (7.2).
    - AirPlay is **not** a Tier B gain on macOS (`AVRoutePickerView.h:78, 96`); it is an `AVPlayer` feature there. System HDR tone mapping is **not exclusive** to Tier B (`CAMetalLayer.EDRMetadata`, `CALayer.toneMapMode`). What remains exclusive: FairPlay, HDCP state, PiP, and system-managed decode scheduling.
    - Decoded frames pass through the renderer without a copy (same IOSurface) and `copyDisplayedPixelBuffer` is frame-accurate (7.2), so "Tier A decode feeding a Tier B presenter", which WebKit runs, is cheap. Reading back **system-decoded** frames yields `'&8v0'` lossless-compressed surfaces, which the guest cannot map as NV12 bytes.
14. **New: Tier B's clock semantics differ from Tier A's and must be in the ABI.** With an audio renderer the timebase is the audio device clock and starts about 259 ms after `play` on Bluetooth; `rate` reads 1 before time moves (7.3). A Tier B `play()` must therefore report "started at host time H / media time T" as an event, not return it. Queue depths the guest will see: about 5-7 decoded video frames, more than 2 s of compressed video, about 1 s of PCM (7.2, 7.3) [UNSUPPORTED, see Verification]; `readyForMoreMediaData` plus the request block is the back-pressure signal and maps onto a "want more" event per track.
15. **EXTENDS the clock design: CoreMedia is optional for Tier A.** `CMTimebaseSetRateAndAnchorTime` + `CMSyncConvertTime` express "media time T at host time H" exactly (section 6), and `CMAudioDeviceClockCreate` is the macOS audio clock (`CMAudioClockCreate` is iOS-only). But the same mapping is plain arithmetic on the snapshot of item 10, and `CMTimebase` dispatch timers were up to 20 ms late here [UNSUPPORTED, see Verification], so a Tier A host should schedule video against the display link or its own timer, not against timebase timers.
16. **New: build against the Objective-C surface.** In the 27.0 SDK the queue-polling API of the sample-buffer renderers is deprecated for Swift in favor of a receiver object; the Objective-C declarations are unchanged (7.1). A Rust host through `objc2` is unaffected today, but this is the part of the tier Apple is reshaping.

## Still open

1. **Decode of AC-3, E-AC-3, Vorbis, xHE-AAC, MP1/MP2, AMR and multichannel Opus.** `AudioConverterNew` succeeds for all; no input could be made on this machine. Needs small conformance vectors and a parser each.
2. **MP3 delay and MPEG-1 Layer III.** Only an MPEG-2 Layer III 22.05 kHz file was decoded; the 529/1105-frame decoder delay question and Xing/LAME gapless trimming are unmeasured.
3. **HE-AAC through the `'aac '` format ID:** does that path decode SBR or only the core plus resampling? And is the 4224-frame HE-AAC delay stable across bitrates and for HE-AAC v2?
4. **Why the Opus decoder drops 120 frames by default**, and whether that default is the same on older macOS and on iOS.
5. **The audible instant.** The latency properties are driver constants (160 ms for Bluetooth). No acoustic or loopback measurement was made, so the true output latency, and how far Bluetooth deviates from 160 ms, is unknown. The same holds for `CMSyncConvertTime` on a synchronizer timebase: does its host time include output latency?
6. **`CLOCK_MONOTONIC` versus `mach_absolute_time` across sleep** was not observed (the machine was not put to sleep). The man page says the offset changes; by how much per sleep, and whether the 5.4 ppm rate is stable over hours, is unmeasured. wasmer-wasix 0.705.0 (the pinned version) was not read.
7. **Older systems.** Everything here is macOS 27.0 on an M5 Max. Which macOS first registers Opus/Vorbis decoders and the Opus/FLAC encoders by default, and whether iOS behaves the same, is unknown.
8. **Compressed-queue high-water mark and long runs** of the display layer: only a 2 s, 60-sample clip was fed. Behavior with B-frames [REFUTED, see Verification], with a format change, and after sleep (`requiresFlushToResumeDecoding`) was not exercised.
9. **Layer placement in the real host:** z-order and clipping of an `AVSampleBufferDisplayLayer` against the guest's wgpu `CAMetalLayer` in a winit `NSView`, and whether an off-screen-hosted layer is throttled when the application is hidden or under App Nap.
10. **FairPlay, PiP, HDCP and HDR** paths were read in headers only.
11. **Timebase timer lateness** (up to 20 ms): not separated from general `dispatch` timer behavior in a command-line process; a GUI application with a display link may differ.
12. **Opus encoder controls** beyond bitrate, mode and frame size (complexity, DTX, FEC, packet-loss percentage) were not searched for.
13. **AudioConverter channel-mix default** contradicts the header on this OS (2.7). Whether `kAudioConverterChannelMap` restores plain routing, and what the default is on other OS versions, is untested.

## Verification (independent pass)

Done 2026-11-11 on the same machine (macOS 27.0 26A428, Apple M5 Max, Apple clang 21.0.0), by a second
reviewer whose brief was to refute. Everything tagged [V-run] below holds for this OS and chip only. The
machine was under heavy unrelated load during this pass (load average 10 to 37), which matters for the
timing figures.

`VOUT` = `$SCRATCH/vt/verify-audio-sync`
(rebuilt binaries, saved outputs `p1.out` ... `p9_*.out`, and the verifier's own scratch probes
`x1_audio_extra.c`, `x1b_opus_head.c`, `x2_present_extra.m`, `x3_realitykit.swift`, `x4_reset_prime.c` with
outputs `x*.out`). The extra probes are scratch files, not part of the repository; the lines the corrections
rest on are quoted here. They were built with the report's own flags plus `-I P:` (for `acutil.h` / `fmp4.h`);
`x2` adds `-framework VideoToolbox -framework CoreAudio`; `x3` is `xcrun swiftc -O -suppress-warnings`.

### A. What reproduced

All ten probes built with the commands in section 0 without a warning or error, and ran to completion
(`p9_present pb renderer force` aborts with the quoted exception, exit 134, as the report shows).

| Probe | Result of the re-run |
|---|---|
| `p1` | identical: 50 decode / 16 encode format IDs, 47 `'adec'`, 13 `'aenc'`, same `AudioConverterNew` table |
| `p2` | identical line for line (cookie layouts, 90112 frames, 98081 / 45056 after rate conversion, peaks) |
| `p3` | identical in every status, frame count, cookie byte, prime value and lag (2112, 4224, 192, 0). Throughput differs, see B |
| `p4` | identical matrices, layouts and tags |
| `p5` | identical except throughput (1599x here, 1842x in the report) |
| `p6` | identical |
| `p7` | same device facts to the frame (60/48/690 built-in, 7680/0/0 Bluetooth); `mHostTime - now` means 11.644 / 12.004 / 10.634 / 10.992 ms against predicted 11.667 / 12.029 / 10.667 / 11.029; overload jump 1972 frames (report 1976), 1460 lost (1464); `CLOCK_MONOTONIC` 5.454 ppm fast (report 5.37-5.39) |
| `p8` | sections 1 to 3 the same; section 4 (timers) does **not** reproduce, see B |
| `p9` | all six video modes and the audio mode behave as described: bare renderer never ready and throws; unattached layer returns NULL and counts drops (10 of 49 decoded-frame, 15 of 60 H.264; the report had 10 of 48 and 17 of 60); off-screen window returns frames 0 / 15 / 45, 0 dropped, same IOSurfaceID, `'&8v0'` for system-decoded; audio timebase switches to `AudioDeviceClock(deviceID=92, trackDefaultDevice=true)` and starts 253 and 289 ms after `setRate:1` in two runs (report: 259) |
| `p10` | identical |

Two measurements are stronger than the report says:

- The `CLOCK_MONOTONIC` rate offset is stable over a longer baseline. Report's sample: offset
  -12648037375 ns at uptime 16296.16 s. This pass: -12642024666 ns at 17398.82 s. That is 6012709 ns over
  1102.66 s = **5.45 ppm**, the same rate the 6 s windows show. [V-run]
- The pinned wasmer-wasix **0.705.0** source is on disk and says the same thing as 0.704.2
  (`third_party/wasmer-pin-7096/lib/wasix/src/syscalls/unix/mod.rs:17, 41`: `Snapshot0Clockid::Monotonic => CLOCK_MONOTONIC`;
  `Cargo.toml:3` `version = "0.705.0"`). [V-hdr] See C5 for what the report's formula still misses.

Source review of the probes found them to measure what the report says, with these limits (none changes a
result above; each is used in section C or D):

- `p2` reads integer output as `int16_t` whatever the format, so its `s32` line checks status and frame count only.
- `p2` and `ac_decode_all` stop at the first error, so "fails every packet" was observed for the first call only.
- `p6` searches lags -2048..6000, so the `lag=` printed for `leadingFrames=5000` (-1688 for AAC, 3381 for Opus) is a
  spurious peak; for N=5000 only the dropped-frame count is evidence, not where the frames were dropped.
- `p6` prints the status of the **last** per-packet call only.
- `p7` identifies the "one IO buffer" term of `mHostTime` at a single buffer size (512) on both devices; the safety-offset
  and unit-latency terms are separated by the two devices and the two client rates.
- `p9`'s quoted "bare renderer" block splices the non-force run (`after 0.5 s ...`) with the force run (the exception).
- `p3` and `p5` time decode with wall-clock time, so the throughput figures fall when the machine is busy.

### B. What did not reproduce

1. **Timebase timer lateness (section 6, Implication 15).** The report: mean 0.1-7.4 ms, worst 5-20 ms, "with default and
   with strict timer flags". Six runs of `$VOUT/p8_cm_clocks` here (24 passes): default flags mean 1.3-3.3 ms,
   worst 2.3-5.3 ms; `DISPATCH_TIMER_STRICT` + user-interactive queue mean **0.03-0.11 ms, worst 0.05-2.0 ms**. [V-run]
   ```
   rate 1.0 default timer flags, default queue: ... mean=2.291 ms worst=3.693 ms
   rate 2.0 DISPATCH_TIMER_STRICT + user-interactive queue: ... mean=0.038 ms worst=0.147 ms
   rate 1.0 DISPATCH_TIMER_STRICT + user-interactive queue: ... mean=0.075 ms worst=2.029 ms   (worst strict pass of 12)
   ```
   No pass reached 6 ms, with the machine more loaded than in the report's run. The report's saved output
   (`OUT/p8.out`) shows 14-15 ms worst, not 20. The statement that strict timers are not frame-accurate is not
   supported; the 1.3-3.3 ms mean of the default passes is what default `dispatch` timer leeway looks like. [I]
   Also: the probe runs 4 passes per run, so "six passes over two runs" does not match the source.
2. **Throughput table (section 4).** Three runs of `$VOUT/p3_roundtrip 20`, decode / encode, times real time:
   AAC-LC 396-2661 / 51-169; HE-AAC 961-1837 / 184-239; Opus 118-536 / 47-140; FLAC 223-791 / 67-195;
   ALAC 543-873 / 267-406. [V-run] In the first two runs every figure except AAC-LC encode (169, inside the report's
   166-214) is 20-35% below the report's range. In the third run, at load average 37, AAC-LC, Opus and FLAC fell by up to
   5x while ALAC landed inside the report's range: the figures follow machine load from second to second. The table is a
   best case on a quiet machine, measured in wall time. The conclusion that audio decode is negligible survives (worst
   case here: Opus at 1/118 = 0.85% of a core).
3. **"Consistent to 7 us without rate conversion and 14 us with it" (5.1).** This pass: 6.96 us and 0.00 us without,
   13.6 us and **20.4 us** with. [V-run] The bound with rate conversion is at least 20 us.
4. **Audio start delay (7.3).** 259 ms is one sample of a first start. See C10.

### C. Refuted claims, with corrections

**C1. "`PrimeInfo` under-reports by a factor of two" for HE-AAC (2.2) and Implication 9.** The header range the report itself
cites for the delay modes says: "Note that for layered streams like aach and aacp, the priming information always refers to
the base layer." [V-hdr] `SDK:AudioToolbox.framework/Headers/AudioCodec.h:619-621`. 2112 base-layer frames at the 24 kHz
core are 4224 frames at the 48 kHz output, which is exactly what was measured. `$VOUT/x1_audio_extra` section E confirms the
factor is 2 at every rate and for HE-AAC v2:
```
AAC-LC 48000       fpp=1024 encoder PrimeInfo.leading=2112 ; ... measured lag=2112 frames (corr 0.994) ; lag / PrimeInfo.leading = 1.000
HE-AAC v1 48000    fpp=2048 encoder PrimeInfo.leading=2112 ; ... measured lag=4224 frames (corr 0.976) ; lag / PrimeInfo.leading = 2.000
HE-AAC v1 44100    fpp=2048 encoder PrimeInfo.leading=2112 ; ... measured lag=4224 frames (corr 0.978) ; lag / PrimeInfo.leading = 2.000
HE-AAC v1 32000    fpp=2048 encoder PrimeInfo.leading=2112 ; ... measured lag=4224 frames (corr 0.979) ; lag / PrimeInfo.leading = 2.000
HE-AAC v2 48000    fpp=2048 encoder PrimeInfo.leading=2112 ; ... measured lag=4224 frames (corr 0.967) ; lag / PrimeInfo.leading = 2.000
```
[V-run] Correction: `PrimeInfo` is right and documented; it is in **core-rate frames** for `'aach'`/`'aacp'`. The host converts
with `leadingFrames x (output rate / core rate)` (x2 with SBR); no measurement is needed. The decoder-side
`PrimeInfo.leadingFrames` is in output frames (setting 2112 dropped 2112 output frames and left lag 2112), so the two
properties use different units for these formats.

**C2. "Nothing is held back: the end-of-stream call returns 0 frames" (2.6); Implication 6 "no tail"; Implication 5
"decoders hold nothing back ... `flush()` can simply resolve once the queue is empty".** True for AAC-LC, Opus, FLAC and
ALAC decoded at the stream's own rate. False for HE-AAC and for any converter that also converts the sample rate, which
Implication 7 recommends. `$VOUT/x1_audio_extra` section B, one `AudioConverterFillComplexBuffer` call per packet,
`PrimeInfo` untouched:
```
AAC-LC 48000 -> f32 48000 (report's case)    ... frames per call: 1024 1024 1024 ... ; END-OF-STREAM call: status=ok frames=0
AAC-LC 48000 -> f32 44100 (SRC in converter) ... frames per call: 926 940 941 941 941 941 940 941 941 941 ... calls 10..n-2: min=940 max=941 ... ; END-OF-STREAM call: status=ok frames=16
AAC-LC 48000 -> f32 96000 (SRC in converter) ... frames per call: 2016 2048 2048 ... ; END-OF-STREAM call: status=ok frames=32
HE-AAC 'aach' 48000 -> f32 48000             ... frames per call: 1086 2048 2048 ... ; END-OF-STREAM call: status=ok frames=962
FLAC 48000 -> f32 48000                      ... frames per call: 4608 4608 ... ; END-OF-STREAM call: status=ok frames=0
ALAC 48000 -> f32 48000                      ... frames per call: 4096 4096 ... ; END-OF-STREAM call: status=ok frames=0
Opus 48000 -> f32 44100 (SRC in converter)   ... frames per call: 757 882 882 ... ; END-OF-STREAM call: status=ok frames=15
```
[V-run] The HE-AAC decoder keeps 962 frames (the first call is short by 962, and they come out only when the input
callback signals end of stream). A rate-converting converter keeps 15-32 frames and its per-call count varies (940/941).
The report's own quoted line also shows calls that return nothing: with the trim set, AAC gives `0 0 960 1024 ...`, and an
untouched Opus decoder gives 840 for the first packet (`p6`: `frames per call: 840 960 960 ...`). Correction for the
design: one chunk in can give zero, a short, or a varying number of frames; `flush()` must make the end-of-stream call to
collect the tail (then `AudioConverterReset`, because end of stream is sticky), and output timestamps must come from a
running frame count, not from the chunk.

**C3. "Channel-count mismatch is mixed, not truncated ... Behavior and header disagree on this OS" (2.7); Implication 7
"silently mixed ... in contradiction to the header".** The mix is specific to the **AAC decode path**. A PCM-to-PCM
converter follows the header for N to 2. `$VOUT/x1_audio_extra` section A (input channel k carries the constant 0.1 x (k+1)):
```
PCM 6ch -> 2ch inLayout=0 outLayout=0 downmix=0: ... output frame 2000: 0.1000 0.2000
PCM 1ch -> 2ch inLayout=0 outLayout=0 downmix=0: ... output frame 2000: 0.1000 0.1000
PCM 2ch -> 1ch inLayout=0 outLayout=0 downmix=0: ... output frame 2000: 0.1000
PCM 2ch -> 6ch inLayout=0 outLayout=0 downmix=0: ... output frame 2000: 0.1000 0.2000 0.0000 0.0000 0.0000 0.0000
PCM 6ch -> 2ch inLayout=121 outLayout=101 downmix=0: ... output frame 2000: 0.1000 0.2000
PCM 6ch -> 2ch inLayout=121 outLayout=101 downmix=1: ... output frame 2000: 0.2757 0.3464
PCM 6ch -> 2ch inLayout=0 outLayout=0 downmix=1: ... output frame 2000: 0.1000 0.2000
```
[V-run] So: 6 to 2 and 2 to 1 route the first channels and discard the rest, 2 to 6 zero-fills, exactly as
`AudioConverter.h:121-125` says; only mono to stereo duplicates, against the header. With both layouts set and
`PerformDownmix = 1` the converter's own mixer gives L + 0.707 C + 0.707 Ls **scaled by 0.414** (0.2757 / 0.6656), a
different, normalized matrix from the unnormalized 1 / 0.707 / 0.707 that `p4` saw from the AAC decoder, where
`PerformDownmix` changed nothing. That the AAC downmix is done inside the codec is the likely reading. [I] Correction for
the design: a host that decodes to the stream's channel count and then converts PCM gets truncation, not a downmix; a host
that asks the AAC decoder for 2 channels gets an unnormalized downmix that can clip in integer formats; the two paths do
not agree, so the host should own the matrix.

**C4. "No public method attaches a bare renderer to anything on macOS" (7.1); "The only public way to a working renderer is
`AVSampleBufferDisplayLayer.sampleBufferRenderer`" (7.2); Implication 13 "no layerless renderer".** The grep covered
AVFoundation and AVKit only. RealityKit has a public video target for a bare renderer since macOS 15:
`VideoMaterial.init(videoRenderer: AVSampleBufferVideoRenderer)` and `VideoPlayerComponent.init(videoRenderer:)`. [V-hdr]
`SDK:RealityFoundation.framework/Versions/A/Modules/RealityFoundation.swiftmodule/arm64e-apple-macos.swiftinterface:4110-4116, 13370-13376`.
`$VOUT/x3_realitykit` (no layer, no window):
```
bare renderer: readyForMoreMediaData=false status=0
after VideoMaterial(videoRenderer:): readyForMoreMediaData=true status=0 material.videoRenderer===r: true
enqueueSampleBuffer: called 3 times without an exception; status=1 error=nil readyForMoreMediaData=false
copyDisplayedPixelBuffer at rate 0: NULL
after 0.3 s of play: currentTime=0.300634583 status=1 copyDisplayedPixelBuffer: NULL readyForMoreMediaData=true
```
[V-run] The renderer becomes ready, takes frames without the `NSInvalidArgumentException`, applies back pressure and resumes
after play. Nothing was rendered in that run (no RealityKit scene was drawn), so `copyDisplayedPixelBuffer` stayed NULL,
as it does for an unattached layer. Whether `RealityRenderer` (same interface file, line 2022) can draw such a material
into a Metal texture, which would be a layerless and windowless Tier B, is untested. The API is Swift-only, so a Rust host
needs a Swift shim. Correction: "no layerless renderer through AVFoundation's Objective-C surface" is what the report shows.

**C5. "the project's lock file pins 0.705.0, whose source was not on disk" (5.3).** It is on disk (section A), and it
agrees. But the guest's clock is not `CLOCK_MONOTONIC` alone: `clock_time_get` adds a per-clock offset that
`clock_time_set` can change (`third_party/wasmer-pin-7096/lib/wasix/src/syscalls/wasi/clock_time_get.rs:38-43`,
`env.state.clock_offset`). [V-hdr] The per-snapshot conversion in 5.3 and Implication 11(a) must add that offset, or be done
inside wasmer-wasix where it is known.

**C6. FairPlay row of 7.4: "layer and audio renderer are `AVContentKeyRecipient`s" [V-hdr] `AVContentKeySession.h:27, 179-184`.**
The cited lines declare the FairPlay key system constant and `addContentKeyRecipient:`; they say nothing about the layer or
the audio renderer. In the 27.0 headers the only declared conformance is `AVURLAsset`
(`SDK:AVFoundation.framework/Headers/AVAsset.h:1003`); `AVSampleBufferDisplayLayer.h`, `AVSampleBufferVideoRenderer.h` and
`AVSampleBufferAudioRenderer.h` contain no content-key declaration at all (`grep -n -i contentkey` finds nothing). What the
header documents for this tier is per-sample attachment: "The client is expected to attach AVContentKeys to
CMSampleBuffers that have been created by the client for enqueueing with AVSampleBufferDisplayLayer or
AVSampleBufferAudioRenderer", `AVSampleBufferAttachContentKey(sbuf, contentKey, &error)`. [V-hdr]
`SDK:AVFoundation.framework/Headers/AVContentKeySession.h:694-701`. FairPlay through Tier B stands; the mechanism is
`AVSampleBufferAttachContentKey` on each sample, which changes what the ABI's enqueue call has to carry.

**C7. "`setRate:time:atHostTime:` works as documented: `currentTime` holds at the given media time until the host time
arrives" (7.2).** The header says the opposite about the timebase: "If hostTime is in the future, the timebase will
immediately start running at the requested rate from an earlier time". [V-hdr] `AVSampleBufferRenderSynchronizer.h:70`.
Both are true of different objects. `$VOUT/x2_present_extra anchor`:
```
elapsed=0.0546  sync.currentTime=1.0000  CMTimebaseGetTime(sync.timebase)=0.7546  timebase rate=1.00
elapsed=0.2713  sync.currentTime=1.0000  CMTimebaseGetTime(sync.timebase)=0.9713  timebase rate=1.00
elapsed=0.3249  sync.currentTime=1.0250  CMTimebaseGetTime(sync.timebase)=1.0250  timebase rate=1.00
```
[V-run] `-currentTime` is clamped at `time`; the **timebase** is already running at rate 1 from `time - 0.3 s`. A host
that reads the timebase (or `CMSyncConvertTime` on it) sees media time advancing before the anchor, and the header warns
that buffers earlier than the anchor "will still be processed". The ABI must say which of the two it reports.

**C8. "A raw AudioSpecificConfig is rejected (`'!dat'`) by both ... So are the `esds` payload with version/flags" (2.2).** For
`kAudioFormatProperty_FormatInfo` the `esds` payload with version/flags is **not** rejected: it returns `noErr` and an
all-zero description, as the report's own quoted line shows (`FormatInfo(esds payload with ver/flags ) = ok -> rate=0 ch=0 fpp=0`;
reproduced). [V-run] A host that treats `noErr` as success builds a converter with rate 0 and 0 channels. Check the
filled fields, not the status.

**C9. Still open 8: "Behavior with B-frames ... was not exercised".** The fixture has reordered frames, and they were
exercised. `$VOUT/x2_present_extra h264 .../mse-avc-video.mp4`:
```
stream: 60 samples; samples whose PTS is lower than the previous sample's PTS (decode order != presentation order): 24
copyDisplayedPixelBuffer (rate 0, before play, media 0.0000) = ... '&8v0' IOSurfaceID=46 ; transfer to 420v=0 ; luma FNV-1a=5f20bdd245401a39
copyDisplayedPixelBuffer (while rate=1, media 0.2506) = ... IOSurfaceID=375 ; ... luma FNV-1a=3455fa3af8e11b75
copyDisplayedPixelBuffer (while rate=1, media 0.5020) = ... IOSurfaceID=131 ; ... luma FNV-1a=1e07427cedefbc61
copyDisplayedPixelBuffer (rate 0, after pause, media 1.2575) = ... IOSurfaceID=375 ; ... luma FNV-1a=18643823b9ca830e
copyDisplayedPixelBuffer (rate 0, 0.3 s later, media 1.2575) = ... IOSurfaceID=375 ; ... luma FNV-1a=18643823b9ca830e
```
[V-run] The layer took the 60 samples in decode order with PTS and DTS, reported 60 frames, 0 dropped, 0 decode failures
(`p9`), and the displayed content changes at every sample point while playing and is stable when paused. This also settles
two things `p9` could not: the system-decoded path does update `copyDisplayedPixelBuffer` during playback (in `p9` the
pointer printed before play and at rate 1 was the same, a recycled pool buffer), and an `'&8v0'` buffer converts to `'420v'`
with one `VTPixelTransferSessionTransferImage` call (status 0). That the frames were shown in the right order was not
checked.

### D. Unsupported claims (tagged as verified, evidence does not reach)

- **D1. "reading them needs no lock" [V-run] (6.1).** No probe measures this. The timestamp fields arrive as callback
  arguments. The latency properties were read with `AudioObjectGetPropertyData` on the main thread, never in the callback;
  whether that call is safe on the IO thread was not tested. Read them off the IO thread and cache them. [I]
- **D2. "Buffer frame size is a device-global property ... that other applications share" (Implication 12).** No probe
  changed or compared buffer sizes across clients and no header is cited. [I]
- **D3. "Queue depths the guest will see: about 5-7 decoded video frames, more than 2 s of compressed video, about 1 s of
  PCM" (Implication 14).** One resolution (320x240), one clip of 60 samples that never filled the compressed queue, one
  PCM format. These are observations of one configuration, not limits a guest can rely on.
- **D4. "the same object `CMAudioDeviceClockCreate(NULL, NULL, ...)` makes" (7.3).** The description string shows the same
  kind of clock (`AudioDeviceClock`, `trackDefaultDevice=true`); no pointer or `CFEqual` comparison was made.
- **D5. "an ASBD built from the sample entry fails every packet" (2.2, Implication 3).** Only the first fill call was
  observed to fail; the decode loop stops there.
- **D6. "`kAudioConverterEncodeBitRate` (any value in CBR mode ...)" (3.1).** One off-list value (100001) was tried.
- **D7. "Frame durations 2.5, 5, 10, 20, 40 and 60 ms are accepted" for Opus (3.2), and AAC input formats (3.1).** `p10`
  creates converters and reads the format back; nothing was encoded at those sizes or from those input formats.
- **D8. "FLAC is lossless through the round trip (correlation 1.000)" (2.4).** A normalized correlation printed to three
  decimals over a 16384-frame window is not a bit-exactness test, and the input was float quantized to 24 bits. Lossless is
  the codec's definition [I]; the probe shows "no measurable loss".
- **D9. "f32 planar, s16 and s32 all work" (2.7).** `p2` does not check s32 content (section A). This pass did:
  `$VOUT/x1_audio_extra` D prints `max |s32/2^31 - clamp(f32)| = 2.328e-10 ; max |s16/2^15 - clamp(f32)| = 1.526e-05`. [V-run]
  The claim is now supported.
- **D10. "The size field is checked" for the `dfLa` cookie (2.4).** One wrong value (0) was tried.
- **D11. Implication 8 is labelled "CONFIRMS apple.md 18".** apple.md item 18 is about video encoders (H.264 and HEVC
  only). Audio encode is not in it; the item extends apple.md section 4.
- **D12. Generalization of the 259 ms start delay (7.3, Implication 14).** See C10 below.

**C10 (qualification, not a refutation). The audio start delay is a first-start cost and is not specific to Bluetooth.**
`$VOUT/x2_present_extra audio default|builtin` (muted, volume 0, digital silence; three play/pause cycles each; the second
uses `audioOutputDeviceUniqueID` = the built-in device, whose UID is never printed):
```
audio renderer on the DEFAULT device ...
trial 0: setRate:1 returned after 6.9 ms ; timebase first observed moving 249.0 ms after the call ; ... clock is AudioDeviceClock (deviceID=92)
trial 1: setRate:1 returned after 0.6 ms ; timebase first observed moving 6.3 ms after the call ; ...
audio renderer on the BUILT-IN (audioOutputDeviceUniqueID set) device ...
trial 0: setRate:1 returned after 6.8 ms ; timebase first observed moving 116.2 ms after the call ; ... clock is AudioDeviceClock (deviceID=71)
trial 1: setRate:1 returned after 0.6 ms ; timebase first observed moving 5.8 ms after the call ; ...
```
[V-run] First start: 249-289 ms on the Bluetooth headset (four samples across probes), 116-118 ms on the built-in speakers
(two samples). A resume 0.4 s after a pause: about 6 ms on both. The design conclusion (report the start as an event)
holds and is stronger: the delay varies by a factor of 40 with device state.

### E. Things the report missed that change the design

- **The Opus decoder ignores everything in `OpusHead` except its magic and length.** `$VOUT/x1_audio_extra` C and
  `$VOUT/x1b_opus_head`: a header with channel count 1 (stream and ASBD stereo), version byte 2, input rate 44100,
  pre-skip 32767 or a non-zero output gain is accepted and gives the same 192840 / 288840 frames at lag 192;
  `rms(ch0)` is 0.15303 with gain 0, +6 dB and -12 dB alike. 19 arbitrary bytes, an 18-byte truncation and a wrong magic
  are rejected (`'!dat'`). A well-formed mapping-family-1 header (23 bytes for 2 channels, 27 for 6) is accepted. [V-run]
  So Implication 2's "Opus: pass `OpusHead` as is" is not enough: the host must apply the **output gain** itself as well as
  the pre-skip, and must validate version and channel count itself. RFC 7845 makes the gain mandatory for players. [I]
- **`AudioConverterReset` and the Opus default trim.** `$VOUT/x4_reset_prime`: `PrimeInfo` can be changed on a decoder that
  has already run, and the new value applies after `AudioConverterReset` in either order (set then reset, reset then set):
  `pass 2 (Reset=ok, then set lead=0: ok): dropped 0`, `pass 3 (set lead=500: ok, then Reset=ok): dropped 500`. This
  confirms the action Implication 5 prescribes, which the report had not run. The untouched Opus decoder drops 120 frames
  on its first pass only: `PrimeInfo never touched, pass 1: dropped 120 ; Reset`, `pass 2: dropped 0`. [V-run]
- **`CMSyncGetRelativeRate(audioClock, hostClock)` is nominal / actual, not actual / nominal.** `p8`: `actual 47999.910 Hz`
  with relative rate `1.000001870`; `actual 48000.019 Hz` with `0.999999602`. It tracks `mRateScalar` (`p7`:
  `mRateScalar=1.000002131` with `ActualSampleRate=47999.8977`). [V-run] A host that multiplies by the wrong one doubles
  the drift instead of removing it.
- **In the 27.0 SDK the Swift deprecation also covers `AVSampleBufferRenderSynchronizer.addRenderer`** ("Get an
  AVQueuedSampleBufferRenderingReceiver ... add it to the synchronizer with addReceiver(_:)", compiler diagnostic when
  building `x3`). [V-run] Implication 16 stands and is wider than stated.

### F. Header audit

61 [V-hdr] citations were opened at the cited lines, including every one the Implications rely on. 59 say what the report
says: `AudioConverter.h` 121-125, 193-197, 372-428, 455, 496-515, 530-553, 640-642, 773-804, 873-894, 896-940;
`AudioFormat.h` 157-165; `AudioCodec.h` 516-519, 577-638, 630-632, 976, 979; `CoreAudioBaseTypes.h` 856-857, 1287, 1290,
1356; `AudioHardwareBase.h` 688-693, 704-706, 1094-1098; `AudioHardware.h` 777-780, 921-925; `man clock_gettime`;
`wasmer-wasix-0.704.2 .../unix/mod.rs` 36-59; `CMSync.h` 143-178, 676-697, 880-946, 925-932; `CMAudioClock.h` 22-38;
`CMAudioDeviceClock.h` 26-51; `AVSampleBufferVideoRenderer.h` 19-52, 54-57, 63-70, 125-197, 216-221, 226-250;
`AVSampleBufferDisplayLayer.h` 107-109, 192, 221-237, 241-246; `AVSampleBufferRenderSynchronizer.h` 30-37, 65-94;
`AVQueuedSampleBufferRendering.h` 26-41, 76-100; `AVSampleBufferAudioRenderer.h` 58-69, 71-86, 190-212;
`CVPixelBuffer.h` 155; AVKit PiP 108-125; `AVRoutePickerView.h` 78, 96; `CAMetalLayer.h` 124-137; `CALayer.h` 39-57,
461-470; and the three WebKit ranges. Two fail: the FairPlay citation (C6) and the "no video target" grep (C4, true of
the two directories searched, false as a statement about the public SDK). Two are read too narrowly: `AudioCodec.h`
577-638 contains the base-layer sentence that answers C1, and `AVSampleBufferRenderSynchronizer.h` 65-94 contains the
sentence that contradicts the wording in C7.

### G. The Implications, one by one

| # | Verdict | Note |
|---|---|---|
| 1 | Solid | reproduced; unsandboxed process only (the components carry `flags=0x2`, sandbox-safe, but no sandboxed run was made) |
| 2 | Solid, incomplete | add: Opus output gain and header validation are the host's job (E); `FormatInfo` can return `noErr` with zeros (C8) |
| 3 | Solid | "every packet" is "the first call" (D5) |
| 4 | Solid | add the unit rule for HE-AAC (C1); apple.md's 2112 for AAC-LC is confirmed by the measurement, what changes is who trims |
| 5 | Half | the reset rule is confirmed (E); "decoders hold nothing back" is false for HE-AAC and with rate conversion (C2) |
| 6 | Overreaches | true for AAC-LC / Opus / FLAC / ALAC at the stream rate with no trim; not in general (C2) |
| 7 | Half | formats, rate conversion, layout pinning: solid. The mixing claim is decode-path only (C3) |
| 8 | Solid | mislabelled as confirming apple.md 18 (D11); frame sizes are creation-only (D7) |
| 9 | Refuted | documented unit, not an error (C1) |
| 10 | Solid | one buffer size; latency constants are the drivers' |
| 11 | Solid | add the `clock_offset` term (C5); 0.705.0 confirmed |
| 12 | Mostly solid | "device-global" is unsupported (D2) |
| 13 | Half | layer-in-window finding and off-screen presentation: solid. "No layerless renderer" refuted (C4). FairPlay mechanism wrong (C6). `'&8v0'` is convertible (C9) |
| 14 | Mostly solid | start delay is a first-start cost on any device (C10); queue depths are one configuration (D3); state whether time is `currentTime` or the timebase (C7) |
| 15 | Half | the CoreMedia mapping is solid; the argument from timer lateness is not (B1). Add the direction of the relative rate (E) |
| 16 | Solid | wider than stated (E) |

### H. Still untested after this pass

Decode of AC-3, E-AC-3, Vorbis, xHE-AAC, MP1/MP2, AMR and real multistream Opus; MP3 delay; `mHostTime` at a buffer size
other than 512; whether buffer frame size is shared between clients; whether `RealityRenderer` can draw a
`VideoMaterial(videoRenderer:)` into a texture; whether the layer shows reordered H.264 frames in presentation order;
the audible instant; everything on any other OS version or chip.
