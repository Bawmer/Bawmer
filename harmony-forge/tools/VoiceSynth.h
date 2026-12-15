// HarmonyForge developer tool — a source-filter singing voice synthesizer.
//
// It exists to make realistic test and demo material without shipping recorded audio: a sung
// phrase with lyrics, in a chosen voice type, which can then be fed through the plug-in.
// It is NOT part of the plug-in and is not compiled into it.
//
// Source: the Liljencrants-Fant (LF) model of the glottal flow derivative, shaped by one
//   parameter Rd that runs from a pressed, bright voice to a lax, breathy one. Pitch carries
//   vibrato, cycle-to-cycle jitter and a slow drift; amplitude carries shimmer. Aspiration
//   noise is modulated by the glottal cycle, as it is in a real larynx.
// Filter: a cascade of five Klatt resonators holding the vowel's formants, with the whole set
//   scaled by vocal-tract length (that, more than pitch, is what makes a bass sound different
//   from a soprano). A peaking resonance near 3 kHz adds the "singer's formant" ring that
//   trained voices have. Consonants move the same formants to their own targets and swap the
//   excitation for shaped noise, so coarticulation comes out for free.
// Output: the LF model already produces the flow *derivative*, so no separate lip-radiation
//   differentiator is needed. Everything runs at 2x and is decimated with a windowed-sinc FIR.
//
// References: Fant, Liljencrants & Lin (1985) for the source model; Klatt (1980) for the
// resonator form and the consonant targets; Sundberg, "The Science of the Singing Voice" (1987)
// for the singer's formant and formant tuning.
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>
#include <vector>

