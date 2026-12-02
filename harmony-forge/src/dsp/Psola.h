// HarmonyForge — real-time TD-PSOLA pitch shifting with formant preservation.
//
// Analysis: the mono source is kept in a ring buffer. Pitch marks (one per glottal period)
// are placed at the period given by the pitch tracker and refined to the positive peak of a
// low-passed copy of the signal, so marks stay phase-consistent from period to period.
// In unvoiced regions marks are placed on a fixed 4 ms grid and flagged unvoiced.
//
// Synthesis (one PsolaVoice per harmony voice): synthesis marks are spaced by the analysis
// period divided by the pitch ratio. At each synthesis mark a two-period Hann-windowed grain
// is cut around the analysis mark nearest the corresponding analysis time and overlap-added.
// Because each grain keeps its own spectral envelope, the fundamental changes while the
// formants stay put (formant preservation). A formant shift resamples the grain by a factor,
// which moves the envelope independently of the pitch. Unvoiced grains are taken at exactly
// the analysis time with a constant hop, which reproduces the input (consonants pass through).
#pragma once

#include "DspCommon.h"
#include "../analysis/PitchTracker.h"

#include <array>
#include <cstdint>
#include <vector>

namespace hf {

struct PitchMark
{
    int64_t pos = 0;
    float period = 0.0f; // samples
    bool voiced = false;
};

struct QualityConfig
{
    double minF0;     // lowest F0 the tracker/marker handle
    double lhMaxMs;   // maximum grain half-length
    double windowMs;  // pitch-tracker window
    bool cubic;       // grain interpolation
};

inline QualityConfig qualityConfig (Quality q)
{
    switch (q)
    {
        case Quality::Fast: return {85.0, 1000.0 / 85.0, 2000.0 / 85.0, false};
        case Quality::High: return {50.0, 50.0, 60.0, true};
        default: return {60.0, 25.0, 34.0, true};
    }
}

// Total processing latency in samples for a quality mode (dry path is delayed by the same).
inline int latencyFor (Quality q, double sr)
{
    QualityConfig c = qualityConfig (q);
    double ms = std::max (2.0 * c.lhMaxMs, c.lhMaxMs + 0.5 * c.windowMs) + 1.0;
    return int (std::ceil (ms * 0.001 * sr)) + 2;
}

class AnalysisBuffer
{
public:
    static constexpr int kMarkRing = 4096;

    void prepare (double sampleRate)
    {
        sr = sampleRate;
        // big enough for the High-quality latency + grain reach at this rate
        int need = int (sr * 0.40);
        size = nextPow2 (uint32_t (need));
        mask = size - 1;
        buf.assign (size, 0.0f);
        lp.assign (size, 0.0f);
        lpf1.setup (sr, Svf::Type::LowPass);
        lpf2.setup (sr, Svf::Type::LowPass);
        lpf1.set (900.0, 0.6);
        lpf2.set (900.0, 0.6);
        unvoicedHop = float (std::lround (sr * 0.004));
        reset ();
    }

    void setRange (double minF0, double maxF0 = 1200.0)
    {
        maxPeriod = float (sr / minF0);
        minPeriod = float (sr / maxF0);
    }

    void reset ()
    {
        std::fill (buf.begin (), buf.end (), 0.0f);
        std::fill (lp.begin (), lp.end (), 0.0f);
        lpf1.reset ();
        lpf2.reset ();
        count = 0;
        markCount = 0;
        marks.fill (PitchMark {});
        // seed one mark at time 0 so extension has an anchor
        marks[0] = {0, unvoicedHop, false};
        markCount = 1;
    }

    void push (float x)
    {
        buf[size_t (count & mask)] = x;
        lp[size_t (count & mask)] = lpf2.process (lpf1.process (x));
        ++count;
    }

