// Minimal WAV reader/writer for the HarmonyForge developer tools (not part of the plug-in).
// Reads PCM 16/24-bit and 32-bit float; writes 32-bit float.
#pragma once

#include <cstdint>
#include <cstring>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

namespace hfwav {

struct Wav
{
    double sampleRate = 48000.0;
    int channels = 1;
    std::vector<std::vector<float>> data; // [channel][frame]

    size_t frames () const { return data.empty () ? 0 : data[0].size (); }
};

inline bool read (const std::string& path, Wav& w)
{
    std::ifstream f (path, std::ios::binary);
    if (!f)
        return false;
    std::vector<char> b ((std::istreambuf_iterator<char> (f)), {});
    if (b.size () < 44 || std::memcmp (b.data (), "RIFF", 4) != 0 || std::memcmp (b.data () + 8, "WAVE", 4) != 0)
        return false;
    size_t p = 12;
    int fmt = 0, bits = 0;
    while (p + 8 <= b.size ())
    {
        uint32_t sz = 0;
        std::memcpy (&sz, b.data () + p + 4, 4);
        if (std::memcmp (b.data () + p, "fmt ", 4) == 0)
        {
            uint16_t f16 = 0, ch = 0, bps = 0;
            uint32_t rate = 0;
            std::memcpy (&f16, b.data () + p + 8, 2);
            std::memcpy (&ch, b.data () + p + 10, 2);
            std::memcpy (&rate, b.data () + p + 12, 4);
            std::memcpy (&bps, b.data () + p + 22, 2);
            fmt = f16 == 0xFFFE ? (bps == 32 ? 3 : 1) : f16;
            w.channels = ch;
            w.sampleRate = rate;
            bits = bps;
        }
        else if (std::memcmp (b.data () + p, "data", 4) == 0)
        {
            if (w.channels <= 0 || bits <= 0)
                return false;
            const size_t bytes = std::min<size_t> (sz, b.size () - p - 8);
            const int bpsmp = bits / 8;
            const size_t n = bytes / size_t (bpsmp * w.channels);
            w.data.assign (size_t (w.channels), std::vector<float> (n));
            const char* d = b.data () + p + 8;
            for (size_t i = 0; i < n; ++i)
                for (int c = 0; c < w.channels; ++c)
                {
                    const char* s = d + (i * size_t (w.channels) + size_t (c)) * size_t (bpsmp);
                    float v = 0.0f;
                    if (fmt == 3 && bits == 32)
                        std::memcpy (&v, s, 4);
                    else if (bits == 16)
                    {
                        int16_t x;
                        std::memcpy (&x, s, 2);
                        v = float (x) / 32768.0f;
                    }
                    else if (bits == 24)
                    {
                        const int32_t x = int32_t (uint8_t (s[0])) | (int32_t (uint8_t (s[1])) << 8) |
                                          (int32_t (int8_t (s[2])) << 16);
                        v = float (x) / 8388608.0f;
                    }
                    w.data[size_t (c)][i] = v;
                }
            return true;
        }
        p += 8 + sz + (sz & 1);
    }
    return false;
}

inline bool write (const std::string& path, const Wav& w)
{
    if (w.data.empty ())
        return false;
    std::ofstream f (path, std::ios::binary);
    if (!f)
        return false;
    const uint32_t n = uint32_t (w.frames ());
    const uint16_t ch = uint16_t (w.channels);
    const uint32_t rate = uint32_t (w.sampleRate), bytes = n * ch * 4;
    auto u32 = [&] (uint32_t v) { f.write (reinterpret_cast<const char*> (&v), 4); };
    auto u16 = [&] (uint16_t v) { f.write (reinterpret_cast<const char*> (&v), 2); };
    f.write ("RIFF", 4);
    u32 (36 + bytes);
    f.write ("WAVEfmt ", 8);
    u32 (16);
    u16 (3); // IEEE float
    u16 (ch);
    u32 (rate);
    u32 (rate * ch * 4);
    u16 (uint16_t (ch * 4));
    u16 (32);
    f.write ("data", 4);
    u32 (bytes);
    for (uint32_t i = 0; i < n; ++i)
        for (int c = 0; c < ch; ++c)
            f.write (reinterpret_cast<const char*> (&w.data[size_t (c)][i]), 4);
    return bool (f);
}

} // namespace hfwav
