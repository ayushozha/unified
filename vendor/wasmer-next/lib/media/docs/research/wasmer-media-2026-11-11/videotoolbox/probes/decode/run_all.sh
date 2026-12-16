#!/bin/sh
# The exact commands behind decode.md. Usage: run_all.sh <scratch-dir>
# Builds every probe into <scratch-dir>/bin, encodes the test streams into <scratch-dir>/streams,
# and writes each probe's output to <scratch-dir>/out_*.txt. VP9/AV1 vectors are expected under
# <scratch-dir>/vectors/<own-dir>/<file> (download commands at the bottom, commented out).
# Every command finishes in well under 2 minutes; nothing is left running.
set -u
P="$(cd "$(dirname "$0")" && pwd)"
S="$1"
T="$S/streams"
V="$S/vectors"
mkdir -p "$T"
sh "$P/build.sh" "$S"
B="$S/bin"

# ---- test streams (VTCompressionSession; args: codec w h fps frames bframes kbps profile color keyint out [sw]) ----
"$B/mkstream" avc1 1920 1080 60 120 1 8000  high       1 60 "$T/h264_1080_b.vts"
"$B/mkstream" hvc1 1920 1080 60 120 1 6000  hevcmain   1 60 "$T/hevc_1080_b.vts"
"$B/mkstream" avc1 3840 2160 60 120 1 30000 high       1 60 "$T/h264_2160_b.vts"
"$B/mkstream" hvc1 3840 2160 60 120 1 20000 hevcmain   1 60 "$T/hevc_2160_b.vts"
"$B/mkstream" avc1 640  360  30 30  1 800   high       1 30 "$T/h264_360_b.vts"
"$B/mkstream" hvc1 640  360  30 30  1 800   hevcmain   1 30 "$T/hevc_360_b.vts"
"$B/mkstream" avc1 1920 1080 60 30  0 8000  main       0 30 "$T/h264_1080_main_nocolor.vts"
"$B/mkstream" hvc1 1920 1080 60 30  0 6000  hevcmain   0 30 "$T/hevc_1080_nocolor.vts"
"$B/mkstream" hvc1 1920 1080 60 30  1 6000  hevcmain10 2 30 "$T/hevc_1080_main10_pq.vts"
"$B/mkstream" avc1 1280 720  30 30  0 3000  baseline   1 30 "$T/h264_720_baseline.vts"
"$B/mkstream" avc1 1920 1080 60 30  1 8000  high       3 30 "$T/h264_1080_fullrange.vts"
"$B/mkstream" hvc1 1920 1080 60 30  1 8000  hevcmain   3 30 "$T/hevc_1080_fullrange.vts"
for d in 4096 8192 16384; do
  "$B/mkstream" avc1 $d $d 30 4 0 40000 high     1 30 "$T/avc1_${d}sq.vts"
  "$B/mkstream" hvc1 $d $d 30 4 0 40000 hevcmain 1 30 "$T/hvc1_${d}sq.vts"
