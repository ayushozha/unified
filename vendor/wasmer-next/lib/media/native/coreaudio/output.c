#include "output.h"

#include <CoreAudio/CoreAudio.h>
#include <CoreAudio/HostTime.h>
#include <math.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

#define HISTORY 512u
#define MAX_FRAMES 262144u
#define NS_PER_SECOND UINT64_C(1000000000)

typedef struct {
    _Atomic uint64_t start, end, before, after;
} RenderBlock;

struct WMediaCoreAudio {
    AudioUnit unit;
    AudioDeviceID device;
    uint32_t sample_rate, device_rate, channels, capacity, threshold, device_generation;
    bool latency_unknown, running;
    uint64_t last_device_check_ns;
    _Atomic bool running_rt, timestamp_estimated, writable_armed;
    bool starving;
    _Atomic float gain;
    _Atomic uint64_t latency_ns, read, write, claim;
    _Atomic uint64_t rendered, underrun_frames, writable_generation, history_count, sequence;
    _Atomic uint32_t underrun_count;
    uint64_t played;
    RenderBlock history[HISTORY];
    float samples[];
};

static OSStatus property(AudioObjectID object, AudioObjectPropertySelector selector,
    AudioObjectPropertyScope scope, void *value, UInt32 size)
{
    const AudioObjectPropertyAddress address = { selector, scope, kAudioObjectPropertyElementMain };
    return AudioObjectGetPropertyData(object, &address, 0, NULL, &size, value);
}

uint32_t wmedia_coreaudio_default_sample_rate(void)
{
    AudioDeviceID device = kAudioObjectUnknown;
    Float64 rate = 0;
    if (property(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal, &device, sizeof(device)) || device == kAudioObjectUnknown ||
        property(device, kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal, &rate, sizeof(rate)) ||
        !isfinite(rate) || rate < 8000 || rate > 192000)
        return 0;
    return (uint32_t)llround(rate);
}

static void read_device(WMediaCoreAudio *sink, bool force)
{
    const uint64_t now = AudioConvertHostTimeToNanos(AudioGetCurrentHostTime());
    if (!force && now - sink->last_device_check_ns < NS_PER_SECOND / 4)
        return;
    sink->last_device_check_ns = now;
    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    AudioUnitGetProperty(sink->unit, kAudioOutputUnitProperty_CurrentDevice,
        kAudioUnitScope_Global, 0, &device, &size);
    Float64 rate = 0;
    UInt32 latency = 0, stream_latency = 0;
    const AudioObjectPropertyScope scope = kAudioDevicePropertyScopeOutput;
    const bool latency_unknown =
        property(device, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, &rate, sizeof(rate)) ||
        property(device, kAudioDevicePropertyLatency, scope, &latency, sizeof(latency)) ||
        !isfinite(rate) || rate <= 0;

    const AudioObjectPropertyAddress address = { kAudioDevicePropertyStreams, scope, kAudioObjectPropertyElementMain };
    UInt32 stream_bytes = 0;
    if (!AudioObjectGetPropertyDataSize(device, &address, 0, NULL, &stream_bytes) &&
        stream_bytes && stream_bytes <= 1024) {
        AudioStreamID streams[256];
        if (!AudioObjectGetPropertyData(device, &address, 0, NULL, &stream_bytes, streams)) {
            for (size_t i = 0; i < stream_bytes / sizeof(*streams); i++) {
                UInt32 value;
                if (!property(streams[i], kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal, &value, sizeof(value))
                    && value > stream_latency)
                    stream_latency = value;
            }
        }
    }

    const uint32_t device_rate = isfinite(rate) && rate > 0 && rate < UINT32_MAX ? (uint32_t)llround(rate) : 0;
    const uint64_t delay = device_rate ? ((uint64_t)latency + stream_latency) * NS_PER_SECOND / device_rate : 0;
    if (!sink->device_generation || device != sink->device || device_rate != sink->device_rate ||
        latency_unknown != sink->latency_unknown || delay != atomic_load(&sink->latency_ns)) {
        sink->device_generation++;
        sink->device = device;
        sink->device_rate = device_rate;
        sink->latency_unknown = latency_unknown;
        atomic_store(&sink->latency_ns, delay);
    }
}

