#define _POSIX_C_SOURCE 200809L
#include "output.h"

#include <assert.h>
#include <stdio.h>
#include <time.h>

int main(void)
{
    const WMediaCoreAudioConfig config = {
        .sample_rate = 44100, .channels = 2, .capacity = 4096, .writable_threshold = 1024,
    };
    WMediaCoreAudio *sink;
    OSStatus result = wmedia_coreaudio_open(&config, &sink);
    if (result) {
        fprintf(stderr, "Opening CoreAudio failed with status %d\n", (int)result);
        return 1;
    }

    const float samples[4096 * 2] = {0};
    assert(wmedia_coreaudio_write(sink, samples, 4096) == 4096);
    assert(wmedia_coreaudio_write(sink, samples, 1) == 0);
    WMediaCoreAudioPosition position;
    wmedia_coreaudio_position(sink, &position);
    assert(!position.running && position.written == 4096 && position.queued == 4096 && !position.played);
    assert(wmedia_coreaudio_discard(sink) == 4096);
    assert(wmedia_coreaudio_discard(sink) == 0);
    assert(wmedia_coreaudio_write(sink, samples, 4096) == 4096);
    assert(wmedia_coreaudio_volume(sink, 0));
    assert(wmedia_coreaudio_start(sink) == noErr);

    const struct timespec tick = { .tv_nsec = 10000000 };
    for (int attempt = 0; attempt < 200; attempt++) {
        nanosleep(&tick, NULL);
        wmedia_coreaudio_position(sink, &position);
        if (position.played == 4096 && position.underrun_frames)
            break;
    }
    assert(position.running && position.written == 8192 && position.played == 4096 && !position.queued);
    assert(position.sample_rate == 44100 && position.device_rate && position.device_generation);
    assert(position.writable_generation && position.underrun_frames && position.underrun_count);
    assert(wmedia_coreaudio_pause(sink) == noErr);
    wmedia_coreaudio_position(sink, &position);
    assert(!position.running && position.played == 4096);
    printf("CoreAudio at %u Hz, client %u Hz, silent PCM position and underrun passed\n", position.device_rate, position.sample_rate);
    assert(wmedia_coreaudio_close(sink) == noErr);
}