done
for d in 8192:4320 16384:2160 16384:8192 64:64 48:48 16:16; do
  "$B/mkstream" hvc1 ${d%%:*} ${d##*:} 30 4 0 40000 hevcmain 1 30 "$T/hvc1_${d%%:*}x${d##*:}.vts"
done

# ---- 1. output order ----
"$B/p01_order" "$T/h264_1080_b.vts" 32 1          > "$S/out_p01_h264.txt"
"$B/p01_order" "$T/hevc_1080_b.vts" 32 1          > "$S/out_p01_hevc.txt"
"$B/p01_order" "$T/h264_1080_b.vts" 32 20         > "$S/out_p01_h264_slow.txt"
"$B/p01_order" "$T/hevc_1080_b.vts" 120 0         > "$S/out_p01_hevc_fast.txt"
"$B/p01_order" "$T/h264_1080_b.vts" 32 1 0        > "$S/out_p01_h264_1080_b_noidle.txt"
"$B/p01_order" "$T/hevc_1080_b.vts" 32 1 0        > "$S/out_p01_hevc_1080_b_noidle.txt"
"$B/p01_order" "$T/h264_1080_b.vts" 32 1 300 sw   > "$S/out_p01_h264_1080_b_sw.txt"
"$B/p01_order" "$T/hevc_1080_b.vts" 32 1 300 sw   > "$S/out_p01_hevc_1080_b_sw.txt"
# ---- 2. format description paths ----
"$B/p02_fmtdesc" "$T/h264_1080_b.vts" "$T/hevc_1080_b.vts" "$T/h264_1080_main_nocolor.vts" > "$S/out_p02.txt"
# ---- 3. output pixel buffers ----
"$B/p03_pixbuf" attrs "$T/h264_1080_b.vts"         > "$S/out_p03_attrs_h264.txt"
"$B/p03_pixbuf" attrs "$T/hevc_1080_b.vts"         > "$S/out_p03_attrs_hevc.txt"
"$B/p03_pixbuf" attrs "$T/hevc_1080_main10_pq.vts" > "$S/out_p03_attrs_hevc10.txt"
"$B/p03_pixbuf" attrs "$T/h264_2160_b.vts"         > "$S/out_p03_attrs_h264_2160.txt"
{ "$B/p03_pixbuf" color "$T/h264_1080_b.vts" "$T/h264_1080_main_nocolor.vts"
  "$B/p03_pixbuf" color "$T/hevc_1080_b.vts" "$T/hevc_1080_nocolor.vts"
  "$B/p03_pixbuf" color "$T/hevc_1080_main10_pq.vts" "$T/h264_360_b.vts"
  "$B/p03_pixbuf" color "$T/h264_1080_fullrange.vts" "$T/hevc_1080_fullrange.vts"; } > "$S/out_p03_color.txt"
for st in h264_1080_b hevc_1080_b h264_2160_b; do "$B/p03_pixbuf" pool "$T/$st.vts"; done > "$S/out_p03_pool.txt"
# ---- 4. decode flags, drain, invalidate ----
for st in h264_1080_b hevc_1080_b h264_2160_b; do "$B/p04_flags" "$T/$st.vts"; done > "$S/out_p04.txt"
# ---- 5. mid-stream change ----
{ "$B/p05_midstream" "$T/h264_1080_b.vts" "$T/h264_1080_fullrange.vts" "$T/h264_1080_main_nocolor.vts" "$T/h264_360_b.vts" "$T/h264_720_baseline.vts" "$T/h264_2160_b.vts" "$T/hevc_1080_b.vts"
  "$B/p05_midstream" "$T/hevc_1080_b.vts" "$T/hevc_1080_nocolor.vts" "$T/hevc_360_b.vts" "$T/hevc_2160_b.vts" "$T/hevc_1080_main10_pq.vts"; } > "$S/out_p05.txt"
# ---- 6. bad input ----
"$B/p06_badinput" "$T/h264_1080_b.vts"    > "$S/out_p06_h264.txt"
"$B/p06_badinput" "$T/hevc_1080_b.vts"    > "$S/out_p06_hevc.txt"
"$B/p06_badinput" "$T/h264_1080_b.vts" sw > "$S/out_p06_h264_sw.txt"
"$B/p06_badinput" "$T/hevc_1080_b.vts" sw > "$S/out_p06_hevc_sw.txt"
# ---- 7. hardware selection, capability, properties ----
"$B/p07_hwsel" caps > "$S/out_p07_caps.txt"
"$B/p07_hwsel" spec "$T/h264_1080_b.vts" "$T/hevc_1080_b.vts" "$T/h264_2160_b.vts" "$T/hevc_2160_b.vts" "$T/hevc_1080_main10_pq.vts" > "$S/out_p07_spec.txt"
"$B/p07_hwsel" props "$T/h264_1080_b.vts"    > "$S/out_p07_props_h264_1080_b_hw.txt"
"$B/p07_hwsel" props "$T/hevc_1080_b.vts"    > "$S/out_p07_props_hevc_1080_b_hw.txt"
"$B/p07_hwsel" props "$T/h264_1080_b.vts" sw > "$S/out_p07_props_h264_1080_b_sw.txt"
"$B/p07_hwsel" props "$T/hevc_1080_b.vts" sw > "$S/out_p07_props_hevc_1080_b_sw.txt"
# ---- 8. limits ----
for st in h264_1080_b hevc_1080_b h264_2160_b hevc_2160_b; do "$B/p08_limits" sessions "$T/$st.vts" 64; done > "$S/out_p08_sessions.txt"
"$B/p08_limits" synth 16 16 48 48 64 64 4096 2304 5120 2880 7680 4320 8192 4320 8192 8192 16384 2160 16384 16384 > "$S/out_p08_synth.txt"
"$B/p08_limits" dims "$T/avc1_4096sq.vts" "$T/hvc1_4096sq.vts" "$T/hvc1_8192sq.vts" "$T"/hvc1_*x*.vts > "$S/out_p08_dims.txt"
# ---- 9. throughput and CPU ----
for st in h264_1080_b hevc_1080_b h264_2160_b hevc_2160_b; do "$B/p09_throughput" "$T/$st.vts"; done    > "$S/out_p09_hw.txt"
for st in h264_1080_b hevc_1080_b h264_2160_b hevc_2160_b; do "$B/p09_throughput" "$T/$st.vts" sw; done > "$S/out_p09_sw.txt"
# ---- 10. VP9 and AV1 (official vectors) ----
"$B/p10_vp9_av1" "$V/vpx-vp90-2-00-quantizer-00/vp90-2-00-quantizer-00.webm" "$V/vpx-vp90-2-08-tile-4x4/vp90-2-08-tile-4x4.webm" "$V/vpx-vp92-2-20-10bit-yuv420/vp92-2-20-10bit-yuv420.webm" \
  "$V/vpx-vp90-2-02-size-66x66/vp90-2-02-size-66x66.webm" "$V/vpx-vp90-2-05-resize/vp90-2-05-resize.ivf" "$V/vpx-vp90-2-22-svc_1280x720_3/vp90-2-22-svc_1280x720_3.ivf" > "$S/out_p10_vp9.txt"
"$B/p10_vp9_av1" "$V/aom-av1-1-b8-00-quantizer-00/av1-1-b8-00-quantizer-00.ivf" "$V/aom-av1-1-b8-23-film_grain-50/av1-1-b8-23-film_grain-50.ivf" "$V/aom-av1-1-b10-23-film_grain-50/av1-1-b10-23-film_grain-50.ivf" \
  "$V/aom-av1-1-b8-22-svc-L1T2/av1-1-b8-22-svc-L1T2.ivf" "$V/aom-av1-1-b8-01-size-66x66/av1-1-b8-01-size-66x66.ivf" "$V/aom-av1-1-b8-03-sizeup/av1-1-b8-03-sizeup.mkv" > "$S/out_p10_av1.txt"
# ---- 11. out of process ----
{ "$B/p11_oop" "$T/h264_1080_b.vts" "" 3; "$B/p11_oop" "$T/h264_1080_b.vts" sw 3; "$B/p11_oop" "$T/hevc_1080_b.vts" "" 3; "$B/p11_oop" "$T/hevc_1080_b.vts" sw 3; } > "$S/out_p11.txt"
# ---- 12. helper process death (kills only this probe's own VTDecoderXPCService) ----
{ "$B/p12_helper_loss" "$T/h264_1080_b.vts"; "$B/p12_helper_loss" "$T/hevc_1080_b.vts"; } > "$S/out_p12.txt"

# Vectors were fetched like this (each into its own new directory), from the codec projects' own buckets:
#   AV1 (AOM test data):   curl -o "$V/aom-<name>/<name>.ivf"  https://storage.googleapis.com/aom-test-data/<name>.ivf
#   VP9 (libvpx test data, URL from libvpx's test/test.mk `libvpx_test_data_url`):
#                          curl -o "$V/vpx-<name>/<name>.webm" https://storage.googleapis.com/downloads.webmproject.org/test_data/libvpx/<name>.webm
