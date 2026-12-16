// Minimal H.264 / HEVC SPS readers for the probes: just enough to reach the VUI and report what the
// BITSTREAM itself says about colour, range, timing and reordering (as opposed to what the
// CMFormatDescription extensions say). Written for these probes; not a validating parser.
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

typedef struct { const uint8_t *p; size_t n; size_t bit; bool err; } BitR;
static uint32_t br_u(BitR *b, int n) {
    uint32_t v = 0;
    for (int i = 0; i < n; i++) {
        size_t byte = b->bit >> 3;
        if (byte >= b->n) { b->err = true; return 0; }
        v = (v << 1) | ((b->p[byte] >> (7 - (b->bit & 7))) & 1);
        b->bit++;
    }
    return v;
}
static uint32_t br_ue(BitR *b) {
    int zeros = 0;
    while (!b->err && br_u(b, 1) == 0) { if (++zeros > 31) { b->err = true; return 0; } }
    if (zeros == 0) return 0;
    return ((1u << zeros) - 1) + br_u(b, zeros);
}
static int32_t br_se(BitR *b) { uint32_t k = br_ue(b); return (k & 1) ? (int32_t)((k + 1) / 2) : -(int32_t)(k / 2); }
// Removes emulation prevention bytes (00 00 03 -> 00 00). Returns length written to out (out must hold n bytes).
static size_t rbsp_unescape(const uint8_t *in, size_t n, uint8_t *out) {
    size_t o = 0; int zeros = 0;
    for (size_t i = 0; i < n; i++) {
        if (zeros >= 2 && in[i] == 3) { zeros = 0; continue; }
        out[o++] = in[i];
        zeros = in[i] == 0 ? zeros + 1 : 0;
    }
    return o;
}

typedef struct {
    bool ok;
    int profile_idc, level_idc, chroma_format_idc, bit_depth_luma;
    int width, height;                 // after cropping / conformance window
    bool vui_present, video_signal_type_present, full_range, colour_description_present;
    int colour_primaries, transfer_characteristics, matrix_coeffs;   // H.273 code points; -1 when absent
    bool timing_info_present; uint32_t num_units_in_tick, time_scale;
    bool bitstream_restriction; int max_num_reorder_frames, max_dec_frame_buffering;  // H.264 VUI ; HEVC: from sps_max_num_reorder_pics / sps_max_dec_pic_buffering of the highest sub-layer
    int max_sub_layers;                // HEVC
} SpsInfo;