    // Extend the mark list as far as the input and the pitch analysis allow.
    void extendMarks (const PitchTracker& tracker)
    {
        if (tracker.frames_produced () == 0)
            return;
        const int64_t newest = count - 1;
        const int64_t trackerEdge = tracker.latest ().time;
        for (int guard = 0; guard < 64; ++guard)
        {
            const PitchMark& last = marks[size_t ((markCount - 1) % kMarkRing)];
            PitchFrame f = tracker.at (last.pos);
            bool voiced = f.voiced && f.f0 > 0.0f;
            float P = voiced ? std::clamp (float (sr / f.f0), minPeriod, maxPeriod) : unvoicedHop;
            int64_t cand = last.pos + int64_t (std::lround (P));
            if (cand > trackerEdge + int64_t (P))
                return; // pitch not known that far yet
            PitchMark m;
            m.period = P;
            m.voiced = voiced;
            if (voiced)
            {
                int64_t r = std::max<int64_t> (2, int64_t (P * 0.25f));
                int64_t half = int64_t (P * 0.5f);
                if (cand + r + half > newest)
                    return;
                if (last.voiced)
                {
                    // align with the previous period: maximise the normalised cross-correlation
                    // of one period of the low-passed signal around the previous mark. The data
                    // is copied to contiguous scratch buffers so the inner loop vectorises, and
                    // the candidate window energy is updated incrementally.
                    const int64_t rs = std::max<int64_t> (2, int64_t (P * 0.125f));
                    const int L = int (2 * half + 1);
                    const int span = L + int (2 * rs);
                    if (span > kScratch)
                        return;
                    float* ref = scratchRef.data ();
                    float* reg = scratchReg.data ();
                    double e1 = 0.0;
                    for (int k = 0; k < L; ++k)
                    {
                        ref[k] = lp[size_t ((last.pos - half + k) & mask)];
                        e1 += double (ref[k]) * ref[k];
                    }
                    const int64_t base = cand - rs - half;
                    for (int k = 0; k < span; ++k)
                        reg[k] = lp[size_t ((base + k) & mask)];
                    double e2 = 0.0;
                    for (int k = 0; k < L; ++k)
                        e2 += double (reg[k]) * reg[k];
                    int bestOff = int (rs);
                    double bv = -2.0;
                    for (int off = 0; off <= int (2 * rs); ++off)
                    {
                        const float* w = reg + off;
                        float a0 = 0.0f, a1 = 0.0f, a2 = 0.0f, a3 = 0.0f;
                        int k = 0;
                        for (; k + 4 <= L; k += 4)
                        {
                            a0 += ref[k] * w[k];
                            a1 += ref[k + 1] * w[k + 1];
                            a2 += ref[k + 2] * w[k + 2];
                            a3 += ref[k + 3] * w[k + 3];
                        }
                        for (; k < L; ++k)
                            a0 += ref[k] * w[k];
                        const double num = double ((a0 + a1) + (a2 + a3));
                        const double ncc = num / std::sqrt (e1 * std::max (e2, 0.0) + 1e-20);
                        if (ncc > bv)
                            bv = ncc, bestOff = off;
                        // slide the energy window by one sample
                        e2 += double (w[L]) * w[L] - double (w[0]) * w[0];
                    }
                    m.pos = cand - rs + bestOff;
                }
                else
                {
                    // voiced onset: anchor on the strongest positive peak
                    int64_t lo = std::max (last.pos + int64_t (minPeriod), cand - int64_t (P * 0.5f));
                    int64_t best = cand;
                    float bv = -1e30f;
                    for (int64_t t = lo; t <= cand + r; ++t)
                    {
                        float v = lp[size_t (t & mask)];
                        if (v > bv)
                            bv = v, best = t;
                    }
                    m.pos = best;
                }
            }
            else
            {
                if (cand > newest)
                    return;
                m.pos = cand;
            }
            if (m.pos <= last.pos)
                m.pos = last.pos + 1;
            marks[size_t (markCount % kMarkRing)] = m;
            ++markCount;
        }
    }

    int64_t samples () const { return count; }
    int64_t numMarks () const { return markCount; }
    int64_t oldestMark () const { return std::max<int64_t> (0, markCount - kMarkRing + 8); }
    const PitchMark& mark (int64_t i) const { return marks[size_t (i % kMarkRing)]; }

    float at (int64_t t) const { return (t < 0 || t >= count || count - t > int64_t (size)) ? 0.0f : buf[size_t (t & mask)]; }
    float atUnchecked (int64_t t) const { return buf[size_t (t & mask)]; }

    // caller guarantees t-1 .. t+2 lie within the stored history (true for all grain reads)
    float interp (double t, bool cubic) const
    {
        double fl = std::floor (t);
        int64_t i = int64_t (fl);
        float f = float (t - fl);
        if (i < 1)
            return 0.0f;
        if (!cubic)
            return atUnchecked (i) + f * (atUnchecked (i + 1) - atUnchecked (i));
        float ym1 = atUnchecked (i - 1), y0 = atUnchecked (i), y1 = atUnchecked (i + 1), y2 = atUnchecked (i + 2);
        float c1 = 0.5f * (y1 - ym1);
        float c2 = ym1 - 2.5f * y0 + 2.0f * y1 - 0.5f * y2;
        float c3 = 0.5f * (y2 - ym1) + 1.5f * (y0 - y1);
        return ((c3 * f + c2) * f + c1) * f + y0;
    }

    float unvoicedPeriod () const { return unvoicedHop; }

private:
    double sr = 48000.0;
    uint32_t size = 0, mask = 0;
    std::vector<float> buf, lp;
    Svf lpf1, lpf2;
    int64_t count = 0, markCount = 0;
    std::array<PitchMark, kMarkRing> marks {};
    float unvoicedHop = 192.0f, minPeriod = 40.0f, maxPeriod = 800.0f;
    static constexpr int kScratch = 32768;
    std::vector<float> scratchRef = std::vector<float> (kScratch + 8), scratchReg = std::vector<float> (kScratch + 8);
};

class PsolaVoice
{
public:
    static constexpr int kHannSize = 2048;

    void prepare (double sampleRate)
    {
        sr = sampleRate;
        size = nextPow2 (uint32_t (sr * 0.25));
        mask = size - 1;
        acc.assign (size, 0.0f);
        wsum.assign (size, 0.0f);
        (void) hannTable (); // initialise the static table outside the audio thread
        reset (0);
    }

