// p1c_hdr_encode_tags: what happens when an HEVC Main10 session is told the stream is BT.2020 HLG but the
// source pixel buffers carry no colour attachments?
//   variant 0: Main10, no colour properties            variant 1: + HLG/2020 session properties, untagged frames
//   variant 2: + the same tags on every source buffer  variant 3: untagged frames, HDRMetadataInsertionMode = None
#import "vt_common.h"
int main(void) { @autoreleasepool {
    for (int variant = 0; variant < 4; variant++) {
        EncOut o; memset(&o, 0, sizeof o); pthread_mutex_init(&o.mu, NULL);
        VTCompressionSessionRef s = NULL;
        OSStatus st = VTCompressionSessionCreate(NULL, 1280, 720, kCMVideoCodecType_HEVC, NULL, NULL, NULL, enc_cb, &o, &s);
        printf("variant %d create %d\n", variant, (int)st);
        printf(" set profile main10 %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_HEVC_Main10_AutoLevel));
        if (variant >= 1) {
            printf(" set prim %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_2020));
            printf(" set tf %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_2100_HLG));
            printf(" set mtx %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_2020));
        }
        if (variant == 3) printf(" set hdrmode none %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_HDRMetadataInsertionMode, kVTHDRMetadataInsertionMode_None));
        for (int i = 0; i < 4; i++) {
            CVPixelBufferRef pb = make_frame(1280, 720, i, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange);
            if (variant >= 2) {
                CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
                CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_2100_HLG, kCVAttachmentMode_ShouldPropagate);
                CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
            }
            st = VTCompressionSessionEncodeFrame(s, pb, CMTimeMake(1001 * i, 30000), CMTimeMake(1001, 30000), NULL, NULL, NULL);
            printf(" encode %d -> %d\n", i, (int)st);
            CVPixelBufferRelease(pb);
        }
        st = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        printf(" complete %d firstErr %d n %d\n", (int)st, (int)o.firstErr, o.n);
        VTCompressionSessionInvalidate(s); CFRelease(s);
    }
} return 0; }
