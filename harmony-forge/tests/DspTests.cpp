// HarmonyForge — DSP unit tests (GoogleTest). No SDK dependency.
#include "../src/dsp/HarmonyEngine.h"
#include "TestSignals.h"

#include <gtest/gtest.h>

#include <memory>
#include <set>

using namespace hf;
using namespace hftest;

namespace {

struct RenderOptions
{
    double sr = 48000.0;
    int block = 256;
    int quality = 1;
    bool stereoIn = false;
};

// Renders `in` through an engine configured by `setup`, returns left/right outputs.
template <typename Setup>
std::pair<std::vector<float>, std::vector<float>> render (const std::vector<float>& in, Setup setup,
                                                          RenderOptions o = {}, HarmonyEngine** keep = nullptr)
{
    static std::unique_ptr<HarmonyEngine> holder;
    holder = std::make_unique<HarmonyEngine> ();
    HarmonyEngine& e = *holder;
    e.setParam (kQuality, o.quality);
    e.prepare (o.sr, o.block);
    setup (e);
    std::vector<float> l (in.size ()), r (in.size ());
    for (size_t i = 0; i < in.size (); i += size_t (o.block))
    {
        const int n = int (std::min<size_t> (size_t (o.block), in.size () - i));
        const float* ip[2] = {in.data () + i, in.data () + i};
        float* op[2] = {l.data () + i, r.data () + i};
        e.process (ip, o.stereoIn ? 2 : 1, op, 2, n);
    }
    if (keep)
        *keep = &e;
    return {l, r};
}

// Wet-only, one voice, dry muted, no reverb/filters coloring the measurement.
void soloVoice (HarmonyEngine& e, int semis, bool diatonic = false, int steps = 0)
{
    e.setParam (kDryLevel, -60);
    e.setParam (kRevAmount, 0);
    e.setParam (kWetLowCut, 20);
    e.setParam (kWetHighCut, 16000);
    e.setParam (kDeEssThresh, 0);
    e.setParam (kAutoKey, 0);
    for (int v = 0; v < kNumVoices; ++v)
        e.setParam (voiceParam (v, kVEnable), v == 0 ? 1 : 0);
    e.setParam (voiceParam (0, kVPan), 0);
    e.setParam (voiceParam (0, kVHumanize), 0);
    e.setParam (voiceParam (0, kVMode), diatonic ? 1 : 0);
    e.setParam (voiceParam (0, kVSemis), semis + 12);
    e.setParam (voiceParam (0, kVDegree), steps + 7);
}

} // namespace

// ---- parameters -----------------------------------------------------------------------------
TEST (Params, UniqueIdsAndValidRanges)
{
    std::set<uint32_t> ids;
    for (const auto& d : paramTable ())
    {
        EXPECT_TRUE (ids.insert (d.id).second) << "duplicate id " << d.id;
        EXPECT_LT (d.minValue, d.maxValue) << d.name;
        EXPECT_GE (d.defValue, d.minValue) << d.name;
        EXPECT_LE (d.defValue, d.maxValue) << d.name;
        EXPECT_FALSE (d.name.empty ());
        if (d.kind == Kind::List)
        {
            EXPECT_EQ (size_t (d.stepCount () + 1), d.items.size ()) << d.name;
        }
    }
    EXPECT_EQ (ids.size (), size_t (30 + kNumVoices * kVNumParams));
}

TEST (Params, StableIds)
{
    // IDs are part of saved projects/automation; this test pins a few of them
    EXPECT_EQ (kBypass, 0u);
    EXPECT_EQ (kQuality, 20u);
    EXPECT_EQ (kProgram, 29u);
    EXPECT_EQ (voiceParam (0, kVEnable), 100u);
    EXPECT_EQ (voiceParam (3, kVHumanize), 175u);
    ASSERT_NE (findParam (voiceParam (2, kVFormant)), nullptr);
    EXPECT_EQ (findParam (voiceParam (2, kVFormant))->name, "V3 Formant Shift");
}

