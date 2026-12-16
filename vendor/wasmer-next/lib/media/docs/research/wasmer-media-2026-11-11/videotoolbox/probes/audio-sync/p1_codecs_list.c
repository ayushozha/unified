// p1_codecs_list.c - which audio decoders/encoders does an unentitled process see,
// with NO AudioComponentRegister call? Lists AudioFormat decode/encode format IDs, the
// registered 'adec'/'aenc' AudioComponents, and tries AudioConverterNew for each codec
// of interest in both directions.
#include <AudioToolbox/AudioToolbox.h>
#include <stdio.h>

static const char *fcc(UInt32 v, char *b) {
    b[0] = (char)(v >> 24); b[1] = (char)(v >> 16); b[2] = (char)(v >> 8); b[3] = (char)v; b[4] = 0;
    for (int i = 0; i < 4; i++) if (b[i] < 32 || b[i] > 126) { snprintf(b, 16, "0x%08x", (unsigned)v); break; }
    return b;
}

static void list_ids(AudioFormatPropertyID prop, const char *label) {
    UInt32 size = 0; OSStatus st = AudioFormatGetPropertyInfo(prop, 0, NULL, &size);
    UInt32 ids[256]; if (size > sizeof ids) size = sizeof ids;
    st = AudioFormatGetProperty(prop, 0, NULL, &size, ids);
    printf("%s (status %d, %u ids):", label, (int)st, (unsigned)(size / 4));
    char b[16];
    for (UInt32 i = 0; i < size / 4; i++) printf(" '%s'", fcc(ids[i], b));
    printf("\n");
}

static void list_components(OSType type, const char *label) {
    AudioComponentDescription d = {type, 0, 0, 0, 0};
    AudioComponent c = NULL; int n = 0;
    printf("%s components:\n", label);
    while ((c = AudioComponentFindNext(c, &d))) {
        AudioComponentDescription cd; AudioComponentGetDescription(c, &cd);
        CFStringRef name = NULL; AudioComponentCopyName(c, &name);
        char nm[256] = "?"; if (name) { CFStringGetCString(name, nm, sizeof nm, kCFStringEncodingUTF8); CFRelease(name); }
        char a[16], m[16];
        printf("  sub='%s' manu='%s' flags=0x%x  %s\n", fcc(cd.componentSubType, a), fcc(cd.componentManufacturer, m), (unsigned)cd.componentFlags, nm);
        n++;
    }
    printf("  total %d\n", n);
}

static void try_pair(UInt32 fmt, Float64 rate, UInt32 ch, UInt32 fpp) {
    AudioStreamBasicDescription c = {0}, p = {0};
    c.mFormatID = fmt; c.mSampleRate = rate; c.mChannelsPerFrame = ch; c.mFramesPerPacket = fpp;
    p.mFormatID = kAudioFormatLinearPCM; p.mSampleRate = rate; p.mChannelsPerFrame = ch;
    p.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked; p.mBitsPerChannel = 32;
    p.mBytesPerFrame = 4 * ch; p.mBytesPerPacket = 4 * ch; p.mFramesPerPacket = 1;
    AudioConverterRef dec = NULL, enc = NULL;
    OSStatus ds = AudioConverterNew(&c, &p, &dec);
    AudioStreamBasicDescription c2 = c; c2.mFramesPerPacket = 0;
    OSStatus es = AudioConverterNew(&p, &c2, &enc);
    char b[16], e1[16], e2[16];
    printf("  '%s' %.0f Hz %uch: decode AudioConverterNew=%d(%s)  encode AudioConverterNew=%d(%s)",
           fcc(fmt, b), rate, (unsigned)ch, (int)ds, ds ? fcc((UInt32)ds, e1) : "ok", (int)es, es ? fcc((UInt32)es, e2) : "ok");
    if (enc) { AudioStreamBasicDescription o; UInt32 sz = sizeof o;
        if (!AudioConverterGetProperty(enc, kAudioConverterCurrentOutputStreamDescription, &sz, &o))
            printf("  enc out: fpp=%u rate=%.0f flags=0x%x", (unsigned)o.mFramesPerPacket, o.mSampleRate, (unsigned)o.mFormatFlags); }
    printf("\n");
    if (dec) AudioConverterDispose(dec);
    if (enc) AudioConverterDispose(enc);
}

int main(void) {
    list_ids(kAudioFormatProperty_DecodeFormatIDs, "DecodeFormatIDs");
    list_ids(kAudioFormatProperty_EncodeFormatIDs, "EncodeFormatIDs");
    list_components(kAudioDecoderComponentType, "'adec'");
    list_components(kAudioEncoderComponentType, "'aenc'");
    printf("AudioConverterNew without any registration:\n");
    try_pair(kAudioFormatMPEG4AAC, 48000, 2, 1024);
    try_pair(kAudioFormatMPEG4AAC_HE, 48000, 2, 2048);
    try_pair(kAudioFormatMPEG4AAC_HE_V2, 48000, 2, 2048);
    try_pair(kAudioFormatMPEG4AAC_LD, 48000, 2, 512);
    try_pair(kAudioFormatMPEG4AAC_ELD, 48000, 2, 512);
    try_pair(kAudioFormatMPEGD_USAC, 48000, 2, 1024);
    try_pair(kAudioFormatOpus, 48000, 2, 960);
    try_pair(kAudioFormatFLAC, 48000, 2, 4096);
    try_pair(kAudioFormatMPEGLayer3, 48000, 2, 1152);
    try_pair(kAudioFormatMPEGLayer2, 48000, 2, 1152);
    try_pair(kAudioFormatAppleLossless, 48000, 2, 4096);
    try_pair(kAudioFormatAC3, 48000, 2, 1536);
    try_pair(kAudioFormatEnhancedAC3, 48000, 2, 1536);
    try_pair('vorb', 48000, 2, 0);
    try_pair(kAudioFormatULaw, 8000, 1, 1);
    try_pair(kAudioFormatALaw, 8000, 1, 1);
    try_pair(kAudioFormatAMR, 8000, 1, 160);
    try_pair(kAudioFormatiLBC, 8000, 1, 240);
    try_pair(kAudioFormatAPAC, 48000, 2, 0);
    try_pair(kAudioFormatOpus, 48000, 6, 960);
    try_pair(kAudioFormatMPEG4AAC, 48000, 6, 1024);
    try_pair(kAudioFormatMPEG4AAC, 48000, 8, 1024);
    return 0;
}
