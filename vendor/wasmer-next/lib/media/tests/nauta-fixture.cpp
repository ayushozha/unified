#include "FragmentedMP4.h"

#include <algorithm>
#include <fstream>
#include <iostream>
#include <iterator>

using BIB::Native::Media::AVCTrack;
using BIB::Native::Media::EncodedSample;
using BIB::Native::Media::FragmentedMP4;

static void hex(std::span<const uint8_t> bytes)
{
    constexpr char digits[] = "0123456789abcdef";
    std::cout << '"';
    for (auto byte : bytes)
        std::cout << digits[byte >> 4] << digits[byte & 15];
    std::cout << '"';
}

int main(int argc, char** argv)
{
    if (argc != 2)
        return 1;
    std::ifstream file(argv[1], std::ios::binary);
    const std::vector<uint8_t> bytes { std::istreambuf_iterator<char>(file), {} };
    FragmentedMP4 parser;
    AVCTrack track;
    std::vector<EncodedSample> samples;
    for (size_t offset = 0; offset < bytes.size(); offset += 1024) {
        const auto chunk = std::span(bytes).subspan(offset, std::min(size_t { 1024 }, bytes.size() - offset));
        if (!parser.append(chunk, [&](const auto& value) { track = value; }, [&](auto&& value) { samples.push_back(std::move(value)); }))
            return 2;
    }
    if (!track.timescale || samples.empty())
        return 3;

    std::cout << "{\"codec\":\"" << track.codec << "\",\"description\":";
    hex(track.description);
    std::cout << ",\"audio\":" << (track.audio ? "true" : "false") << ",\"codedWidth\":" << track.width
              << ",\"codedHeight\":" << track.height << ",\"sampleRate\":" << track.sampleRate
              << ",\"channelCount\":" << track.channels << ",\"timescale\":" << track.timescale << ",\"samples\":[";
    const char* separator = "";
    for (const auto& sample : samples) {
        std::cout << separator << "{\"timestamp\":\"" << sample.pts << "\",\"decodeTimestamp\":\""
                  << sample.dts << "\",\"duration\":" << sample.duration
                  << ",\"key\":" << (sample.sync ? "true" : "false") << ",\"data\":";
        hex(sample.bytes);
        std::cout << '}';
        separator = ",";
    }
    std::cout << "]}\n";
}