TEST (Params, NormalizeRoundTripAndClamping)
{
    for (const auto& d : paramTable ())
    {
        for (int i = 0; i <= 20; ++i)
        {
            const double n = i / 20.0;
            const double plain = d.toPlain (n);
            EXPECT_GE (plain, d.minValue - 1e-9);
            EXPECT_LE (plain, d.maxValue + 1e-9);
            if (d.kind == Kind::Float)
            {
                EXPECT_NEAR (d.toNormalized (plain), n, 1e-9) << d.name;
            }
            else
            {
                EXPECT_DOUBLE_EQ (plain, std::round (plain)) << d.name;
            }
        }
        EXPECT_DOUBLE_EQ (d.toNormalized (d.maxValue + 1000.0), 1.0);
        EXPECT_DOUBLE_EQ (d.toNormalized (d.minValue - 1000.0), 0.0);
        EXPECT_DOUBLE_EQ (d.toPlain (2.0), d.toPlain (1.0));
    }
}

TEST (Params, FormatAndParse)
{
    const ParamDef& level = *findParam (voiceParam (0, kVLevel));
    EXPECT_EQ (level.format (-6.0), "-6.0");
    EXPECT_EQ (level.format (-60.0), "-inf");
    double v = 0;
    ASSERT_TRUE (level.parse ("-3.5 dB", v));
    EXPECT_DOUBLE_EQ (v, -3.5);
    const ParamDef& hc = *findParam (kWetHighCut);
    ASSERT_TRUE (hc.parse ("8k", v));
    EXPECT_DOUBLE_EQ (v, 8000.0);
    ASSERT_TRUE (hc.parse ("99k", v));
    EXPECT_DOUBLE_EQ (v, 16000.0); // clamped
    const ParamDef& deg = *findParam (voiceParam (0, kVDegree));
    EXPECT_EQ (deg.format (9), "3rd Above");
    EXPECT_EQ (deg.format (5), "3rd Below");
    ASSERT_TRUE (deg.parse ("5th Above", v));
    EXPECT_DOUBLE_EQ (v, 11.0);
    EXPECT_FALSE (level.parse ("loud", v));
}

// ---- interval / scale math ------------------------------------------------------------------
TEST (MusicTheory, ScaleSnapping)
{
    const Scale cmaj = scaleFor (ScaleType::Major);
    EXPECT_EQ (scaleToneMidi (0, cmaj, nearestScaleIndex (64.0, 0, cmaj)), 64);  // E
    EXPECT_EQ (scaleToneMidi (0, cmaj, nearestScaleIndex (64.4, 0, cmaj)), 64);
    EXPECT_EQ (scaleToneMidi (0, cmaj, nearestScaleIndex (66.0, 0, cmaj)), 65);  // F# ties down to F
    EXPECT_EQ (scaleToneMidi (0, cmaj, nearestScaleIndex (66.2, 0, cmaj)), 67);  // nearer G
    EXPECT_EQ (scaleToneMidi (0, cmaj, nearestScaleIndex (47.0, 0, cmaj)), 47);  // B2
    const Scale pent = scaleFor (ScaleType::PentatonicMinor);
    EXPECT_EQ (scaleToneMidi (9, pent, nearestScaleIndex (70.6, 9, pent)), 69 + 3); // A minor pent: C
}

