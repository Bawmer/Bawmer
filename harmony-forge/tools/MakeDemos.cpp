// HarmonyForge developer tool — renders the demo set.
//
// Synthesizes sung vocals with the voice synthesizer (tools/VoiceSynth.h), runs some of them
// through the HarmonyForge engine, and writes the results as WAV files. No recorded audio is
// used, and nothing here is part of the plug-in.
//
//   hf_make_demos <output-dir> [sample-rate]
#include "../src/dsp/HarmonyEngine.h"
#include "VoiceSynth.h"
#include "WavFile.h"

#include <cstdio>
#include <cstdlib>
#include <functional>
#include <memory>
#include <string>
#include <vector>

using namespace hfsynth;

namespace {

// ---- the phrase ---------------------------------------------------------------------------
// "Carry me home, the morning is near" — original lyric, D major, 76 bpm.
// Chords: D - D - G | D - A - D - A - D
struct Part
{
    const char* name;
    VoiceType type;
    double tract;      // override of the preset's tract scale (0 = keep)
    double pan;        // -1 .. +1
    double gainDb;
    int midi[9];
};

const char* kOnset[9] = {"k", "r", "m", "h", "dh", "m", "n", "", "n"};
const char* kVowel[9] = {"ae", "iy", "iy", "ow", "ah", "ao", "ih", "ih", "ih"};
const char* kCoda[9] = {"", "", "", "m", "", "r", "ng", "z", "r"};
const double kBeats[9] = {0.5, 0.5, 1.0, 1.0, 0.5, 0.75, 0.25, 0.5, 1.5};
const double kAccent[9] = {0.95, 0.9, 1.0, 1.0, 0.8, 0.95, 0.8, 0.85, 1.0};

Score makeScore (const int* midi, int transpose, double bpm = 76.0, int count = 9)
{
    Score s;
    s.bpm = bpm;
    s.leadInBeats = 0.5;
    s.tailBeats = 2.0;
    for (int i = 0; i < count; ++i)
    {
        Syllable y;
        y.onset = kOnset[i];
        y.vowel = kVowel[i];
        y.coda = kCoda[i];
        y.midi = double (midi[i] + transpose);
        y.beats = kBeats[i];
        y.accent = kAccent[i];
        s.syllables.push_back (y);
    }
    return s;
}

// Soprano line is the melody; the three lower parts harmonise it in D major.
const Part kQuartet[4] = {
    {"lead (female)", VoiceType::Alto, 0.0, -0.18, 0.0, {62, 66, 69, 67, 66, 64, 62, 64, 62}},
    {"second (female, darker)", VoiceType::Alto, 0.94, 0.30, -3.5, {57, 62, 66, 62, 62, 61, 57, 61, 57}},
    {"tenor", VoiceType::Tenor, 0.0, -0.42, -4.0, {54, 57, 62, 59, 57, 57, 54, 57, 54}},
    {"bass", VoiceType::Bass, 0.0, 0.10, -3.0, {50, 50, 50, 55, 50, 45, 50, 45, 50}},
};

std::vector<float> synth (VoiceType type, double tractOverride, const Score& score, uint32_t seed, double sr)
{
    VoiceConfig cfg = voicePreset (type, seed);
    if (tractOverride > 0.0)
        cfg.tract = tractOverride;
    SingingVoice voice (cfg, sr);
    auto out = voice.render (score);
    normalize (out, 0.5);
    return out;
}

// ---- HarmonyForge --------------------------------------------------------------------------
struct Stereo
{
    std::vector<float> l, r;
};

Stereo runEngine (const std::vector<float>& mono, double sr, int presetIndex, int quality,
                  const std::function<void (hf::HarmonyEngine&)>& tweak = {})
{
    auto e = std::make_unique<hf::HarmonyEngine> ();
    hf::ParamSnapshot s = hf::factorySnapshot (size_t (presetIndex));
    s.set (hf::kQuality, quality);
    e->setAll (s);
    e->prepare (sr, 512);
    if (tweak)
        tweak (*e);

    const int lat = e->latencySamples ();
    const size_t total = mono.size () + size_t (lat) + size_t (sr * 2.5);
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
    // drop the reported latency, as a host with delay compensation would
    out.l.erase (out.l.begin (), out.l.begin () + lat);
    out.r.erase (out.r.begin (), out.r.begin () + lat);
    return out;
}

// ---- small mixer for the a cappella quartet ------------------------------------------------
Stereo mixQuartet (const std::vector<std::vector<float>>& parts, const Part* info, double sr)
{
    size_t n = 0;
    for (const auto& p : parts)
        n = std::max (n, p.size ());
    n += size_t (sr * 2.5); // reverb tail

    hf::Reverb reverb;
    reverb.prepare (sr);
    reverb.setParams (2.0f, 0.55f, 28.0f);

    std::array<hf::Svf, 2> hp;
    for (auto& f : hp)
    {
        f.setup (sr, hf::Svf::Type::HighPass);
        f.set (80.0, 0.7071);
    }

    Stereo out;
    out.l.assign (n, 0.0f);
    out.r.assign (n, 0.0f);
    for (size_t i = 0; i < n; ++i)
    {
        float dryL = 0.0f, dryR = 0.0f;
        for (size_t p = 0; p < parts.size (); ++p)
        {
            const float x = i < parts[p].size () ? parts[p][i] : 0.0f;
            const double g = std::pow (10.0, info[p].gainDb / 20.0);
            const double th = (info[p].pan + 1.0) * hf::kPi * 0.25;
            dryL += float (x * g * std::cos (th));
            dryR += float (x * g * std::sin (th));
        }
        float wetL = 0.0f, wetR = 0.0f;
        reverb.process (dryL, dryR, wetL, wetR);
        out.l[i] = hp[0].process (dryL + 0.22f * wetL);
        out.r[i] = hp[1].process (dryR + 0.22f * wetR);
    }
    return out;
}

bool writeStereo (const std::string& path, const Stereo& s, double sr, double peak)
{
    hfwav::Wav w;
    w.sampleRate = sr;
    w.channels = 2;
    w.data = {s.l, s.r};
    double p = std::max (peakOf (w.data[0]), peakOf (w.data[1]));
    if (p > 1e-9)
    {
        const double g = peak / p;
        for (auto& ch : w.data)
            for (auto& v : ch)
                v = float (v * g);
    }
    if (!hfwav::write (path, w))
        return false;
    std::printf ("  wrote %s  (%.2f s)\n", path.c_str (), double (w.frames ()) / sr);
    return true;
}

bool writeMono (const std::string& path, std::vector<float> x, double sr, double peak)
{
    normalize (x, peak);
    hfwav::Wav w;
    w.sampleRate = sr;
    w.channels = 1;
    w.data = {std::move (x)};
    if (!hfwav::write (path, w))
        return false;
    std::printf ("  wrote %s  (%.2f s)\n", path.c_str (), double (w.frames ()) / sr);
    return true;
}

} // namespace