namespace hfsynth {

constexpr double kPi = 3.14159265358979323846;

inline double midiToHz (double m) { return 440.0 * std::pow (2.0, (m - 69.0) / 12.0); }
inline double dbToGain (double db) { return std::pow (10.0, db / 20.0); }

// ---- deterministic noise ---------------------------------------------------------------
class Rng
{
public:
    explicit Rng (uint32_t seed = 1) { reseed (seed); }
    void reseed (uint32_t seed)
    {
        uint64_t z = uint64_t (seed) + 0x9E3779B97F4A7C15ull;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
        s = uint32_t (z ^ (z >> 31));
        if (s == 0)
            s = 0x6D2B79F5u;
    }
    uint32_t next ()
    {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        return s;
    }
    double uniform () { return double (next () >> 8) * (1.0 / 16777216.0); }
    double bipolar () { return uniform () * 2.0 - 1.0; }
    // approximately gaussian, cheap
    double gauss () { return (uniform () + uniform () + uniform () - 1.5) * 1.1547; }

private:
    uint32_t s = 1;
};

// ---- two-pole resonator (Klatt form: unity gain at DC) ----------------------------------
struct Resonator
{
    double a = 1, b = 0, c = 0, y1 = 0, y2 = 0;
    void set (double freq, double bw, double sr)
    {
        freq = std::clamp (freq, 20.0, sr * 0.48);
        bw = std::clamp (bw, 10.0, sr * 0.3);
        const double r = std::exp (-kPi * bw / sr);
        c = -r * r;
        b = 2.0 * r * std::cos (2.0 * kPi * freq / sr);
        a = 1.0 - b - c;
    }
    double process (double x)
    {
        const double y = a * x + b * y1 + c * y2;
        y2 = y1;
        y1 = y;
        return y;
    }
    void reset () { y1 = y2 = 0; }
};

// ---- peaking EQ (singer's formant) ------------------------------------------------------
struct Peaking
{
    double b0 = 1, b1 = 0, b2 = 0, a1 = 0, a2 = 0, x1 = 0, x2 = 0, y1 = 0, y2 = 0;
    void set (double freq, double q, double gainDb, double sr)
    {
        const double A = std::pow (10.0, gainDb / 40.0);
        const double w = 2.0 * kPi * std::clamp (freq, 20.0, sr * 0.45) / sr;
        const double alpha = std::sin (w) / (2.0 * q);
        const double cw = std::cos (w);
        const double a0 = 1.0 + alpha / A;
        b0 = (1.0 + alpha * A) / a0;
        b1 = (-2.0 * cw) / a0;
        b2 = (1.0 - alpha * A) / a0;
        a1 = (-2.0 * cw) / a0;
        a2 = (1.0 - alpha / A) / a0;
    }
    double process (double x)
    {
        const double y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x;
        y2 = y1;
        y1 = y;
        return y;
    }
};

struct OnePole
{
    double a = 0.01, z = 0;
    void setTime (double ms, double sr) { a = 1.0 - std::exp (-1.0 / (sr * ms * 0.001)); }
    double process (double x) { return z += a * (x - z); }
    void snap (double x) { z = x; }
};

// ---- LF glottal flow derivative ---------------------------------------------------------
// Shape is defined on a normalised cycle t in [0,1); scaling to the real period is just the
// phase increment, so the solve below happens once per voice, not per sample.
class LfShape
{
public:
    void set (double Rd)
    {
        Rd = std::clamp (Rd, 0.3, 2.7);
        const double Ra = (-1.0 + 4.8 * Rd) / 100.0;
        const double Rk = (22.4 + 11.8 * Rd) / 100.0;
        double Rg = (Rk / 4.0) * (0.5 + 1.2 * Rk) / (0.11 * Rd - Ra * (0.5 + 1.2 * Rk));
        if (!(Rg > 0.1) || !std::isfinite (Rg))
            Rg = 1.0;
        Tp = std::clamp (1.0 / (2.0 * Rg), 0.05, 0.85);
        Te = std::clamp (Tp * (1.0 + Rk), Tp + 1e-3, 0.95);
        Ta = std::clamp (Ra, 1e-4, 0.3);
        wg = kPi / Tp;
        sinTe = std::sin (wg * Te);
        if (std::abs (sinTe) < 1e-6)
            sinTe = sinTe < 0 ? -1e-6 : 1e-6;

        // return-phase decay: eps*Ta = 1 - exp(-eps*(1-Te))
        eps = 1.0 / Ta;
        for (int i = 0; i < 200; ++i)
        {
            const double next = (1.0 - std::exp (-eps * (1.0 - Te))) / Ta;
            if (std::abs (next - eps) < 1e-12 * std::max (1.0, eps))
            {
                eps = next;
                break;
            }
            eps = next;
        }

        // alpha so that the derivative integrates to zero over the cycle (flow closes)
        const double closing = areaReturn ();
        double lo = -50.0, hi = 500.0;
        double flo = areaOpen (lo) + closing, fhi = areaOpen (hi) + closing;
        if (flo * fhi > 0.0)
        {
            alpha = 0.0; // no bracket: fall back to an unmodulated open phase
        }
        else
        {
            for (int i = 0; i < 100; ++i)
            {
                const double mid = 0.5 * (lo + hi);
                const double fm = areaOpen (mid) + closing;
                if ((fm < 0.0) == (flo < 0.0))
                {
                    lo = mid;
                    flo = fm;
                }
                else
                {
                    hi = mid;
                    fhi = fm;
                }
            }
            (void) fhi;
            alpha = 0.5 * (lo + hi);
        }
    }

    // normalised derivative: smoothly positive while the glottis opens, -1 at the closure
    double operator() (double t) const
    {
        if (t < 0.0 || t >= 1.0)
            return 0.0;
        if (t < Te)
            return -std::exp (alpha * (t - Te)) * std::sin (wg * t) / sinTe;
        return -(1.0 / (eps * Ta)) * (std::exp (-eps * (t - Te)) - std::exp (-eps * (1.0 - Te)));
    }

    double openQuotient () const { return Te; }

private:
    double areaOpen (double a) const
    {
        const double d = a * a + wg * wg;
        // factored so that exp() cannot overflow for large positive alpha
        const double num = (a * sinTe - wg * std::cos (wg * Te)) + wg * std::exp (-a * Te);
        return -num / (sinTe * d);
    }
    double areaReturn () const
    {
        const double x = 1.0 - Te;
        const double e = std::exp (-eps * x);
        return -(1.0 / (eps * Ta)) * ((1.0 - e) / eps - x * e);
    }

