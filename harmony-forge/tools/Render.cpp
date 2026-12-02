// Offline renderer: runs the HarmonyForge engine over a WAV file (or a generated test phrase)
// and writes the result. Used for listening tests and render-determinism checks.
//
// usage: hf_render <in.wav | --test> <out.wav> [factory-preset-index | preset.hfp] [quality 0-2] [block]
#include "../src/dsp/HarmonyEngine.h"
#include "../tests/TestSignals.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <memory>
#include <sstream>
#include <string>
#include <vector>

namespace {
struct Wav
{
    double sr = 48000;
    int channels = 1;
    std::vector<std::vector<float>> data;
};

bool readWav (const char* path, Wav& w)
{
    std::ifstream f (path, std::ios::binary);
    if (!f)
        return false;
    std::vector<char> b ((std::istreambuf_iterator<char> (f)), {});
    if (b.size () < 44 || std::memcmp (b.data (), "RIFF", 4) || std::memcmp (b.data () + 8, "WAVE", 4))
        return false;
    size_t p = 12;
    int fmt = 0, bits = 0;
    while (p + 8 <= b.size ())
    {
        uint32_t sz;
        std::memcpy (&sz, b.data () + p + 4, 4);
        if (!std::memcmp (b.data () + p, "fmt ", 4))
        {
            uint16_t f16, ch;
            uint32_t rate;
            uint16_t bps;
            std::memcpy (&f16, b.data () + p + 8, 2);
            std::memcpy (&ch, b.data () + p + 10, 2);
            std::memcpy (&rate, b.data () + p + 12, 4);
            std::memcpy (&bps, b.data () + p + 22, 2);
            fmt = f16 == 0xFFFE ? (bps == 32 ? 3 : 1) : f16;
            w.channels = ch;
            w.sr = rate;
            bits = bps;
        }
        else if (!std::memcmp (b.data () + p, "data", 4))
        {
            const size_t bytes = std::min<size_t> (sz, b.size () - p - 8);
            const int bpsmp = bits / 8;
            const size_t frames = bytes / size_t (bpsmp * w.channels);
            w.data.assign (size_t (w.channels), std::vector<float> (frames));
            const char* d = b.data () + p + 8;
            for (size_t i = 0; i < frames; ++i)
                for (int c = 0; c < w.channels; ++c)
                {
                    const char* s = d + (i * size_t (w.channels) + size_t (c)) * size_t (bpsmp);
                    float v = 0;
                    if (fmt == 3 && bits == 32)
                        std::memcpy (&v, s, 4);
                    else if (bits == 16)
                    {
                        int16_t x;
                        std::memcpy (&x, s, 2);
                        v = x / 32768.0f;
                    }
                    else if (bits == 24)
                    {
                        int32_t x = (uint8_t (s[0]) | (uint8_t (s[1]) << 8) | (int8_t (s[2]) << 16));
                        v = x / 8388608.0f;
                    }
                    w.data[size_t (c)][i] = v;
                }
            return true;
        }
        p += 8 + sz + (sz & 1);
    }
    return false;
}

bool writeWav (const char* path, const Wav& w)
{
    std::ofstream f (path, std::ios::binary);
    if (!f)
        return false;
    const uint32_t frames = uint32_t (w.data[0].size ());
    const uint16_t ch = uint16_t (w.channels);
    const uint32_t rate = uint32_t (w.sr), bytes = frames * ch * 4;
    auto u32 = [&] (uint32_t v) { f.write (reinterpret_cast<const char*> (&v), 4); };
    auto u16 = [&] (uint16_t v) { f.write (reinterpret_cast<const char*> (&v), 2); };
    f.write ("RIFF", 4);
    u32 (36 + bytes);
    f.write ("WAVEfmt ", 8);
    u32 (16);
    u16 (3);
    u16 (ch);
    u32 (rate);
    u32 (rate * ch * 4);
    u16 (uint16_t (ch * 4));
    u16 (32);
    f.write ("data", 4);
    u32 (bytes);
    for (uint32_t i = 0; i < frames; ++i)
        for (int c = 0; c < ch; ++c)
            f.write (reinterpret_cast<const char*> (&w.data[size_t (c)][i]), 4);
    return bool (f);
}
} // namespace