static void h264_hrd(BitR *b) {
    uint32_t cnt = br_ue(b) + 1; br_u(b, 4); br_u(b, 4);
    for (uint32_t i = 0; i < cnt && !b->err; i++) { br_ue(b); br_ue(b); br_u(b, 1); }
    br_u(b, 5); br_u(b, 5); br_u(b, 5); br_u(b, 5);
}
// nal points at the NAL header byte of an SPS (type 7)
static SpsInfo parse_h264_sps(const uint8_t *nal, size_t n) {
    SpsInfo s; memset(&s, 0, sizeof s); s.colour_primaries = s.transfer_characteristics = s.matrix_coeffs = -1; s.max_num_reorder_frames = s.max_dec_frame_buffering = -1; s.bit_depth_luma = 8; s.chroma_format_idc = 1;
    if (n < 4 || n > 4096) return s;
    uint8_t buf[4096]; size_t m = rbsp_unescape(nal + 1, n - 1, buf);
    BitR b = { buf, m, 0, false };
    s.profile_idc = br_u(&b, 8); br_u(&b, 8); s.level_idc = br_u(&b, 8); br_ue(&b);
    int p = s.profile_idc;
    if (p == 100 || p == 110 || p == 122 || p == 244 || p == 44 || p == 83 || p == 86 || p == 118 || p == 128 || p == 138 || p == 139 || p == 134 || p == 135) {
        s.chroma_format_idc = br_ue(&b);
        if (s.chroma_format_idc == 3) br_u(&b, 1);
        s.bit_depth_luma = 8 + br_ue(&b); br_ue(&b); br_u(&b, 1);
        if (br_u(&b, 1)) {
            int lists = s.chroma_format_idc != 3 ? 8 : 12;
            for (int i = 0; i < lists && !b.err; i++) if (br_u(&b, 1)) {
                int size = i < 6 ? 16 : 64, last = 8, next = 8;
                for (int j = 0; j < size && !b.err; j++) { if (next != 0) { int d = br_se(&b); next = (last + d + 256) % 256; } last = next == 0 ? last : next; }
            }
        }
    }
    br_ue(&b);
    uint32_t poc = br_ue(&b);
    if (poc == 0) br_ue(&b);
    else if (poc == 1) { br_u(&b, 1); br_se(&b); br_se(&b); uint32_t c = br_ue(&b); for (uint32_t i = 0; i < c && !b.err; i++) br_se(&b); }
    br_ue(&b); br_u(&b, 1);
    uint32_t wmbs = br_ue(&b) + 1, hmap = br_ue(&b) + 1;
    uint32_t frame_mbs_only = br_u(&b, 1);
    if (!frame_mbs_only) br_u(&b, 1);
    br_u(&b, 1);
    uint32_t cl = 0, cr = 0, ct = 0, cb = 0;
    if (br_u(&b, 1)) { cl = br_ue(&b); cr = br_ue(&b); ct = br_ue(&b); cb = br_ue(&b); }
    int cux = s.chroma_format_idc == 0 ? 1 : (s.chroma_format_idc == 3 ? 1 : 2), cuy = (s.chroma_format_idc == 1 ? 2 : 1) * (2 - frame_mbs_only);
    if (s.chroma_format_idc == 0) cuy = 2 - frame_mbs_only;
    s.width = wmbs * 16 - cux * (cl + cr); s.height = (2 - frame_mbs_only) * hmap * 16 - cuy * (ct + cb);
    s.vui_present = br_u(&b, 1);
    if (s.vui_present) {
        if (br_u(&b, 1)) { if (br_u(&b, 8) == 255) { br_u(&b, 16); br_u(&b, 16); } }
        if (br_u(&b, 1)) br_u(&b, 1);
        s.video_signal_type_present = br_u(&b, 1);
        if (s.video_signal_type_present) {
            br_u(&b, 3); s.full_range = br_u(&b, 1); s.colour_description_present = br_u(&b, 1);
            if (s.colour_description_present) { s.colour_primaries = br_u(&b, 8); s.transfer_characteristics = br_u(&b, 8); s.matrix_coeffs = br_u(&b, 8); }
        }
        if (br_u(&b, 1)) { br_ue(&b); br_ue(&b); }
        s.timing_info_present = br_u(&b, 1);
        if (s.timing_info_present) { s.num_units_in_tick = br_u(&b, 32); s.time_scale = br_u(&b, 32); br_u(&b, 1); }
        uint32_t nal_hrd = br_u(&b, 1); if (nal_hrd) h264_hrd(&b);
        uint32_t vcl_hrd = br_u(&b, 1); if (vcl_hrd) h264_hrd(&b);
        if (nal_hrd || vcl_hrd) br_u(&b, 1);
        br_u(&b, 1);
        s.bitstream_restriction = br_u(&b, 1);
        if (s.bitstream_restriction) { br_u(&b, 1); br_ue(&b); br_ue(&b); br_ue(&b); br_ue(&b); s.max_num_reorder_frames = br_ue(&b); s.max_dec_frame_buffering = br_ue(&b); }
    }
    s.ok = !b.err;
    return s;
}

