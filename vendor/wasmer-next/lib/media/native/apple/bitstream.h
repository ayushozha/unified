#ifndef WASMER_MEDIA_APPLE_BITSTREAM_H
#define WASMER_MEDIA_APPLE_BITSTREAM_H

#include "media_apple.h"

enum { WMAppleMaxDimension = 4096, WMAppleMaxReorder = 16, WMAppleMaxSPSBytes = 4096 };

typedef struct {
    const uint8_t *data;
    size_t size, bit;
    bool failed;
} Bits;

static uint32_t readBits(Bits *bits, unsigned count)
{
    if (count > 32 || count > bits->size * 8 - bits->bit) {
        bits->failed = true;
        return 0;
    }
    uint32_t value = 0;
    for (unsigned i = 0; i < count; ++i) {
        value = (value << 1) | ((bits->data[bits->bit / 8] >> (7 - bits->bit % 8)) & 1);
        ++bits->bit;
    }
    return value;
}

static uint32_t readUE(Bits *bits)
{
    unsigned zeros = 0;
    while (!readBits(bits, 1) && !bits->failed) {
        if (++zeros == 31) {
            bits->failed = true;
            return 0;
        }
    }
    if (bits->failed)
        return 0;
    return (UINT32_C(1) << zeros) - 1 + readBits(bits, zeros);
}

static int32_t readSE(Bits *bits)
{
    uint32_t value = readUE(bits);
    return value & 1 ? (int32_t)((value + 1) / 2) : -(int32_t)(value / 2);
}

static Bits nalPayload(const uint8_t *nal, size_t size, size_t header, uint8_t *payload)
{
    if (size <= header || size > WMAppleMaxSPSBytes || (nal[0] & 0x80))
        return (Bits){.failed = true};

    size_t written = 0;
    unsigned zeros = 0;
    for (size_t i = header; i < size; ++i) {
        uint8_t byte = nal[i];
        if (zeros >= 2 && byte == 3) {
            if (i + 1 == size || nal[i + 1] > 3)
                return (Bits){.failed = true};
            zeros = 0;
            continue;
        }
        payload[written++] = byte;
        zeros = byte == 0 ? zeros + 1 : 0;
    }
    return (Bits){.data = payload, .size = written};
}

static bool dimensions(WMAppleVideoInfo *info, uint64_t width, uint64_t height,
                       uint64_t cropX, uint64_t cropY)
{
    if (width > WMAppleMaxDimension || height > WMAppleMaxDimension || cropX >= width || cropY >= height)
        return false;
    info->width = (uint32_t)(width - cropX);
    info->height = (uint32_t)(height - cropY);
    return true;
}

/* The AVC and HEVC VUI start with the same aspect, overscan and signal fields. */
static void readColor(Bits *bits, WMAppleVideoInfo *info)
{
    if (readBits(bits, 1) && readBits(bits, 8) == 255) {
        readBits(bits, 16);
        readBits(bits, 16);
    }
    if (readBits(bits, 1))
        readBits(bits, 1);
    if (!readBits(bits, 1))
        return;
    readBits(bits, 3);
    info->rangeKnown = true;
    info->fullRange = readBits(bits, 1);
    if (readBits(bits, 1)) {
        info->primaries = readBits(bits, 8);
        info->transfer = readBits(bits, 8);
        info->matrix = readBits(bits, 8);
    }
}

static void readAVCHrd(Bits *bits)
{
    uint32_t count = readUE(bits) + 1;
    if (count > 32) {
        bits->failed = true;
        return;
    }
    readBits(bits, 8);
    for (uint32_t i = 0; i < count; ++i) {
        readUE(bits);
        readUE(bits);
        readBits(bits, 1);
    }
    readBits(bits, 20);
}

static bool extendedAVCProfile(uint32_t profile)
{
    switch (profile) {
    case 44: case 83: case 86: case 100: case 110: case 118: case 122:
    case 128: case 134: case 135: case 138: case 139: case 244:
        return true;
    default:
        return false;
    }
}