TEST (MusicTheory, DiatonicIntervals)
{
    const Scale cmaj = scaleFor (ScaleType::Major);
    auto off = [&] (int lead, int steps, int root = 0, ScaleType t = ScaleType::Major) {
        const Scale s = scaleFor (t);
        return diatonicOffset (nearestScaleIndex (lead, root, s), steps, root, s);
    };
    (void) cmaj;
    EXPECT_EQ (off (60, 2), 4);   // C -> E (major third)
    EXPECT_EQ (off (62, 2), 3);   // D -> F (minor third)
    EXPECT_EQ (off (64, 2), 3);   // E -> G
    EXPECT_EQ (off (65, 2), 4);   // F -> A
    EXPECT_EQ (off (71, 2), 3);   // B -> D
    EXPECT_EQ (off (71, 4), 6);   // B -> F (diminished fifth, in key)
    EXPECT_EQ (off (60, -2), -3); // C -> A below
    EXPECT_EQ (off (64, -2), -4); // E -> C below
    EXPECT_EQ (off (60, 7), 12);  // octave
    EXPECT_EQ (off (60, -7), -12);
    EXPECT_EQ (off (60, 0), 0);
    // A natural minor: A -> C (minor third), harmonic minor: G# -> B
    EXPECT_EQ (off (69, 2, 9, ScaleType::NaturalMinor), 3);
    EXPECT_EQ (off (68, 2, 9, ScaleType::HarmonicMinor), 3);
    // D dorian: F -> A (major third)
    EXPECT_EQ (off (65, 2, 2, ScaleType::Dorian), 4);
}

TEST (MusicTheory, ScaleTrackerHysteresis)
{
    const Scale cmaj = scaleFor (ScaleType::Major);
    ScaleTracker t;
    EXPECT_EQ (scaleToneMidi (0, cmaj, t.update (64.0, 0, cmaj)), 64);
    // drifting towards F (65): stays on E until clearly nearer F
    EXPECT_EQ (scaleToneMidi (0, cmaj, t.update (64.55, 0, cmaj)), 64);
    EXPECT_EQ (scaleToneMidi (0, cmaj, t.update (64.75, 0, cmaj)), 65);
}

TEST (MusicTheory, ChordPresetsAndMidiMapping)
{
    EXPECT_EQ (chordVoicing (2)[0].value, 4); // major triad: third
    EXPECT_EQ (chordVoicing (2)[1].value, 7); // fifth
    EXPECT_TRUE (chordVoicing (11)[0].diatonic);
    const int cMajor = (1 << 0) | (1 << 4) | (1 << 7);
    // lead on E4 (64): nearest chord tones above = G4, below = C4, second above = C5, second below = G3
    EXPECT_EQ (chordFollowTarget (cMajor, 64, 0), 67);
    EXPECT_EQ (chordFollowTarget (cMajor, 64, 1), 60);
    EXPECT_EQ (chordFollowTarget (cMajor, 64, 2), 72);
    EXPECT_EQ (chordFollowTarget (cMajor, 64, 3), 55);
    EXPECT_EQ (chordFollowTarget (0, 64, 0), -1);
    HeldNotes h;
    h.noteOn (64, 100);
    h.noteOn (60, 90);
    h.noteOn (67, 80);
    EXPECT_EQ (h.sorted (0), 60);
    EXPECT_EQ (h.sorted (2), 67);
    EXPECT_EQ (h.sorted (3), -1);
    h.noteOff (60);
    EXPECT_EQ (h.sorted (0), 64);
    EXPECT_EQ (h.count, 2);
}

// ---- presets ------------------------------------------------------------------------------
TEST (Presets, FactoryPresetsAreValid)
{
    ASSERT_GE (factoryPresets ().size (), 8u);
    for (size_t i = 0; i < factoryPresets ().size (); ++i)
        for (const auto& [id, v] : factoryPresets ()[i].values)
        {
            const ParamDef* d = findParam (id);
            ASSERT_NE (d, nullptr) << factoryPresets ()[i].name << " id " << id;
            EXPECT_GE (v, d->minValue) << factoryPresets ()[i].name << " " << d->name;
            EXPECT_LE (v, d->maxValue) << factoryPresets ()[i].name << " " << d->name;
        }
}

TEST (Presets, TextRoundTrip)
{
    ParamSnapshot s = factorySnapshot (3);
    s.set (voiceParam (1, kVDetune), -12.25);
    s.set (kWetHighCut, 7777.0);
    const std::string text = presetToText (s, "My Preset", 1234u);
    ParamSnapshot r;
    std::string name;
    uint32_t seed = 0;
    ASSERT_TRUE (presetFromText (text, r, name, seed));
    EXPECT_EQ (name, "My Preset");
    EXPECT_EQ (seed, 1234u);
    r.values[kProgram] = s.values[kProgram];
    r.values[kBypass] = s.values[kBypass];
    EXPECT_TRUE (r == s);
    EXPECT_FALSE (presetFromText ("not a preset", r, name, seed));
}