static void hevc_ptl(BitR *b, int max_sub_layers_minus1) {
    br_u(b, 8); br_u(b, 32); br_u(b, 32); br_u(b, 16); br_u(b, 8); // 88 bits of general profile + 8 bits level = 96
    bool prof[8] = {0}, lev[8] = {0};
    for (int i = 0; i < max_sub_layers_minus1; i++) { prof[i] = br_u(b, 1); lev[i] = br_u(b, 1); }
    if (max_sub_layers_minus1 > 0) for (int i = max_sub_layers_minus1; i < 8; i++) br_u(b, 2);
    for (int i = 0; i < max_sub_layers_minus1; i++) { if (prof[i]) { br_u(b, 32); br_u(b, 32); br_u(b, 24); } if (lev[i]) br_u(b, 8); }
}
// nal points at the 2-byte NAL header of a base-layer SPS (type 33, nuh_layer_id 0)
static SpsInfo parse_hevc_sps(const uint8_t *nal, size_t n) {
    SpsInfo s; memset(&s, 0, sizeof s); s.colour_primaries = s.transfer_characteristics = s.matrix_coeffs = -1; s.max_num_reorder_frames = s.max_dec_frame_buffering = -1;
    if (n < 6 || n > 4096) return s;
    uint8_t buf[4096]; size_t m = rbsp_unescape(nal + 2, n - 2, buf);
    BitR b = { buf, m, 0, false };
    br_u(&b, 4); int msl = br_u(&b, 3); s.max_sub_layers = msl + 1; br_u(&b, 1);
    s.profile_idc = buf[1] & 0x1f; s.level_idc = m > 12 ? buf[12] : 0;
    hevc_ptl(&b, msl);
    br_ue(&b);
    s.chroma_format_idc = br_ue(&b); if (s.chroma_format_idc == 3) br_u(&b, 1);
    uint32_t w = br_ue(&b), h = br_ue(&b), cl = 0, cr = 0, ct = 0, cb = 0;
    if (br_u(&b, 1)) { cl = br_ue(&b); cr = br_ue(&b); ct = br_ue(&b); cb = br_ue(&b); }
    int sw = (s.chroma_format_idc == 1 || s.chroma_format_idc == 2) ? 2 : 1, sh = s.chroma_format_idc == 1 ? 2 : 1;
    s.width = w - sw * (cl + cr); s.height = h - sh * (ct + cb);
    s.bit_depth_luma = 8 + br_ue(&b); br_ue(&b);
    uint32_t log2_max_poc = br_ue(&b) + 4;
    uint32_t sub_info = br_u(&b, 1);
    for (int i = sub_info ? 0 : msl; i <= msl && !b.err; i++) { uint32_t dpb = br_ue(&b), reorder = br_ue(&b); br_ue(&b); s.max_dec_frame_buffering = dpb + 1; s.max_num_reorder_frames = reorder; }
    br_ue(&b); br_ue(&b); br_ue(&b); br_ue(&b); br_ue(&b); br_ue(&b);
    if (br_u(&b, 1)) { // scaling_list_enabled_flag
        if (br_u(&b, 1)) { // sps_scaling_list_data_present_flag
            for (int sizeId = 0; sizeId < 4 && !b.err; sizeId++) for (int matrixId = 0; matrixId < 6 && !b.err; matrixId += (sizeId == 3) ? 3 : 1) {
                if (!br_u(&b, 1)) br_ue(&b);
                else { int coefNum = 1 << (4 + (sizeId << 1)); if (coefNum > 64) coefNum = 64; if (sizeId > 1) br_se(&b); for (int i = 0; i < coefNum && !b.err; i++) br_se(&b); }
            }
        }
    }
    br_u(&b, 1); br_u(&b, 1);
    if (br_u(&b, 1)) { br_u(&b, 4); br_u(&b, 4); br_ue(&b); br_ue(&b); br_u(&b, 1); }
    uint32_t nst = br_ue(&b);
    if (nst > 64) { b.err = true; }
    int num_delta[65] = {0};
    for (uint32_t i = 0; i < nst && !b.err; i++) {
        bool inter = i != 0 ? br_u(&b, 1) : false;
        if (inter) {
            br_u(&b, 1); br_ue(&b);
            int ref = num_delta[i - 1], cnt = 0;
            for (int j = 0; j <= ref && !b.err; j++) { bool used = br_u(&b, 1), use_delta = true; if (!used) use_delta = br_u(&b, 1); if (use_delta) cnt++; }
            num_delta[i] = cnt;
        } else {
            uint32_t neg = br_ue(&b), pos = br_ue(&b);
            if (neg > 16 || pos > 16) { b.err = true; break; }
            for (uint32_t j = 0; j < neg + pos && !b.err; j++) { br_ue(&b); br_u(&b, 1); }
            num_delta[i] = neg + pos;
        }
    }
    if (br_u(&b, 1)) { uint32_t nlt = br_ue(&b); for (uint32_t i = 0; i < nlt && i < 64 && !b.err; i++) { br_u(&b, log2_max_poc); br_u(&b, 1); } }
    br_u(&b, 1); br_u(&b, 1);
    s.vui_present = br_u(&b, 1);
    if (s.vui_present) {
        if (br_u(&b, 1)) { if (br_u(&b, 8) == 255) { br_u(&b, 16); br_u(&b, 16); } }
        if (br_u(&b, 1)) br_u(&b, 1);
        s.video_signal_type_present = br_u(&b, 1);
        if (s.video_signal_type_present) {
            br_u(&b, 3); s.full_range = br_u(&b, 1); s.colour_description_present = br_u(&b, 1);
            if (s.colour_description_present) { s.colour_primaries = br_u(&b, 8); s.transfer_characteristics = br_u(&b, 8); s.matrix_coeffs = br_u(&b, 8); }
        }
        if (br_u(&b, 1)) { br_ue(&b); br_ue(&b); }           // chroma_loc_info
        br_u(&b, 1); br_u(&b, 1); br_u(&b, 1);                 // neutral_chroma, field_seq, frame_field_info
        if (br_u(&b, 1)) { br_ue(&b); br_ue(&b); br_ue(&b); br_ue(&b); } // default display window
        s.timing_info_present = br_u(&b, 1);
        if (s.timing_info_present) { s.num_units_in_tick = br_u(&b, 32); s.time_scale = br_u(&b, 32); }
    }
    s.bitstream_restriction = true;
    s.ok = !b.err;
    return s;
}
static const char *sps_str(SpsInfo *s, bool hevc) {
    static char buf[512];
    if (!s->ok) { snprintf(buf, sizeof buf, "SPS parse FAILED"); return buf; }
    int n = snprintf(buf, sizeof buf, "profile_idc=%d level_idc=%d %dx%d bitDepth=%d vui=%d", s->profile_idc, s->level_idc, s->width, s->height, s->bit_depth_luma, s->vui_present);
    if (s->vui_present) {
        n += snprintf(buf + n, sizeof buf - n, " video_signal_type=%d", s->video_signal_type_present);
        if (s->video_signal_type_present) n += snprintf(buf + n, sizeof buf - n, " full_range=%d colour_description=%d", s->full_range, s->colour_description_present);
        if (s->colour_description_present) n += snprintf(buf + n, sizeof buf - n, " (primaries=%d transfer=%d matrix=%d)", s->colour_primaries, s->transfer_characteristics, s->matrix_coeffs);
        n += snprintf(buf + n, sizeof buf - n, " timing_info=%d", s->timing_info_present);
        if (s->timing_info_present) n += snprintf(buf + n, sizeof buf - n, " (%u/%u)", s->num_units_in_tick, s->time_scale);
    }
    if (hevc) n += snprintf(buf + n, sizeof buf - n, " max_sub_layers=%d sps_max_num_reorder_pics=%d sps_max_dec_pic_buffering=%d", s->max_sub_layers, s->max_num_reorder_frames, s->max_dec_frame_buffering);
    else if (s->vui_present) { n += snprintf(buf + n, sizeof buf - n, " bitstream_restriction=%d", s->bitstream_restriction && s->max_num_reorder_frames >= 0); if (s->max_num_reorder_frames >= 0) n += snprintf(buf + n, sizeof buf - n, " (max_num_reorder_frames=%d max_dec_frame_buffering=%d)", s->max_num_reorder_frames, s->max_dec_frame_buffering); }
    return buf;
}