static bool parseAVCSPS(const uint8_t *nal, size_t size, WMAppleVideoInfo *info)
{
    uint8_t payload[WMAppleMaxSPSBytes];
    Bits bits = nalPayload(nal, size, 1, payload);
    uint32_t profile = readBits(&bits, 8);
    uint32_t constraints = readBits(&bits, 8);
    readBits(&bits, 8); /* level */
    if (readUE(&bits) > 31)
        return false;

    if (profile != 66 && profile != 77 && profile != 88 && profile != 100)
        return false;
    info->bitDepth = 8;
    info->reorderDepth = profile == 66 || (profile == 100 && (constraints & 0x10)) ? 0 : WMAppleMaxReorder;
    if (extendedAVCProfile(profile)) {
        /* The native adapter exposes only 4:2:0 AVC. */
        if (readUE(&bits) != 1)
            return false;
        uint32_t lumaDepth = readUE(&bits);
        uint32_t chromaDepth = readUE(&bits);
        if (lumaDepth || chromaDepth)
            return false;
        readBits(&bits, 1);
        if (readBits(&bits, 1)) {
            for (unsigned list = 0; list < 8; ++list) {
                if (!readBits(&bits, 1))
                    continue;
                int last = 8, next = 8;
                unsigned count = list < 6 ? 16 : 64;
                for (unsigned i = 0; i < count; ++i) {
                    if (next)
                        next = (last + readSE(&bits)) & 255;
                    if (next)
                        last = next;
                }
            }
        }
    }

    if (readUE(&bits) > 12)
        return false;
    uint32_t poc = readUE(&bits);
    if (poc > 2)
        return false;
    if (poc == 0 && readUE(&bits) > 12)
        return false;
    if (poc == 1) {
        readBits(&bits, 1);
        readSE(&bits);
        readSE(&bits);
        uint32_t count = readUE(&bits);
        if (count > 255)
            return false;
        for (uint32_t i = 0; i < count; ++i)
            readSE(&bits);
    }
    if (readUE(&bits) > WMAppleMaxReorder)
        return false;
    readBits(&bits, 1);

    uint64_t width = ((uint64_t)readUE(&bits) + 1) * 16;
    uint64_t height = ((uint64_t)readUE(&bits) + 1) * 16;
    uint32_t frameOnly = readBits(&bits, 1);
    if (!frameOnly)
        readBits(&bits, 1);
    readBits(&bits, 1);
    uint64_t cropX = 0, cropY = 0;
    if (readBits(&bits, 1)) {
        cropX = (uint64_t)readUE(&bits);
        cropX += readUE(&bits);
        cropY = (uint64_t)readUE(&bits);
        cropY += readUE(&bits);
    }
    uint32_t verticalScale = 2 - frameOnly;
    if (cropX * 2 >= 128 || cropY * 2 * verticalScale >= 128 ||
        !dimensions(info, width, height * verticalScale, cropX * 2, cropY * 2 * verticalScale))
        return false;

    if (readBits(&bits, 1)) {
        readColor(&bits, info);
        if (readBits(&bits, 1)) {
            readUE(&bits);
            readUE(&bits);
        }
        if (readBits(&bits, 1)) {
            readBits(&bits, 32);
            readBits(&bits, 32);
            readBits(&bits, 1);
        }
        bool nalHrd = readBits(&bits, 1);
        if (nalHrd)
            readAVCHrd(&bits);
        bool vclHrd = readBits(&bits, 1);
        if (vclHrd)
            readAVCHrd(&bits);
        if (nalHrd || vclHrd)
            readBits(&bits, 1);
        readBits(&bits, 1);
        if (readBits(&bits, 1)) {
            readBits(&bits, 1);
            for (unsigned i = 0; i < 4; ++i)
                readUE(&bits);
            uint32_t depth = readUE(&bits);
            uint32_t buffering = readUE(&bits);
            if (depth > buffering || buffering > WMAppleMaxReorder)
                return false;
            info->reorderDepth = depth;
        }
    }
    return !bits.failed;
}

static void readHEVCProfileTier(Bits *bits, unsigned sublayers)
{
    for (unsigned i = 0; i < 3; ++i)
        readBits(bits, 32);
    bool profile[7], level[7];
    for (unsigned i = 0; i < sublayers; ++i) {
        profile[i] = readBits(bits, 1);
        level[i] = readBits(bits, 1);
    }
    if (sublayers)
        readBits(bits, 2 * (8 - sublayers));
    for (unsigned i = 0; i < sublayers; ++i) {
        if (profile[i]) {
            readBits(bits, 32);
            readBits(bits, 32);
            readBits(bits, 24);
        }
        if (level[i])
            readBits(bits, 8);
    }
}