// ---- smoothing / building blocks -----------------------------------------------------------
TEST (Dsp, SmootherConvergesWithoutSteps)
{
    Smoother s;
    s.setup (48000.0, 20.0);
    s.snap (0.0f);
    s.setTarget (1.0f);
    float prev = 0.0f, maxStep = 0.0f;
    for (int i = 0; i < 48000; ++i)
    {
        float v = s.next ();
        maxStep = std::max (maxStep, std::abs (v - prev));
        prev = v;
    }
    EXPECT_NEAR (prev, 1.0f, 1e-5f);
    EXPECT_LT (maxStep, 0.002f); // a 0->1 jump is spread over ~20 ms
}

TEST (Dsp, FractionalDelayIsAccurate)
{
    // the interpolating delay is the voice offset "resampler": check a sine at a fractional delay
    DelayLine d;
    d.prepare (1000);
    const double f = 1000.0, sr = 48000.0, delay = 37.3;
    double maxErr = 0.0;
    for (int i = 0; i < 4000; ++i)
    {
        d.push (float (std::sin (2 * kPi * f * i / sr)));
        if (i > 100)
        {
            const double expect = std::sin (2 * kPi * f * (i - delay) / sr);
            maxErr = std::max (maxErr, std::abs (double (d.read (float (delay))) - expect));
        }
    }
    EXPECT_LT (maxErr, 2e-3);
}

TEST (Dsp, DeEsserIsTransparentBelowThreshold)
{
    DeEsser de;
    de.prepare (48000.0);
    de.setThreshold (0.0f);
    auto x = noise (48000.0, 0.2, 0.05);
    for (float s : x)
    {
        float l = s, r = s;
        de.process (l, r);
        ASSERT_FLOAT_EQ (l, s);
    }
    de.setThreshold (-40.0f);
    double inHf = 0, outHf = 0;
    Svf hp;
    hp.setup (48000.0, Svf::Type::HighPass);
    hp.set (7000.0, 0.7);
    Svf hp2 = hp;
    for (float s : noise (48000.0, 0.5, 0.3))
    {
        float l = s, r = s;
        de.process (l, r);
        inHf += std::pow (hp.process (s), 2.0f);
        outHf += std::pow (hp2.process (l), 2.0f);
    }
    EXPECT_LT (outHf, inHf * 0.5); // sibilant band clearly reduced
}

// ---- pitch analysis ---------------------------------------------------------------------------
TEST (PitchTracker, TracksVocalRangeWithin10Cents)
{
    for (double f0 : {70.0, 98.0, 147.0, 220.0, 330.0, 523.0, 784.0, 1000.0})
    {
        auto x = vowelConst (48000.0, 0.8, f0);
        const double p = medianPitch (x, 48000.0, 9600, x.size ());
        ASSERT_GT (p, 0.0) << f0;
        EXPECT_LT (std::abs (cents (p, f0)), 10.0) << "f0 " << f0 << " got " << p;
    }
}

TEST (PitchTracker, NoiseAndSilenceAreUnvoiced)
{
    PitchTracker t;
    t.prepare (48000.0);
    int voiced = 0, frames = 0;
    for (float s : noise (48000.0, 1.0, 0.2))
        if (t.push (s))
            ++frames, voiced += t.latest ().voiced;
    EXPECT_GT (frames, 100);
    EXPECT_LT (voiced, frames / 20);
    t.reset ();
    voiced = 0;
    for (int i = 0; i < 48000; ++i)
        if (t.push (0.0f))
            voiced += t.latest ().voiced;
    EXPECT_EQ (voiced, 0);
}

TEST (PitchTracker, FollowsOctaveJumpUp)
{
    auto x = vowel (48000.0, 1.2, [] (double t) { return t < 0.6 ? 165.0 : 330.0; });
    const double p = medianPitch (x, 48000.0, size_t (48000 * 0.8), x.size ());
    EXPECT_LT (std::abs (cents (p, 330.0)), 15.0) << p;
}