    double Tp = 0.45, Te = 0.6, Ta = 0.01, wg = 0, sinTe = -1, eps = 100, alpha = 0;
};

// ---- phonetics --------------------------------------------------------------------------
// A tract of length L resonates near (2n-1)c/4L, i.e. roughly every 1 kHz for an adult. Seven
// formants carry the spectrum past 6 kHz; stopping at F5 leaves the voice audibly dull, which is
// why Klatt's synthesizer adds a higher-pole correction for the resonances it does not model.
struct Articulation
{
    double f[9] {500, 1500, 2500, 3400, 4500, 5500, 6500, 7500, 8500};
    double bwScale = 1.0; // extra damping (nasals and laterals lose more energy)
    double voiced = 1.0;  // glottal excitation level
    double noise = 0.0;   // fricative noise level
    double noiseHz = 3000.0, noiseQ = 2.0; // noise shaping before the tract
    double level = 1.0;   // segment loudness
    bool closure = false; // plosive silence
};

// Reference values for an adult male tract; scaled per voice type. Vowel formants after
// Peterson & Barney / Klatt, consonant targets after Klatt (1980).
inline Articulation vowel (const std::string& v)
{
    Articulation a;
    auto set = [&a] (double f1, double f2, double f3, double f4, double f5) {
        a.f[0] = f1;
        a.f[1] = f2;
        a.f[2] = f3;
        a.f[3] = f4;
        a.f[4] = f5;
        // the tract keeps resonating roughly every kHz; truncating the ladder leaves a cliff
        for (int k = 5; k < 9; ++k)
            a.f[k] = f5 + 1000.0 * (k - 4);
    };
    if (v == "aa") set (730, 1090, 2440, 3400, 4500);       // father
    else if (v == "ae") set (660, 1720, 2410, 3300, 4500);  // bat
    else if (v == "ah") set (640, 1190, 2390, 3400, 4500);  // but
    else if (v == "ao") set (570, 840, 2410, 3300, 4500);   // bought
    else if (v == "eh") set (530, 1840, 2480, 3500, 4500);  // bed
    else if (v == "er") set (490, 1350, 1690, 3300, 4500);  // bird
    else if (v == "ih") set (390, 1990, 2550, 3500, 4500);  // bit
    else if (v == "iy") set (270, 2290, 3010, 3700, 4500);  // beet
    else if (v == "ow") set (490, 910, 2300, 3300, 4500);   // boat
    else if (v == "uw") set (300, 870, 2240, 3200, 4500);   // boot
    else set (640, 1190, 2390, 3400, 4500);
    return a;
}

// Consonants. `follow` is the vowel they lead into, used for targets that depend on context.
inline Articulation consonant (const std::string& c, const Articulation& follow)
{
    Articulation a = follow;
    a.voiced = 0.0;
    a.noise = 0.0;
    a.level = 1.0;
    auto set = [&a] (double f1, double f2, double f3) {
        a.f[0] = f1;
        a.f[1] = f2;
        a.f[2] = f3;
    };
    if (c == "m") { set (250, 1100, 2200); a.voiced = 0.75; a.level = 0.55; a.bwScale = 1.8; }
    else if (c == "n") { set (250, 1700, 2600); a.voiced = 0.75; a.level = 0.55; a.bwScale = 1.8; }
    else if (c == "ng") { set (250, 2300, 2800); a.voiced = 0.7; a.level = 0.5; a.bwScale = 1.9; }
    else if (c == "l") { set (360, 1300, 2700); a.voiced = 0.9; a.level = 0.8; a.bwScale = 1.3; }
    else if (c == "r") { set (310, 1060, 1380); a.voiced = 0.95; a.level = 0.9; }
    else if (c == "w") { set (300, 610, 2200); a.voiced = 0.9; a.level = 0.8; }
    else if (c == "y") { set (270, 2300, 3000); a.voiced = 0.9; a.level = 0.8; }
    else if (c == "h") { a.voiced = 0.08; a.noise = 0.5; a.noiseHz = 1400; a.noiseQ = 0.7; a.level = 0.5; }
    else if (c == "s") { a.noise = 1.0; a.noiseHz = 6200; a.noiseQ = 3.5; a.level = 0.5; }
    else if (c == "sh") { a.noise = 1.0; a.noiseHz = 2900; a.noiseQ = 2.0; a.level = 0.6; }
    else if (c == "f") { a.noise = 0.55; a.noiseHz = 1800; a.noiseQ = 0.8; a.level = 0.35; }
    else if (c == "th") { a.noise = 0.45; a.noiseHz = 2000; a.noiseQ = 0.9; a.level = 0.3; }
    else if (c == "z") { a.noise = 0.8; a.noiseHz = 5600; a.noiseQ = 3.0; a.voiced = 0.5; a.level = 0.45; }
    else if (c == "v") { a.noise = 0.45; a.noiseHz = 1800; a.noiseQ = 0.8; a.voiced = 0.6; a.level = 0.4; }
    else if (c == "dh") { a.noise = 0.35; a.noiseHz = 1900; a.noiseQ = 0.9; a.voiced = 0.65; a.level = 0.45; }
    else { a.level = 1.0; } // unknown: pass through
    return a;
}

inline bool isPlosive (const std::string& c)
{
    return c == "k" || c == "t" || c == "p" || c == "g" || c == "d" || c == "b";
}
inline bool isVoicedPlosive (const std::string& c) { return c == "g" || c == "d" || c == "b"; }

// Burst spectrum of a plosive release.
inline Articulation plosiveBurst (const std::string& c, const Articulation& follow)
{
    Articulation a = follow;
    a.voiced = isVoicedPlosive (c) ? 0.3 : 0.0;
    a.noise = 1.0;
    a.level = 0.5;
    if (c == "t" || c == "d") { a.noiseHz = 4000; a.noiseQ = 1.5; }
    else if (c == "k" || c == "g") { a.noiseHz = 1900; a.noiseQ = 2.5; }
    else { a.noiseHz = 900; a.noiseQ = 1.0; a.level = 0.35; } // p / b
    return a;
}

// ---- voices -----------------------------------------------------------------------------
enum class VoiceType { Bass, Baritone, Tenor, Alto, Soprano };

struct VoiceConfig
{
    VoiceType type = VoiceType::Baritone;
    double tract = 1.0;          // vocal-tract length scale (formant multiplier)
    double rd = 1.1;             // LF shape: 0.5 pressed .. 2.2 breathy
    double breath = 0.05;        // aspiration level
    double vibRate = 5.5, vibDepth = 0.35; // Hz, semitones peak
    double jitter = 0.0035, shimmer = 0.045;
    double singerHz = 2700.0, singerGainDb = 7.0, singerQ = 4.5;
    double tiltDb = 0.0;         // extra spectral tilt (negative = darker)
    bool formantTuning = false;  // raise F1 to meet F0 on high notes (female technique)
    uint32_t seed = 1;
    std::string name = "voice";
};

inline VoiceConfig voicePreset (VoiceType t, uint32_t seed = 1)
{
    VoiceConfig v;
    v.type = t;
    v.seed = seed;
    switch (t)
    {
        case VoiceType::Bass:
            v.tract = 1.07; v.rd = 1.45; v.breath = 0.04; v.vibRate = 5.0; v.vibDepth = 0.28;
            v.singerHz = 2350; v.singerGainDb = 6.0; v.tiltDb = -2.0; v.name = "bass";
            break;
        case VoiceType::Baritone:
            v.tract = 1.00; v.rd = 1.05; v.breath = 0.05; v.vibRate = 5.4; v.vibDepth = 0.34;
            v.singerHz = 2600; v.singerGainDb = 7.5; v.name = "baritone";
            break;
        case VoiceType::Tenor:
            v.tract = 0.95; v.rd = 0.85; v.breath = 0.05; v.vibRate = 5.9; v.vibDepth = 0.40;
            v.singerHz = 2850; v.singerGainDb = 8.5; v.tiltDb = 1.0; v.name = "tenor";
            break;
        case VoiceType::Alto:
            v.tract = 0.88; v.rd = 1.30; v.breath = 0.08; v.vibRate = 5.6; v.vibDepth = 0.36;
            v.singerHz = 3000; v.singerGainDb = 5.5; v.formantTuning = true; v.name = "alto";
            break;
        case VoiceType::Soprano:
            v.tract = 0.82; v.rd = 1.65; v.breath = 0.11; v.vibRate = 6.1; v.vibDepth = 0.46;
            v.singerHz = 3200; v.singerGainDb = 4.5; v.tiltDb = -1.0; v.formantTuning = true;
            v.name = "soprano";
            break;
    }
    return v;
}

// ---- score ------------------------------------------------------------------------------
struct Syllable
{
    std::string onset;  // consonant before the vowel ("" for none)
    std::string vowel;  // vowel id, see vowel()
    std::string coda;   // consonant after the vowel ("" for none)
    double midi = 60.0;
    double beats = 1.0;
    double accent = 1.0; // relative loudness
    bool legatoToNext = true;
};

struct Score
{
    std::vector<Syllable> syllables;
    double bpm = 76.0;
    double leadInBeats = 0.5;
    double tailBeats = 2.0;
    double totalBeats () const
    {
        double b = leadInBeats + tailBeats;
        for (const auto& s : syllables)
            b += s.beats;
        return b;
    }
};

// ---- the synthesizer --------------------------------------------------------------------
class SingingVoice
{
public:
    static constexpr int kOversample = 2;
    static constexpr int kFormants = 9;

