#ifndef WASMER_MEDIA_COREAUDIO_OUTPUT_H
#define WASMER_MEDIA_COREAUDIO_OUTPUT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <AudioToolbox/AudioToolbox.h>

typedef struct WMediaCoreAudio WMediaCoreAudio;

typedef struct {
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t capacity;
    uint32_t writable_threshold;
} WMediaCoreAudioConfig;

typedef struct {
    uint64_t written;
    uint64_t played;
    uint64_t host_ns;
    uint64_t output_latency_ns;
    uint64_t underrun_frames;
    uint64_t writable_generation;
    uint32_t underrun_count;
    uint32_t sample_rate;
    uint32_t device_rate;
    uint32_t capacity;
    uint32_t queued;
    uint32_t device_generation;
    bool running;
    bool estimated;
    bool latency_unknown;
} WMediaCoreAudioPosition;

/* Calls must be serialized by the caller. Open, start, pause and close run on
 * an embedder worker. CoreAudio's render thread uses only preallocated state. */
uint32_t wmedia_coreaudio_default_sample_rate(void);
OSStatus wmedia_coreaudio_open(const WMediaCoreAudioConfig *, WMediaCoreAudio **);
OSStatus wmedia_coreaudio_start(WMediaCoreAudio *);
OSStatus wmedia_coreaudio_pause(WMediaCoreAudio *);
OSStatus wmedia_coreaudio_close(WMediaCoreAudio *);
size_t wmedia_coreaudio_write(WMediaCoreAudio *, const float *, size_t frames);
/* Discard frames still in the queue. A callback may already own part of it. */
size_t wmedia_coreaudio_discard(WMediaCoreAudio *);
bool wmedia_coreaudio_volume(WMediaCoreAudio *, float);
void wmedia_coreaudio_position(WMediaCoreAudio *, WMediaCoreAudioPosition *);

#endif