TEST (KeyDetector, FindsKeyOfMelody)
{
    KeyDetector k;
    // D major melody, tonic and fifth emphasised
    const int melody[] = {62, 64, 66, 67, 69, 71, 73, 74, 69, 66, 62, 69, 62, 66, 69, 74, 73, 71, 69, 67, 66, 64, 62};
    for (int rep = 0; rep < 4; ++rep)
        for (int n : melody)
            for (int f = 0; f < 60; ++f) // 60 frames * 4 ms per note
                k.addFrame (n + 0.05 * std::sin (f * 0.3), 0.004, 0.004);
    ASSERT_TRUE (k.current ().valid);
    EXPECT_EQ (k.current ().root, 2);
    EXPECT_FALSE (k.current ().minor);
    EXPECT_GT (k.current ().confidence, 0.12f);
}

// ---- harmony engine -----------------------------------------------------------------------
class EngineInterval : public ::testing::TestWithParam<std::tuple<double, int, int>>
{
};

TEST_P (EngineInterval, HarmonyPitchWithin10Cents)
{
    const auto [f0, semis, quality] = GetParam ();
    auto in = vowelConst (48000.0, 1.6, f0);
    RenderOptions o;
    o.quality = quality;
    auto [l, r] = render (in, [s = semis] (HarmonyEngine& e) { soloVoice (e, s); }, o);
    const double want = f0 * std::pow (2.0, semis / 12.0);
    const double got = medianPitch (l, 48000.0, 24000, l.size (), 40.0);
    ASSERT_GT (got, 0.0);
    EXPECT_LT (std::abs (cents (got, want)), 10.0) << "f0 " << f0 << " semis " << semis << " q" << quality << " got " << got;
}

INSTANTIATE_TEST_SUITE_P (Intervals, EngineInterval,
                          ::testing::Combine (::testing::Values (110.0, 220.0, 392.0),
                                              ::testing::Values (-12, -5, -3, 3, 4, 7, 12),
                                              ::testing::Values (0, 1, 2)));

TEST (Engine, DiatonicThirdFollowsKey)
{
    // lead sings E4 in C major: a diatonic third above is G (3 semitones), D4 -> F (3), C4 -> E (4)
    for (auto [lead, expectSemis] : std::vector<std::pair<int, int>> {{64, 3}, {62, 3}, {60, 4}, {65, 4}})
    {
        auto in = vowelConst (48000.0, 1.2, midiToHz (lead));
        HarmonyEngine* e = nullptr;
        auto [l, r] = render (in, [] (HarmonyEngine& en) { soloVoice (en, 0, true, 2); }, {}, &e);
        EXPECT_NEAR (e->voiceSemitones (0), expectSemis, 0.05) << "lead " << lead;
        const double got = medianPitch (l, 48000.0, 24000, l.size ());
        EXPECT_LT (std::abs (cents (got, midiToHz (lead + expectSemis))), 10.0) << "lead " << lead;
    }
}

TEST (Engine, FormantsArePreserved)
{
    // shifting up a fifth: with formant lock the spectral centroid (formant energy) stays put;
    // without it, the envelope is resampled with the pitch and the centroid rises
    auto in = vowelConst (48000.0, 1.5, 147.0);
    const size_t from = 36000, len = 8192;
    const double inC = centroidHz (in, from, len, 48000.0, 300, 4000);
    auto [lockL, lockR] = render (in, [] (HarmonyEngine& e) { soloVoice (e, 7); });
    auto [freeL, freeR] = render (in, [] (HarmonyEngine& e) {
        soloVoice (e, 7);
        e.setParam (kFormantPreserve, 0);
    });
    const double lockC = centroidHz (lockL, from, len, 48000.0, 300, 4000);
    const double freeC = centroidHz (freeL, from, len, 48000.0, 300, 4000);
    EXPECT_LT (std::abs (lockC / inC - 1.0), 0.10) << "in " << inC << " lock " << lockC;
    EXPECT_GT (freeC / lockC, 1.12) << "lock " << lockC << " free " << freeC;
}