    SingingVoice (VoiceConfig cfg, double outRate) : v (cfg), sr (outRate * kOversample), rng (cfg.seed)
    {
        lf.set (v.rd);
        singers.set (v.singerHz * v.tract, v.singerQ, v.singerGainDb, sr);
        airHp.set (5000.0, 0.7, 0.0, sr);
        tilt.set (900.0, 0.7, v.tiltDb, sr);
        for (int i = 0; i < kFormants; ++i)
            fSm[i].setTime (14.0, sr);
        bwScaleSm.setTime (14.0, sr);
        bwScaleSm.snap (1.0);
        // A shorter tract radiates and absorbs relatively more, so its formants are wider.
        tractDamping = 1.0 + 0.30 * (1.0 / v.tract - 1.0);
        voicedSm.setTime (6.0, sr);
        noiseSm.setTime (4.0, sr);
        levelSm.setTime (8.0, sr);
        f0Sm.setTime (55.0, sr); // portamento
        buildDecimator ();
    }

    std::vector<float> render (const Score& score)
    {
        const double spb = 60.0 / score.bpm;
        const size_t total = size_t ((score.totalBeats () * spb) * sr) + 16;
        std::vector<double> buf (total, 0.0);

        // lay the syllables out on a timeline of articulation segments
        struct Seg
        {
            double start, end;
            Articulation art;
            double midi;
            bool sounding;
        };
        std::vector<Seg> segs;
        double t = score.leadInBeats * spb;
        const double phraseStart = t;
        double phraseEnd = t;

        for (size_t i = 0; i < score.syllables.size (); ++i)
        {
            const Syllable& s = score.syllables[i];
            const double dur = s.beats * spb;
            const Articulation vo = vowel (s.vowel);
            double cursor = t;
            const double end = t + dur;

            if (!s.onset.empty ())
            {
                if (isPlosive (s.onset))
                {
                    // closure, then a short burst, then into the vowel
                    const double closeDur = std::min (0.045, dur * 0.25);
                    const double burstDur = std::min (0.012, dur * 0.1);
                    Articulation sil = vo;
                    sil.voiced = 0;
                    sil.noise = 0;
                    sil.closure = true;
                    segs.push_back ({cursor, cursor + closeDur, sil, s.midi, false});
                    cursor += closeDur;
                    segs.push_back ({cursor, cursor + burstDur, plosiveBurst (s.onset, vo), s.midi, true});
                    cursor += burstDur;
                }
                else
                {
                    const double cDur = std::min (s.onset == "h" ? 0.065 : 0.075, dur * 0.35);
                    segs.push_back ({cursor, cursor + cDur, consonant (s.onset, vo), s.midi, true});
                    cursor += cDur;
                }
            }

            double codaDur = 0.0;
            if (!s.coda.empty ())
                codaDur = std::min (0.09, (end - cursor) * 0.4);

            Articulation sung = vo;
            sung.level = s.accent;
            segs.push_back ({cursor, end - codaDur, sung, s.midi, true});

            if (codaDur > 0.0)
            {
                Articulation co = consonant (s.coda, vo);
                co.level *= s.accent;
                segs.push_back ({end - codaDur, end, co, s.midi, true});
            }
            phraseEnd = end;
            t = end;
        }

        // ---- per-sample synthesis
        double phase = 0.0, vibPhase = 0.0, driftPhase = rng.uniform ();
        double periodJitter = 0.0, periodShimmer = 1.0;
        double lastPhase = 0.0;
        size_t segIdx = 0;
        bool started = false;
        double noiseState = 0.0;
        Resonator noiseBp;
        double curNoiseHz = 3000.0;

        for (size_t n = 0; n < total; ++n)
        {
            const double now = double (n) / sr;

            while (segIdx + 1 < segs.size () && now >= segs[segIdx].end)
                ++segIdx;
            const bool inPhrase = !segs.empty () && now >= segs.front ().start && now < segs.back ().end;
            const Seg* seg = segs.empty () ? nullptr : &segs[std::min (segIdx, segs.size () - 1)];

            // ---- targets
            Articulation art = seg ? seg->art : Articulation {};
            double targetMidi = seg ? seg->midi : 60.0;
            double gate = (inPhrase && seg && !seg->art.closure) ? 1.0 : 0.0;

            // phrase envelope: fade in at the first onset, release at the end
            double env = 1.0;
            if (now < phraseStart)
                env = 0.0;
            else if (now < phraseStart + 0.03)
                env = (now - phraseStart) / 0.03;
            if (now > phraseEnd)
                env = std::max (0.0, 1.0 - (now - phraseEnd) / 0.28);

            // ---- pitch
            double f0 = midiToHz (targetMidi);
            const double f0Smooth = f0Sm.process (f0);
            // vibrato grows in after the note settles, as a singer's does
            const double noteAge = seg ? (now - seg->start) : 0.0;
            const double vibGain = 1.0 - std::exp (-std::max (0.0, noteAge - 0.12) / 0.30);
            vibPhase += v.vibRate / sr;
            vibPhase -= std::floor (vibPhase);
            driftPhase += 0.37 / sr;
            driftPhase -= std::floor (driftPhase);
            const double vib = v.vibDepth * vibGain * std::sin (2.0 * kPi * vibPhase);
            const double drift = 0.06 * std::sin (2.0 * kPi * driftPhase);
            // a short scoop up into the first note of the phrase
            double scoop = 0.0;
            if (now < phraseStart + 0.11)
                scoop = -0.45 * (1.0 - std::clamp ((now - phraseStart) / 0.11, 0.0, 1.0));
            const double f0Now = f0Smooth * std::pow (2.0, (vib + drift + scoop + periodJitter) / 12.0);

            // ---- glottal cycle
            phase += f0Now / sr;
            if (phase >= 1.0)
            {
                phase -= std::floor (phase);
                // new period: refresh jitter and shimmer
                periodJitter = 0.75 * periodJitter + v.jitter * 12.0 * rng.gauss () * 0.25;
                periodShimmer = 1.0 + v.shimmer * rng.gauss () * 0.5;
            }
            if (!started && gate > 0.0)
            {
                started = true;
                phase = 0.0;
            }
            const double src = lf (phase) * periodShimmer;
            // aspiration is strongest while the glottis is open
            const double openness = phase < lf.openQuotient () ? std::sin (kPi * phase / lf.openQuotient ()) : 0.0;
            lastPhase = phase;
            (void) lastPhase;

            // ---- excitation mix
            const double voicedAmt = voicedSm.process (art.voiced);
            const double noiseAmt = noiseSm.process (art.noise);
            const double level = levelSm.process (art.level);

            if (std::abs (art.noiseHz - curNoiseHz) > 1.0)
            {
                curNoiseHz = art.noiseHz;
                noiseBp.set (curNoiseHz, curNoiseHz / std::max (0.3, art.noiseQ), sr);
            }
            const double white = rng.gauss () * 0.35;
            noiseState = noiseBp.process (white);
            const double aspiration = white * v.breath * (0.35 + 0.65 * openness);

            double exc = src * voicedAmt + aspiration * voicedAmt + noiseState * noiseAmt * 2.2;
            exc *= level * env * gate;

            // ---- vocal tract
            double f1 = art.f[0] * v.tract;
            if (v.formantTuning && f0Now > f1 * 0.95)
                f1 = f0Now * 1.02; // keep F1 at or above F0, as high sopranos do
            double fv[kFormants];
            fv[0] = f1;
            for (int i = 1; i < kFormants; ++i)
                fv[i] = art.f[i] * v.tract;
            // Formant bandwidth grows with formant frequency (Klatt 1980, Fant): a fixed
            // bandwidth makes F1 far too resonant and starves the fundamental.
            static const double bwBase[kFormants] = {45.0,  55.0,  85.0,  130.0, 160.0,
                                                     200.0, 240.0, 280.0, 320.0};
            static const double bwSlope[kFormants] = {0.055, 0.045, 0.045, 0.040, 0.040,
                                                     0.040, 0.040, 0.040, 0.040};
            const double damp = bwScaleSm.process (art.bwScale) * tractDamping;
            double y = exc;
            for (int i = 0; i < kFormants; ++i)
            {
                const double ff = fSm[i].process (fv[i]);
                res[i].set (ff, (bwBase[i] + bwSlope[i] * ff) * damp, sr);
                y = res[i].process (y);
            }
            y = singers.process (y);
            if (std::abs (v.tiltDb) > 0.01)
                y = tilt.process (y);
            // turbulence at the lips and teeth bypasses most of the tract
            airZ += 0.35 * (white - airZ);
            y += (white - airZ) * v.breath * 0.55 * voicedAmt * level * env * gate;

            buf[n] = y;
        }

        return decimate (buf);
    }

private:
    void buildDecimator ()
    {
        const int N = 63;
        fir.assign (size_t (N), 0.0);
        const double fc = 0.225; // cycles/sample at 2x: 21.6 kHz, just under the output Nyquist
        double sum = 0.0;
        for (int i = 0; i < N; ++i)
        {
            const double x = double (i) - (N - 1) / 2.0;
            const double s = x == 0.0 ? 2.0 * fc : std::sin (2.0 * kPi * fc * x) / (kPi * x);
            // Blackman window
            const double w = 0.42 - 0.5 * std::cos (2.0 * kPi * i / (N - 1)) +
                             0.08 * std::cos (4.0 * kPi * i / (N - 1));
            fir[size_t (i)] = s * w;
            sum += fir[size_t (i)];
        }
        for (auto& h : fir)
            h /= sum;
    }