    // Restart synthesis so that the next output sample is `n`.
    void reset (int64_t n)
    {
        std::fill (acc.begin (), acc.end (), 0.0f);
        std::fill (wsum.begin (), wsum.end (), 0.0f);
        nextSyn = double (n);
        markHint = 0;
    }

    void configure (int latency, int lhMax, bool cubicInterp)
    {
        D = latency;
        LhMax = lhMax;
        cubic = cubicInterp;
    }

    // ratio: pitch ratio (2.0 = octave up). formant: grain resampling factor (1 = preserve).
    // Produces output sample for absolute time n (analysis time n - D).
    float tick (int64_t n, const AnalysisBuffer& ab, float ratio, float formant)
    {
        while (nextSyn <= double (n + LhMax))
            placeGrain (ab, ratio, formant);
        size_t i = size_t (n & mask);
        float y = acc[i], w = wsum[i];
        acc[i] = 0.0f;
        wsum[i] = 0.0f;
        return w > 1.0f ? y / w : y;
    }

private:
    void placeGrain (const AnalysisBuffer& ab, float ratio, float formant)
    {
        const int64_t s = int64_t (std::llround (nextSyn));
        const int64_t ta = s - D;
        const int64_t newest = ab.samples () - 1;

        // nearest analysis mark to ta whose grain is fully available
        int64_t first = ab.oldestMark ();
        int64_t total = ab.numMarks ();
        if (markHint < first)
            markHint = first;
        while (markHint + 1 < total && ab.mark (markHint + 1).pos <= ta)
            ++markHint;
        int64_t mi = markHint;
        if (mi + 1 < total)
        {
            const PitchMark& nx = ab.mark (mi + 1);
            if (std::abs (nx.pos - ta) < std::abs (ab.mark (mi).pos - ta))
                mi = mi + 1;
        }
        const PitchMark& m = ab.mark (mi);

        if (!m.voiced || ratio <= 0.0f)
        {
            // unvoiced: identity overlap-add at exactly the analysis time
            int Lh = int (ab.unvoicedPeriod ());
            addGrain (s, double (ta), Lh, 1.0f, ab, newest);
            nextSyn += double (Lh);
            return;
        }

        float Pa = m.period;
        float Ps = Pa / ratio;
        (void) Ps;
        // classic two-period grain: neighbouring pulses sit at the window's zeros, so a
        // downward shift leaves clean gaps instead of a residue of the original pitch
        float lhF = std::min (Pa, float (LhMax));
        // keep the grain's source reach (lh * formant) within the latency budget
        if (lhF * formant > float (LhMax))
            lhF = float (LhMax) / formant;
        int Lh = std::max (8, int (lhF));
        int64_t center = m.pos;
        if (double (center) + double (Lh) * double (formant) + 2.0 > double (newest) && mi > first)
        {
            const PitchMark& pm = ab.mark (mi - 1);
            if (pm.voiced)
                center = pm.pos;
        }
        addGrain (s, double (center), Lh, formant, ab, newest);
        nextSyn += std::max (1.0, double (Ps));
    }

    // Hann window 0.5 + 0.5 cos(pi x), x in [0, 1], tabulated (a cos() per grain sample is the
    // single most expensive operation otherwise)
    static const float* hannTable ()
    {
        static const std::array<float, kHannSize + 2> t = [] {
            std::array<float, kHannSize + 2> a {};
            for (int i = 0; i <= kHannSize + 1; ++i)
                a[size_t (i)] = float (0.5 + 0.5 * std::cos (kPi * std::min (1.0, double (i) / kHannSize)));
            return a;
        }();
        return t.data ();
    }

    void addGrain (int64_t s, double center, int Lh, float f, const AnalysisBuffer& ab, int64_t newest)
    {
        const float* hann = hannTable ();
        const float scale = float (kHannSize) / float (Lh);
        const bool integerRead = std::abs (f - 1.0f) < 1e-5f && center == std::floor (center);
        const int64_t c = int64_t (center);
        for (int k = -Lh + 1; k < Lh; ++k)
        {
            const float pos = float (std::abs (k)) * scale;
            const int pi = int (pos);
            const float w = hann[pi] + (pos - float (pi)) * (hann[pi + 1] - hann[pi]);
            float x;
            if (integerRead)
            {
                int64_t t = c + k;
                x = t <= newest ? ab.atUnchecked (t) : 0.0f;
            }
            else
            {
                double t = center + double (k) * f;
                x = t <= double (newest - 2) ? ab.interp (t, cubic) : 0.0f;
            }
            size_t i = size_t ((s + k) & int64_t (mask));
            acc[i] += w * x;
            wsum[i] += w;
        }
    }

    double sr = 48000.0;
    uint32_t size = 0, mask = 0;
    std::vector<float> acc, wsum;
    double nextSyn = 0.0;
    int64_t markHint = 0;
    int D = 2400, LhMax = 1200;
    bool cubic = true;
};

} // namespace hf