TEST (Engine, FormantShiftMovesEnvelope)
{
    auto in = vowelConst (48000.0, 1.5, 147.0);
    const size_t from = 36000, len = 8192;
    auto [base, b2] = render (in, [] (HarmonyEngine& e) { soloVoice (e, 0); });
    auto [up, u2] = render (in, [] (HarmonyEngine& e) {
        soloVoice (e, 0);
        e.setParam (voiceParam (0, kVFormant), 4.0);
    });
    auto [down, d2] = render (in, [] (HarmonyEngine& e) {
        soloVoice (e, 0);
        e.setParam (voiceParam (0, kVFormant), -4.0);
    });
    const double c0 = centroidHz (base, from, len, 48000.0, 300, 4000);
    const double cu = centroidHz (up, from, len, 48000.0, 300, 4000);
    const double cd = centroidHz (down, from, len, 48000.0, 300, 4000);
    EXPECT_GT (cu / c0, 1.08) << c0 << " -> " << cu;
    EXPECT_LT (cd / c0, 0.93) << c0 << " -> " << cd;
    // the pitch itself must not move with the formant shift
    EXPECT_LT (std::abs (cents (medianPitch (up, 48000.0, 24000, up.size ()), 147.0)), 10.0);
}

TEST (Engine, LatencyIsExactAndBypassIsDelayCompensated)
{
    for (double sr : {44100.0, 48000.0, 96000.0})
        for (int q = 0; q < 3; ++q)
        {
            std::vector<float> in (size_t (sr * 0.6), 0.0f);
            const size_t at = size_t (sr * 0.25); // after the bypass ramp has settled
            in[at] = 1.0f;
            RenderOptions o;
            o.sr = sr;
            o.quality = q;
            HarmonyEngine* e = nullptr;
            auto [l, r] = render (in, [] (HarmonyEngine& en) {
                en.setParam (kBypass, 1);
            }, o, &e);
            const int lat = e->latencySamples ();
            EXPECT_EQ (lat, e->activeLatency ());
            EXPECT_FLOAT_EQ (l[at + size_t (lat)], 1.0f) << "sr " << sr << " q" << q;
            EXPECT_FLOAT_EQ (r[at + size_t (lat)], 1.0f);
            double other = 0;
            for (size_t i = at; i < l.size (); ++i)
                if (i != at + size_t (lat))
                    other += std::abs (l[i]);
            EXPECT_LT (other, 1e-6);
            const double ms = 1000.0 * lat / sr;
            EXPECT_LE (ms, q == 0 ? 30.0 : q == 1 ? 60.0 : 120.0) << "latency budget q" << q;
        }
}

TEST (Engine, DryPathAlignedWithLatency)
{
    // voices off, dry at unity, HPF at minimum: output = input delayed by the latency (HPF aside)
    auto in = vowelConst (48000.0, 1.0, 220.0);
    HarmonyEngine* e = nullptr;
    auto [l, r] = render (in, [] (HarmonyEngine& en) {
        for (int v = 0; v < kNumVoices; ++v)
            en.setParam (voiceParam (v, kVEnable), 0);
        en.setParam (kDryHpf, 20);
        en.setParam (kRevAmount, 0);
    }, {}, &e);
    const int lat = e->latencySamples ();
    // the cross-correlation between input and output peaks exactly at the reported latency
    int bestLag = -1;
    double best = -1e30;
    for (int lag = lat - 40; lag <= lat + 40; ++lag)
    {
        double c = 0;
        for (size_t i = 20000; i < in.size (); ++i)
            c += double (l[i]) * in[i - size_t (lag)];
        if (c > best)
            best = c, bestLag = lag;
    }
    EXPECT_EQ (bestLag, lat);
    EXPECT_NEAR (rms (l, 20000, l.size ()), rms (in, 20000 - size_t (lat), in.size () - size_t (lat)), 0.01);
}