int main (int argc, char** argv)
{
    const std::string dir = argc > 1 ? argv[1] : ".";
    const double sr = argc > 2 ? std::atof (argv[2]) : 48000.0;
    auto out = [&dir] (const char* f) { return dir + "/" + f; };

    std::printf ("HarmonyForge demo set at %.0f Hz\n", sr);

    // ---- the two solo leads -----------------------------------------------------------
    const Score leadScore = makeScore (kQuartet[0].midi, 0);
    const Score maleScore = makeScore (kQuartet[0].midi, -12);
    const auto femaleLead = synth (VoiceType::Alto, 0.0, leadScore, 11, sr);
    const auto maleLead = synth (VoiceType::Baritone, 0.0, maleScore, 23, sr);

    std::printf ("solo leads\n");
    writeMono (out ("01_solo_female_dry.wav"), femaleLead, sr, 0.72);
    writeMono (out ("02_solo_male_dry.wav"), maleLead, sr, 0.72);

    // ---- HarmonyForge on each lead ----------------------------------------------------
    // factory preset 1 = "Pop Upper Thirds", 3 = "Gospel Stack (3 voices)"
    std::printf ("HarmonyForge\n");
    {
        auto h = runEngine (femaleLead, sr, 1, 2, [] (hf::HarmonyEngine& e) {
            e.setParam (hf::kKeyRoot, 2); // D
            e.setParam (hf::kScale, 0);   // major
            e.setParam (hf::kAutoKey, 1);
            // give the two voices different throats so they read as two singers
            e.setParam (hf::voiceParam (0, hf::kVFormant), -0.8);
            e.setParam (hf::voiceParam (1, hf::kVFormant), 1.1);
            e.setParam (hf::voiceParam (0, hf::kVHumanize), 35);
            e.setParam (hf::voiceParam (1, hf::kVHumanize), 40);
        });
        writeStereo (out ("03_forge_pop_thirds_female.wav"), h, sr, 0.80);
    }
    {
        auto h = runEngine (maleLead, sr, 3, 2, [] (hf::HarmonyEngine& e) {
            e.setParam (hf::kKeyRoot, 2);
            e.setParam (hf::kScale, 0);
            e.setParam (hf::kAutoKey, 1);
            e.setParam (hf::voiceParam (0, hf::kVFormant), 1.4);  // lighter, younger
            e.setParam (hf::voiceParam (1, hf::kVFormant), -0.6); // heavier
            e.setParam (hf::voiceParam (2, hf::kVFormant), 2.2);  // lightest
            for (int v = 0; v < 3; ++v)
                e.setParam (hf::voiceParam (v, hf::kVHumanize), 45);
        });
        writeStereo (out ("04_forge_gospel_stack_male.wav"), h, sr, 0.80);
    }

    // ---- four separately sung voices --------------------------------------------------
    std::printf ("four-part quartet (each part is its own singer)\n");
    std::vector<std::vector<float>> parts;
    for (int p = 0; p < 4; ++p)
    {
        const Score s = makeScore (kQuartet[p].midi, 0);
        parts.push_back (synth (kQuartet[p].type, kQuartet[p].tract, s, uint32_t (101 + p * 37), sr));
        std::printf ("  %s\n", kQuartet[p].name);
    }
    writeStereo (out ("05_quartet_four_singers.wav"), mixQuartet (parts, kQuartet, sr), sr, 0.80);

    // ---- the same line in five voice types --------------------------------------------
    std::printf ("voice characters\n");
    const VoiceType types[5] = {VoiceType::Bass, VoiceType::Baritone, VoiceType::Tenor, VoiceType::Alto,
                                VoiceType::Soprano};
    const int transposes[5] = {-14, -12, -7, 0, 5};
    std::vector<float> chain;
    const size_t gap = size_t (sr * 0.35);
    for (int i = 0; i < 5; ++i)
    {
        Score s = makeScore (kQuartet[0].midi, transposes[i], 80.0, 4); // "carry me home"
        s.tailBeats = 1.2;
        auto v = synth (types[i], 0.0, s, uint32_t (7 + i * 13), sr);
        normalize (v, 0.7);
        chain.insert (chain.end (), v.begin (), v.end ());
        chain.insert (chain.end (), gap, 0.0f);
        std::printf ("  %s\n", voicePreset (types[i]).name.c_str ());
    }
    writeMono (out ("06_voice_characters.wav"), chain, sr, 0.80);

    std::printf ("done\n");
    return 0;
}