    std::vector<float> decimate (const std::vector<double>& in) const
    {
        const int N = int (fir.size ());
        const size_t outN = in.size () / kOversample;
        std::vector<float> out (outN, 0.0f);
        for (size_t i = 0; i < outN; ++i)
        {
            const long centre = long (i) * kOversample;
            double acc = 0.0;
            for (int k = 0; k < N; ++k)
            {
                const long idx = centre + k - (N - 1) / 2;
                if (idx >= 0 && idx < long (in.size ()))
                    acc += fir[size_t (k)] * in[size_t (idx)];
            }
            out[i] = float (acc);
        }
        return out;
    }

    VoiceConfig v;
    double sr;
    Rng rng;
    LfShape lf;
    Resonator res[kFormants];
    Peaking singers, tilt, airHp;
    double airZ = 0.0;
    OnePole fSm[kFormants], bwScaleSm, voicedSm, noiseSm, levelSm, f0Sm;
    double tractDamping = 1.0;
    std::vector<double> fir;
};

// ---- utilities --------------------------------------------------------------------------
inline double peakOf (const std::vector<float>& x)
{
    double p = 0.0;
    for (float s : x)
        p = std::max (p, double (std::abs (s)));
    return p;
}

inline void normalize (std::vector<float>& x, double targetPeak)
{
    const double p = peakOf (x);
    if (p < 1e-9)
        return;
    const double g = targetPeak / p;
    for (auto& s : x)
        s = float (s * g);
}

} // namespace hfsynth
