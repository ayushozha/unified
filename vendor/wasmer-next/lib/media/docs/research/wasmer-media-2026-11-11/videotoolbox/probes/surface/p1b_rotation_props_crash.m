// p1b_rotation_props_crash: isolates one call.
// On macOS 27.0 (26A428, Apple M5 Max) VTSessionCopySupportedPropertyDictionary on a VTPixelRotationSession
// aborts the process (SIGABRT, __stack_chk_fail in VTPixelRotationSessionCopySupportedPropertyDictionary).
// Expected output if the bug is present: the "create" line, then exit status 134.
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
int main(void) {
    VTPixelRotationSessionRef pr = NULL;
    OSStatus st = VTPixelRotationSessionCreate(NULL, &pr);
    fprintf(stderr, "create %d %p\n", (int)st, pr);
    CFDictionaryRef d = NULL;
    st = VTSessionCopySupportedPropertyDictionary(pr, &d);
    fprintf(stderr, "copy supported %d %p (no crash)\n", (int)st, d);
    if (d) CFShow(d);
    return 0;
}