static void readHEVCScalingLists(Bits *bits)
{
    for (unsigned size = 0; size < 4; ++size) {
        for (unsigned matrix = 0; matrix < 6; matrix += size == 3 ? 3 : 1) {
            if (!readBits(bits, 1)) {
                readUE(bits);
                continue;
            }
            if (size > 1)
                readSE(bits);
            unsigned count = size == 0 ? 16 : 64;
            for (unsigned i = 0; i < count; ++i)
                readSE(bits);
        }
    }
}

static bool readHEVCReferenceSets(Bits *bits)
{
    uint32_t count = readUE(bits);
    if (count > 64)
        return false;
    uint32_t deltas[64];
    for (uint32_t i = 0; i < count && !bits->failed; ++i) {
        if (i && readBits(bits, 1)) {
            readBits(bits, 1);
            readUE(bits);
            deltas[i] = 0;
            for (uint32_t j = 0; j <= deltas[i - 1]; ++j) {
                bool used = readBits(bits, 1);
                if (used || readBits(bits, 1))
                    ++deltas[i];
            }
        } else {
            uint32_t negative = readUE(bits), positive = readUE(bits);
            if (negative > 16 || positive > 16)
                return false;
            deltas[i] = negative + positive;
            for (uint32_t j = 0; j < deltas[i]; ++j) {
                readUE(bits);
                readBits(bits, 1);
            }
        }
        if (deltas[i] > 32)
            return false;
    }
    return !bits->failed;
}

static bool parseHEVCSPS(const uint8_t *nal, size_t size, WMAppleVideoInfo *info)
{
    uint8_t payload[WMAppleMaxSPSBytes];
    Bits bits = nalPayload(nal, size, 2, payload);
    readBits(&bits, 4);
    uint32_t sublayers = readBits(&bits, 3);
    if (sublayers > 6)
        return false;
    readBits(&bits, 1);
    readHEVCProfileTier(&bits, sublayers);
    if (readUE(&bits) > 15 || readUE(&bits) != 1)
        return false; /* 4:2:0 */
    uint32_t width = readUE(&bits), height = readUE(&bits);
    uint64_t cropX = 0, cropY = 0;
    if (readBits(&bits, 1)) {
        cropX = (uint64_t)readUE(&bits);
        cropX += readUE(&bits);
        cropY = (uint64_t)readUE(&bits);
        cropY += readUE(&bits);
    }
    if (cropX * 2 >= 128 || cropY * 2 >= 128 ||
        !dimensions(info, width, height, cropX * 2, cropY * 2))
        return false;

    uint32_t luma = readUE(&bits), chroma = readUE(&bits);
    if ((luma != 0 && luma != 2) || chroma != luma)
        return false;
    info->bitDepth = 8 + luma;
    uint32_t log2Poc = readUE(&bits) + 4;
    if (log2Poc > 16)
        return false;
    uint32_t firstLayer = readBits(&bits, 1) ? 0 : sublayers;
    for (uint32_t i = firstLayer; i <= sublayers; ++i) {
        uint32_t buffering = readUE(&bits), depth = readUE(&bits);
        readUE(&bits);
        if (depth > buffering || buffering >= WMAppleMaxReorder)
            return false;
        if (depth > info->reorderDepth)
            info->reorderDepth = depth;
    }
    for (unsigned i = 0; i < 6; ++i)
        readUE(&bits);
    if (readBits(&bits, 1) && readBits(&bits, 1))
        readHEVCScalingLists(&bits);
    readBits(&bits, 2);
    if (readBits(&bits, 1)) {
        readBits(&bits, 8);
        readUE(&bits);
        readUE(&bits);
        readBits(&bits, 1);
    }
    if (!readHEVCReferenceSets(&bits))
        return false;
    if (readBits(&bits, 1)) {
        uint32_t count = readUE(&bits);
        if (count > 32)
            return false;
        for (uint32_t i = 0; i < count; ++i) {
            readBits(&bits, log2Poc);
            readBits(&bits, 1);
        }
    }
    readBits(&bits, 2);
    if (readBits(&bits, 1))
        readColor(&bits, info);
    return !bits.failed;
}

#endif