int main (int argc, char** argv)
{
    using namespace hf;
    if (argc < 3)
    {
        std::fprintf (stderr, "usage: hf_render <in.wav | --test> <out.wav> [preset-index | file.hfp] [quality] [block]\n");
        return 2;
    }
    Wav in;
    if (std::string (argv[1]) == "--test")
    {
        // sung-style test phrase: notes of a C major arpeggio with vibrato and a breathy 's' between
        in.sr = 48000;
        const double notes[] = {60, 64, 67, 72, 67, 64, 62, 60};
        std::vector<float> x;
        for (double n : notes)
        {
            auto seg = hftest::vowel (in.sr, 0.55, [n] (double t) {
                return midiToHz (n + 0.25 * std::sin (2 * kPi * 5.3 * t) * std::min (1.0, t * 3.0));
            });
            for (size_t i = 0; i < seg.size (); ++i)
                seg[i] *= float (std::min (1.0, std::min (i, seg.size () - i) / (0.02 * in.sr)));
            x.insert (x.end (), seg.begin (), seg.end ());
            auto s = hftest::noise (in.sr, 0.08, 0.02, uint32_t (n));
            x.insert (x.end (), s.begin (), s.end ());
        }
        in.channels = 1;
        in.data = {x};
    }
    else if (!readWav (argv[1], in))
    {
        std::fprintf (stderr, "cannot read %s (PCM 16/24 or float 32 WAV expected)\n", argv[1]);
        return 1;
    }
    auto e = std::make_unique<HarmonyEngine> ();
    const int quality = argc > 4 ? std::atoi (argv[4]) : 2;
    const int block = argc > 5 ? std::max (1, std::atoi (argv[5])) : 512;
    ParamSnapshot s = factorySnapshot (0);
    if (argc > 3)
    {
        std::string a = argv[3];
        if (a.size () > 4 && a.substr (a.size () - 4) == ".hfp")
        {
            std::ifstream pf (a);
            std::stringstream ss;
            ss << pf.rdbuf ();
            std::string name;
            uint32_t seed = 0;
            if (!presetFromText (ss.str (), s, name, seed))
                return std::fprintf (stderr, "bad preset file\n"), 1;
            e->setSeed (seed);
        }
        else
            s = factorySnapshot (size_t (std::atoi (argv[3])));
    }
    s.set (kQuality, quality);
    e->setAll (s);
    e->prepare (in.sr, block);
    const int lat = e->latencySamples ();
    const size_t frames = in.data[0].size ();
    const size_t total = frames + size_t (lat) + size_t (in.sr * 2.0); // latency + reverb tail
    Wav out;
    out.sr = in.sr;
    out.channels = 2;
    out.data.assign (2, std::vector<float> (total));
    std::vector<std::vector<float>> pad (size_t (in.channels), std::vector<float> (total, 0.0f));
    for (int c = 0; c < in.channels; ++c)
        std::copy (in.data[size_t (c)].begin (), in.data[size_t (c)].end (), pad[size_t (c)].begin ());
    for (size_t i = 0; i < total; i += size_t (block))
    {
        const int n = int (std::min<size_t> (size_t (block), total - i));
        const float* ip[2] = {pad[0].data () + i, in.channels > 1 ? pad[1].data () + i : nullptr};
        float* op[2] = {out.data[0].data () + i, out.data[1].data () + i};
        e->process (ip, std::min (in.channels, 2), op, 2, n);
    }
    // remove the plug-in latency, as a host with delay compensation would
    for (auto& ch : out.data)
        ch.erase (ch.begin (), ch.begin () + lat);
    if (!writeWav (argv[2], out))
        return std::fprintf (stderr, "cannot write %s\n", argv[2]), 1;
    std::printf ("rendered %s -> %s (%.2f s, latency %d samples compensated)\n", argv[1], argv[2],
                 double (frames) / in.sr, lat);
    return 0;
}