TEST (Engine, UnvoicedConsonantsPassThroughVoices)
{
    // a noise burst ("s") must reach the harmony bus as a copy, not be pitch-shifted or dropped
    auto in = noise (48000.0, 1.0, 0.2);
    Svf lp;
    lp.setup (48000.0, Svf::Type::LowPass);
    lp.set (6000.0, 0.7071);
    for (auto& x : in)
        x = lp.process (x);
    HarmonyEngine* e = nullptr;
    auto [l, r] = render (in, [] (HarmonyEngine& en) { soloVoice (en, 7); }, {}, &e);
    const int lat = e->latencySamples ();
    double num = 0, e1 = 0, e2 = 0;
    for (size_t i = 24000; i < in.size (); ++i)
    {
        num += double (l[i]) * in[i - size_t (lat)];
        e1 += double (l[i]) * l[i];
        e2 += double (in[i - size_t (lat)]) * in[i - size_t (lat)];
    }
    const double corr = num / std::sqrt (e1 * e2 + 1e-20);
    EXPECT_GT (corr, 0.9);
    // consonants reach the voice at -3 dB (then the voice level and centre pan apply)
    const double expect = rms (in, 24000, in.size ()) * 0.7 * dbToGain (-4.0f) * std::cos (kPi / 4.0);
    EXPECT_NEAR (rms (l, 24000, l.size ()), expect, expect * 0.15);
}

TEST (Engine, OutputIsDeterministic)
{
    auto in = vowel (48000.0, 1.5, [] (double t) { return 200.0 + 30.0 * std::sin (t * 3.0); });
    auto setup = [] (HarmonyEngine& e) {
        for (int v = 0; v < kNumVoices; ++v)
        {
            e.setParam (voiceParam (v, kVEnable), 1);
            e.setParam (voiceParam (v, kVHumanize), 80);
        }
        e.setParam (kEnsemble, 50);
    };
    auto a = render (in, setup);
    auto b = render (in, setup);
    ASSERT_EQ (a.first.size (), b.first.size ());
    for (size_t i = 0; i < a.first.size (); ++i)
        ASSERT_EQ (a.first[i], b.first[i]) << i;
    // block size must not change the result (offline bounce == real-time render)
    RenderOptions o;
    o.block = 37;
    auto c = render (in, setup, o);
    for (size_t i = 0; i < a.first.size (); ++i)
        ASSERT_EQ (a.first[i], c.first[i]) << i;
}

TEST (Engine, AllSampleRatesAndBlockSizesStayFinite)
{
    for (double sr : {44100.0, 48000.0, 88200.0, 96000.0, 176400.0, 192000.0})
        for (int block : {32, 8192})
        {
            auto in = vowelConst (sr, 0.4, 180.0);
            RenderOptions o;
            o.sr = sr;
            o.block = block;
            o.quality = 2;
            auto [l, r] = render (in, [] (HarmonyEngine& e) {
                for (int v = 0; v < kNumVoices; ++v)
                    e.setParam (voiceParam (v, kVEnable), 1);
                e.setParam (kRevAmount, 60);
            }, o);
            double peak = 0;
            for (size_t i = 0; i < l.size (); ++i)
            {
                ASSERT_TRUE (std::isfinite (l[i]) && std::isfinite (r[i])) << sr << " " << block;
                peak = std::max (peak, double (std::abs (l[i])));
            }
            EXPECT_LT (peak, 2.0);
            EXPECT_GT (peak, 0.01) << sr << " " << block;
        }
}

