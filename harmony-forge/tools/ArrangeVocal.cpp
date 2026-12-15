// HarmonyForge developer tool — arrange a real vocal recording.
//
// Takes a dry solo vocal and renders a set of finished harmony arrangements through the
// HarmonyForge engine. Each arrangement gives its voices different formant shifts, detune,
// timing offsets and humanisation, so a stack reads as several singers rather than one singer
// copied. Offline and deterministic: the same input always gives the same output.
//
//   hf_arrange_vocal <vocal.wav> <output-dir> [options]
//     --key <C..B>       force the key root (default: let the plug-in detect it)
//     --scale <0..6>     0 major, 1 natural minor, 2 harmonic minor, 3 dorian,
//                        4 mixolydian, 5 pentatonic major, 6 pentatonic minor
//     --quality <0..2>   0 fast, 1 balanced, 2 high (default 2)
//     --only <name>      render a single arrangement by name
//     --list             print the arrangement names and exit
#include "../src/dsp/HarmonyEngine.h"
#include "WavFile.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <functional>
#include <memory>
#include <string>
#include <vector>

namespace {

struct VoiceSetup
{
    int mode;        // 0 semitone, 1 diatonic, 2 chord
    int interval;    // semitones, or scale steps for diatonic
    double level;    // dB
    double pan;      // -100..100
    double formant;  // semitones: the single strongest "different singer" control
    double detune;   // cents
    double delayMs;
    double humanize; // %
};

struct Arrangement
{
    const char* name;
    const char* describes;
    double wetLevel;
    double reverb;
    double width;
    std::vector<VoiceSetup> voices;
};

// Formant shift is what separates the voices: a few semitones up reads as a lighter, younger
// throat, a few down as a bigger one. Detune and delay keep them from phasing together.
const std::vector<Arrangement>& arrangements ()
{
    static const std::vector<Arrangement> a = {
        {"upper-thirds", "pop stack: a third and a fifth above, two distinct singers", -1.0, 18, 120,
         {{1, 2, -5.0, -40, -0.8, 6, 0, 35}, {1, 4, -8.0, 40, 1.3, -7, 9, 40}}},

        {"lower-thirds", "rock stack: a third and a sixth below", -1.0, 12, 130,
         {{1, -2, -4.0, -32, -1.2, -5, 0, 30}, {1, -4, -7.0, 32, 0.9, 6, 7, 35}}},

        {"gospel-stack", "three voices above and below, wide and humanised", -1.5, 26, 140,
         {{1, 2, -5.0, -45, -1.0, 7, 0, 45},
          {1, 4, -6.5, 45, 1.4, -8, 11, 45},
          {1, -3, -7.5, 0, -2.0, 4, 17, 45}}},

        {"octave-doubles", "an octave above and below, each with its own throat", -2.0, 30, 110,
         {{0, 12, -10.0, -22, -0.6, 5, 0, 20}, {0, -12, -8.0, 22, 0.5, -6, 6, 20}}},

        {"wide-doubles", "two unison doubles hard left and right", -1.0, 10, 160,
         {{0, 0, -4.0, -95, 0.4, 9, 13, 30}, {0, 0, -4.0, 95, -0.4, -9, 20, 30}}},

        {"full-choir", "four voices, the widest spread of timbres", -2.0, 34, 150,
         {{1, 2, -6.0, -55, -0.9, 8, 0, 50},
          {1, 4, -7.0, 55, 1.6, -9, 10, 50},
          {1, -3, -8.0, -25, -2.2, 5, 18, 50},
          {1, 6, -11.0, 25, 2.6, -4, 26, 50}}},
    };
    return a;
}

// ---- helpers -------------------------------------------------------------------------------
std::vector<float> toMono (const hfwav::Wav& w)
{
    std::vector<float> m (w.frames (), 0.0f);
    for (size_t i = 0; i < m.size (); ++i)
    {
        double s = 0.0;
        for (int c = 0; c < w.channels; ++c)
            s += w.data[size_t (c)][i];
        m[i] = float (s / std::max (1, w.channels));
    }
    return m;
}

// Trim near-silence from both ends, leaving a little room.
void trim (std::vector<float>& x, double sr)
{
    const float gate = 0.0015f;
    size_t a = 0, b = x.size ();
    while (a < x.size () && std::abs (x[a]) < gate)
        ++a;
    while (b > a && std::abs (x[b - 1]) < gate)
        --b;
    if (b <= a)
        return;
    const size_t pad = size_t (sr * 0.05);
    a = a > pad ? a - pad : 0;
    b = std::min (x.size (), b + pad);
    x = std::vector<float> (x.begin () + long (a), x.begin () + long (b));
}

double peakOf (const std::vector<float>& x)
{
    double p = 0.0;
    for (float s : x)
        p = std::max (p, double (std::abs (s)));
    return p;
}

struct Stereo
{
    std::vector<float> l, r;
};

int detectedRoot = -1, detectedScale = 0;
float detectedConfidence = 0.0f;

Stereo render (const std::vector<float>& mono, double sr, const Arrangement& arr, int quality, int key,
               int scale)
{
    auto e = std::make_unique<hf::HarmonyEngine> ();
    hf::ParamSnapshot s = hf::factorySnapshot (0);
    s.set (hf::kQuality, quality);
    s.set (hf::kWetLevel, arr.wetLevel);
    s.set (hf::kRevAmount, arr.reverb);
    s.set (hf::kWidth, arr.width);
    s.set (hf::kDryLevel, 0.0);
    s.set (hf::kMix, 50.0);
    if (key >= 0)
    {
        s.set (hf::kAutoKey, 0);
        s.set (hf::kKeyRoot, key);
        s.set (hf::kScale, scale);
    }
    else
    {
        s.set (hf::kAutoKey, 1);
    }
    for (int v = 0; v < hf::kNumVoices; ++v)
    {
        const bool on = size_t (v) < arr.voices.size ();
        s.set (hf::voiceParam (v, hf::kVEnable), on ? 1 : 0);
        if (!on)
            continue;
        const VoiceSetup& vs = arr.voices[size_t (v)];
        s.set (hf::voiceParam (v, hf::kVMode), vs.mode);
        if (vs.mode == 0)
            s.set (hf::voiceParam (v, hf::kVSemis), vs.interval + 12);
        else
            s.set (hf::voiceParam (v, hf::kVDegree), vs.interval + 7);
        s.set (hf::voiceParam (v, hf::kVLevel), vs.level);
        s.set (hf::voiceParam (v, hf::kVPan), vs.pan);
        s.set (hf::voiceParam (v, hf::kVFormant), vs.formant);
        s.set (hf::voiceParam (v, hf::kVDetune), vs.detune);
        s.set (hf::voiceParam (v, hf::kVDelay), vs.delayMs);
        s.set (hf::voiceParam (v, hf::kVHumanize), vs.humanize);
    }
    e->setAll (s);
    e->prepare (sr, 512);

    const int lat = e->latencySamples ();
    const size_t total = mono.size () + size_t (lat) + size_t (sr * 3.0);
    std::vector<float> in (total, 0.0f);
    std::copy (mono.begin (), mono.end (), in.begin ());
    Stereo out;
    out.l.assign (total, 0.0f);
    out.r.assign (total, 0.0f);
    for (size_t i = 0; i < total; i += 512)
    {
        const int n = int (std::min<size_t> (512, total - i));
        const float* ip[1] = {in.data () + i};
        float* op[2] = {out.l.data () + i, out.r.data () + i};
        e->process (ip, 1, op, 2, n);
    }
    out.l.erase (out.l.begin (), out.l.begin () + lat);
    out.r.erase (out.r.begin (), out.r.begin () + lat);
    detectedRoot = e->effectiveRootNow ();
    detectedScale = e->effectiveScaleNow ();
    detectedConfidence = e->keyDetector ().current ().confidence;
    return out;
}

} // namespace