static OSStatus render(void *context, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *timestamp,
    UInt32 bus, UInt32 frames, AudioBufferList *buffers)
{
    (void)bus;
    WMediaCoreAudio *sink = context;
    for (UInt32 i = 0; i < buffers->mNumberBuffers; i++)
        if (buffers->mBuffers[i].mData)
            memset(buffers->mBuffers[i].mData, 0, buffers->mBuffers[i].mDataByteSize);

    if (!atomic_load(&sink->running_rt) || buffers->mNumberBuffers != 1 || !buffers->mBuffers[0].mData ||
        buffers->mBuffers[0].mDataByteSize / (sizeof(float) * sink->channels) < frames) {
        *flags |= kAudioUnitRenderAction_OutputIsSilence;
        return noErr;
    }

    uint64_t read = atomic_load(&sink->claim);
    uint32_t consumed = 0;
    for (int attempt = 0; attempt < 2; attempt++) {
        const uint64_t write = atomic_load(&sink->write);
        const uint32_t available = write - read < frames ? (uint32_t)(write - read) : frames;
        if (atomic_compare_exchange_strong(&sink->claim, &read, read + available)) {
            consumed = available;
            break;
        }
    }
    const uint32_t missing = frames - consumed;
    const float gain = atomic_load(&sink->gain);
    float *out = buffers->mBuffers[0].mData;

    for (uint32_t i = 0; i < consumed; i++) {
        const size_t offset = (size_t)((read + i) % sink->capacity) * sink->channels;
        for (uint32_t channel = 0; channel < sink->channels; channel++)
            out[(size_t)i * sink->channels + channel] = sink->samples[offset + channel] * gain;
    }
    if (!consumed || gain == 0)
        *flags |= kAudioUnitRenderAction_OutputIsSilence;

    atomic_fetch_add(&sink->sequence, 1);
    if (consumed) {
        const bool valid = timestamp->mFlags & kAudioTimeStampHostTimeValid;
        const uint64_t now = AudioConvertHostTimeToNanos(valid ? timestamp->mHostTime : AudioGetCurrentHostTime());
        const uint64_t start = now + atomic_load(&sink->latency_ns);
        const uint64_t index = atomic_load(&sink->history_count);
        const uint64_t before = atomic_load(&sink->rendered);
        RenderBlock *entry = &sink->history[index % HISTORY];
        atomic_store(&entry->start, start);
        atomic_store(&entry->end, start + consumed * NS_PER_SECOND / sink->sample_rate);
        atomic_store(&entry->before, before);
        atomic_store(&entry->after, before + consumed);
        atomic_store(&sink->rendered, before + consumed);
        atomic_store(&sink->history_count, index + 1);
        atomic_store(&sink->timestamp_estimated, !valid);
    }
    if (missing) {
        atomic_fetch_add(&sink->underrun_frames, missing);
        if (!sink->starving)
            atomic_fetch_add(&sink->underrun_count, 1);
    }
    sink->starving = missing > 0;
    atomic_store(&sink->read, read + consumed);
    atomic_fetch_add(&sink->sequence, 1);

    if (sink->capacity - (atomic_load(&sink->write) - read - consumed) >= sink->threshold &&
        atomic_exchange(&sink->writable_armed, false))
        atomic_fetch_add(&sink->writable_generation, 1);
    return noErr;
}