TEST (Engine, BypassAndParameterJumpsAreClickFree)
{
    const double sr = 48000.0;
    std::vector<float> in (size_t (sr * 1.2));
    for (size_t i = 0; i < in.size (); ++i)
        in[i] = float (0.5 * std::sin (2 * kPi * 220.0 * double (i) / sr));
    auto e = std::make_unique<HarmonyEngine> ();
    e->prepare (sr, 64);
    for (int v = 0; v < kNumVoices; ++v)
        e->setParam (voiceParam (v, kVEnable), 0);
    e->setParam (kRevAmount, 0);
    std::vector<float> l (in.size ()), r (in.size ());
    for (size_t i = 0; i < in.size (); i += 64)
    {
        if (i == size_t (sr * 0.4))
            e->setParam (kBypass, 1);
        if (i == size_t (sr * 0.7))
            e->setParam (kBypass, 0);
        if (i == size_t (sr * 0.9))
            e->setParam (kDryLevel, -30);
        const float* ip[1] = {in.data () + i};
        float* op[2] = {l.data () + i, r.data () + i};
        e->process (ip, 1, op, 2, 64);
    }
    // a 220 Hz sine at 0.5 changes by at most ~0.0145 per sample; allow a little smoothing headroom
    float maxStep = 0.0f;
    for (size_t i = size_t (sr * 0.2); i < l.size (); ++i)
        maxStep = std::max (maxStep, std::abs (l[i] - l[i - 1]));
    EXPECT_LT (maxStep, 0.03f);
}

TEST (Engine, QualitySwitchChangesLatency)
{
    auto e = std::make_unique<HarmonyEngine> ();
    e->prepare (48000.0, 256);
    const int balanced = e->latencySamples ();
    e->setParam (kQuality, 0);
    const int fast = e->latencySamples ();
    EXPECT_LT (fast, balanced);
    std::vector<float> in (48128, 0.0f), l (48128), r (48128); // 188 blocks of 256
    for (size_t i = 0; i + 256 <= in.size (); i += 256)
    {
        const float* ip[1] = {in.data () + i};
        float* op[2] = {l.data () + i, r.data () + i};
        e->process (ip, 1, op, 2, 256);
    }
    EXPECT_EQ (e->activeLatency (), fast);
}

TEST (Engine, MidiFixedNotesSetsAbsolutePitch)
{
    auto in = vowelConst (48000.0, 1.4, midiToHz (60));
    HarmonyEngine* e = nullptr;
    auto [l, r] = render (in, [] (HarmonyEngine& en) {
        soloVoice (en, 0);
        en.setParam (kMidiMode, 2);
        en.noteOn (0, 67, 100);
    }, {}, &e);
    const double got = medianPitch (l, 48000.0, 24000, l.size ());
    EXPECT_LT (std::abs (cents (got, midiToHz (67))), 10.0) << got;
}

TEST (Engine, MidiModeWithoutNotesIsSilent)
{
    auto in = vowelConst (48000.0, 1.0, 220.0);
    auto [l, r] = render (in, [] (HarmonyEngine& en) {
        soloVoice (en, 4);
        en.setParam (kMidiMode, 1);
    });
    EXPECT_LT (rms (l, 24000, l.size ()), 1e-4);
}

TEST (Engine, AutoKeyDetectionDrivesDiatonicVoices)
{
    // sing a G major melody, then hold B: a diatonic third above B in G major is D (3 st)
    std::vector<float> in;
    const int melody[] = {67, 71, 74, 72, 71, 69, 67, 66, 67, 74, 71, 67};
    for (int rep = 0; rep < 2; ++rep)
        for (int n : melody)
        {
            auto seg = vowelConst (48000.0, 0.3, midiToHz (n));
            in.insert (in.end (), seg.begin (), seg.end ());
        }
    auto tail = vowelConst (48000.0, 1.0, midiToHz (71));
    in.insert (in.end (), tail.begin (), tail.end ());
    HarmonyEngine* e = nullptr;
    auto [l, r] = render (in, [] (HarmonyEngine& en) {
        soloVoice (en, 0, true, 2);
        en.setParam (kAutoKey, 1);
        en.setParam (kKeyRoot, 1); // wrong manual key, must be overridden by detection
    }, {}, &e);
    EXPECT_EQ (e->keyDetector ().current ().root, 7);
    EXPECT_EQ (e->effectiveRootNow (), 7);
    EXPECT_NEAR (e->voiceSemitones (0), 3.0, 0.05);
}