int main (int argc, char** argv)
{
    std::string input, outDir = ".";
    int quality = 2, key = -1, scale = 0;
    std::string only;
    for (int i = 1; i < argc; ++i)
    {
        const std::string a = argv[i];
        auto next = [&] () { return i + 1 < argc ? argv[++i] : ""; };
        if (a == "--list")
        {
            for (const auto& ar : arrangements ())
                std::printf ("%-16s %s\n", ar.name, ar.describes);
            return 0;
        }
        else if (a == "--quality") quality = std::atoi (next ());
        else if (a == "--scale") scale = std::atoi (next ());
        else if (a == "--only") only = next ();
        else if (a == "--key")
        {
            const std::string k = next ();
            const auto& names = hf::noteNames ();
            for (size_t n = 0; n < names.size (); ++n)
                if (names[n] == k)
                    key = int (n);
            if (key < 0)
                std::fprintf (stderr, "unknown key '%s'; detecting instead\n", k.c_str ());
        }
        else if (input.empty ()) input = a;
        else outDir = a;
    }
    if (input.empty ())
    {
        std::fprintf (stderr, "usage: hf_arrange_vocal <vocal.wav> <output-dir> [--key D] [--scale 0]"
                              " [--quality 2] [--only upper-thirds] [--list]\n");
        return 2;
    }

    hfwav::Wav w;
    if (!hfwav::read (input, w) || w.frames () == 0)
    {
        std::fprintf (stderr, "cannot read '%s' (needs a PCM 16/24-bit or 32-bit float WAV)\n", input.c_str ());
        return 1;
    }
    auto mono = toMono (w);
    const double sr = w.sampleRate;
    const double rawPeak = peakOf (mono);
    trim (mono, sr);
    if (mono.empty ())
    {
        std::fprintf (stderr, "'%s' is silent\n", input.c_str ());
        return 1;
    }
    // bring the lead to a consistent working level
    if (rawPeak > 1e-6)
        for (auto& v : mono)
            v = float (v * (0.6 / rawPeak));

    std::printf ("input  %s\n  %.0f Hz, %d ch, %.2f s (%.2f s after trim), peak %.1f dBFS\n", input.c_str (),
                 sr, w.channels, double (w.frames ()) / sr, double (mono.size ()) / sr,
                 20.0 * std::log10 (std::max (rawPeak, 1e-9)));
    std::printf ("key    %s\n", key < 0 ? "detected by the plug-in" : hf::noteNames ()[size_t (key)].c_str ());

    hfwav::Wav dry;
    dry.sampleRate = sr;
    dry.channels = 1;
    dry.data = {mono};
    hfwav::write (outDir + "/00_lead_dry.wav", dry);
    std::printf ("  wrote %s/00_lead_dry.wav\n", outDir.c_str ());

    int made = 0;
    for (const auto& arr : arrangements ())
    {
        if (!only.empty () && only != arr.name)
            continue;
        Stereo s = render (mono, sr, arr, quality, key, scale);
        const double p = std::max (peakOf (s.l), peakOf (s.r));
        if (p > 1e-9)
        {
            const double g = 0.85 / p; // leave headroom for whatever follows
            for (auto* ch : {&s.l, &s.r})
                for (auto& v : *ch)
                    v = float (v * g);
        }
        hfwav::Wav o;
        o.sampleRate = sr;
        o.channels = 2;
        o.data = {s.l, s.r};
        char path[512];
        std::snprintf (path, sizeof path, "%s/%02d_%s.wav", outDir.c_str (), made + 1, arr.name);
        if (!hfwav::write (path, o))
        {
            std::fprintf (stderr, "cannot write %s\n", path);
            return 1;
        }
        std::printf ("  wrote %s  (%s)\n", path, arr.describes);
        if (made == 0 && key < 0)
            std::printf ("  plug-in detected key: %s %s (confidence %.0f%%)\n",
                         hf::noteNames ()[size_t (std::clamp (detectedRoot, 0, 11))].c_str (),
                         hf::scaleNames ()[size_t (std::clamp (detectedScale, 0, 6))].c_str (),
                         double (detectedConfidence) * 100.0);
        ++made;
    }
    if (made == 0)
        std::fprintf (stderr, "no arrangement named '%s' (try --list)\n", only.c_str ());
    return made == 0 ? 1 : 0;
}