OSStatus wmedia_coreaudio_open(const WMediaCoreAudioConfig *config, WMediaCoreAudio **result)
{
    if (!config || !result || config->channels < 1 || config->channels > 2 ||
        (config->sample_rate && (config->sample_rate < 8000 || config->sample_rate > 192000)))
        return kAudio_ParamError;
    *result = NULL;
    const AudioComponentDescription description = {
        .componentType = kAudioUnitType_Output,
        .componentSubType = kAudioUnitSubType_DefaultOutput,
        .componentManufacturer = kAudioUnitManufacturer_Apple,
    };
    AudioComponent component = AudioComponentFindNext(NULL, &description);
    if (!component)
        return kAudioHardwareUnsupportedOperationError;
    AudioUnit unit;
    OSStatus status = AudioComponentInstanceNew(component, &unit);
    if (status)
        return status;

    AudioStreamBasicDescription device_format = {0};
    UInt32 size = sizeof(device_format);
    status = AudioUnitGetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 0, &device_format, &size);
    if (status || !isfinite(device_format.mSampleRate) || device_format.mSampleRate < 8000 || device_format.mSampleRate > 192000) {
        AudioComponentInstanceDispose(unit);
        return status ? status : kAudioHardwareUnsupportedOperationError;
    }

    const uint32_t rate = config->sample_rate ? config->sample_rate : (uint32_t)llround(device_format.mSampleRate);
    uint32_t capacity = config->capacity ? config->capacity : rate / 2;
    if (capacity > MAX_FRAMES)
        capacity = MAX_FRAMES;
    if (capacity < 256)
        capacity = 256;
    WMediaCoreAudio *sink = calloc(1, sizeof(*sink) + (size_t)capacity * config->channels * sizeof(float));
    if (!sink) {
        AudioComponentInstanceDispose(unit);
        return kAudio_MemFullError;
    }
    sink->unit = unit;
    sink->sample_rate = rate;
    sink->channels = config->channels;
    sink->capacity = capacity;
    sink->threshold = config->writable_threshold ? config->writable_threshold : capacity / 2;
    if (sink->threshold > capacity)
        sink->threshold = capacity;
    atomic_init(&sink->gain, 1.0f);
    atomic_init(&sink->running_rt, false);
    atomic_init(&sink->timestamp_estimated, true);
    atomic_init(&sink->writable_armed, false);
    atomic_init(&sink->latency_ns, 0);
    atomic_init(&sink->read, 0);
    atomic_init(&sink->write, 0);
    atomic_init(&sink->claim, 0);
    atomic_init(&sink->rendered, 0);
    atomic_init(&sink->underrun_frames, 0);
    atomic_init(&sink->writable_generation, 0);
    atomic_init(&sink->history_count, 0);
    atomic_init(&sink->sequence, 0);
    atomic_init(&sink->underrun_count, 0);
    for (size_t index = 0; index < HISTORY; index++) {
        atomic_init(&sink->history[index].start, 0);
        atomic_init(&sink->history[index].end, 0);
        atomic_init(&sink->history[index].before, 0);
        atomic_init(&sink->history[index].after, 0);
    }

    const uint32_t frame_size = sizeof(float) * sink->channels;
    const AudioStreamBasicDescription format = {
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked | kAudioFormatFlagsNativeEndian,
        .mBytesPerPacket = frame_size,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = frame_size,
        .mChannelsPerFrame = sink->channels,
        .mBitsPerChannel = 32,
    };
    const AURenderCallbackStruct callback = { render, sink };
    status = AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &format, sizeof(format));
    if (!status)
        status = AudioUnitSetProperty(unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &callback, sizeof(callback));
    if (!status)
        status = AudioUnitInitialize(unit);
    if (status) {
        AudioComponentInstanceDispose(unit);
        free(sink);
        return status;
    }

    read_device(sink, true);
    *result = sink;
    return noErr;
}

OSStatus wmedia_coreaudio_start(WMediaCoreAudio *sink)
{
    if (sink->running)
        return noErr;
    read_device(sink, true);
    atomic_store(&sink->running_rt, true);
    const OSStatus status = AudioOutputUnitStart(sink->unit);
    sink->running = status == noErr;
    if (status)
        atomic_store(&sink->running_rt, false);
    return status;
}

OSStatus wmedia_coreaudio_pause(WMediaCoreAudio *sink)
{
    if (!sink->running)
        return noErr;
    atomic_store(&sink->running_rt, false);
    const OSStatus status = AudioOutputUnitStop(sink->unit);
    if (!status)
        sink->running = false;
    else
        atomic_store(&sink->running_rt, true);
    return status;
}

OSStatus wmedia_coreaudio_close(WMediaCoreAudio *sink)
{
    if (!sink)
        return noErr;
    atomic_store(&sink->running_rt, false);
    if (AudioOutputUnitStop(sink->unit) == noErr)
        sink->running = false;
    AudioUnitUninitialize(sink->unit);
    const OSStatus status = AudioComponentInstanceDispose(sink->unit);
    if (!status)
        free(sink);
    return status;
}

size_t wmedia_coreaudio_write(WMediaCoreAudio *sink, const float *samples, size_t frames)
{
    if (!frames || !samples)
        return 0;
    const uint64_t write = atomic_load(&sink->write);
    const size_t available = sink->capacity - (write - atomic_load(&sink->read));
    if (frames > available)
        frames = available;
    const size_t channels = sink->channels;
    const size_t start = (size_t)(write % sink->capacity);
    const size_t contiguous = frames < sink->capacity - start ? frames : sink->capacity - start;
    memcpy(sink->samples + start * channels, samples, contiguous * channels * sizeof(float));
    if (frames > contiguous)
        memcpy(sink->samples, samples + contiguous * channels, (frames - contiguous) * channels * sizeof(float));
    if (available - frames < sink->threshold)
        atomic_store(&sink->writable_armed, true);
    atomic_store(&sink->write, write + frames);
    if (sink->running && sink->capacity - (write + frames - atomic_load(&sink->read)) >= sink->threshold &&
        atomic_exchange(&sink->writable_armed, false))
        atomic_fetch_add(&sink->writable_generation, 1);
    return frames;
}

size_t wmedia_coreaudio_discard(WMediaCoreAudio *sink)
{
    const uint64_t write = atomic_load(&sink->write);
    const uint64_t prior = atomic_exchange(&sink->claim, write);
    if (!sink->running)
        atomic_store(&sink->read, write);
    return (size_t)(write - prior);
}

bool wmedia_coreaudio_volume(WMediaCoreAudio *sink, float gain)
{
    if (!isfinite(gain) || gain < 0 || gain > 1)
        return false;
    atomic_store(&sink->gain, gain);
    return true;
}

void wmedia_coreaudio_position(WMediaCoreAudio *sink, WMediaCoreAudioPosition *position)
{
    read_device(sink, false);
    const uint64_t now = AudioConvertHostTimeToNanos(AudioGetCurrentHostTime());
    bool estimated = true;
    for (int retry = 0; retry < 8; retry++) {
        const uint64_t sequence = atomic_load(&sink->sequence);
        if (sequence & 1)
            continue;
        const uint64_t count = atomic_load(&sink->history_count);
        const uint64_t oldest = count > HISTORY ? count - HISTORY : 0;
        uint64_t heard = 0;
        for (uint64_t index = count; index > oldest; index--) {
            const RenderBlock *entry = &sink->history[(index - 1) % HISTORY];
            const uint64_t start = atomic_load(&entry->start);
            const uint64_t end = atomic_load(&entry->end);
            if (now >= end) {
                heard = atomic_load(&entry->after);
                break;
            }
            if (now >= start) {
                heard = atomic_load(&entry->before) + (now - start) * sink->sample_rate / NS_PER_SECOND;
                break;
            }
        }
        if (atomic_load(&sink->sequence) == sequence) {
            if (heard > sink->played)
                sink->played = heard;
            estimated = atomic_load(&sink->timestamp_estimated);
            break;
        }
    }
    const uint64_t write = atomic_load(&sink->write);
    *position = (WMediaCoreAudioPosition) {
        .written = write,
        .played = sink->played,
        .host_ns = now,
        .output_latency_ns = atomic_load(&sink->latency_ns),
        .underrun_frames = atomic_load(&sink->underrun_frames),
        .writable_generation = atomic_load(&sink->writable_generation),
        .underrun_count = atomic_load(&sink->underrun_count),
        .sample_rate = sink->sample_rate,
        .device_rate = sink->device_rate,
        .capacity = sink->capacity,
        /* Claimed frames are already owned by the callback or were discarded. */
        .queued = (uint32_t)(write - atomic_load(&sink->claim)),
        .device_generation = sink->device_generation,
        .running = sink->running,
        .estimated = estimated || sink->latency_unknown,
        .latency_unknown = sink->latency_unknown,
    };
}
