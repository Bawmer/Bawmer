// Synthetic test signals and measurement helpers for the HarmonyForge tests.
#pragma once

#include "../src/analysis/PitchTracker.h"
#include "../src/dsp/DspCommon.h"

#include <cmath>
#include <vector>

namespace hftest {

using hf::kPi;

// Vowel-like signal: band-limited glottal pulse train (sum of harmonics with -12 dB/oct tilt)
// shaped by three fixed formant resonances (an "ah"). F0 may be a function of time.
template <typename F0Fn>
std::vector<float> vowel (double sr, double seconds, F0Fn f0At, double amp = 0.3,
                          double f1 = 700, double f2 = 1220, double f3 = 2600)
{
    size_t n = size_t (sr * seconds);
    std::vector<float> out (n);
    double phase = 0.0;
    auto formantGain = [&] (double f) {
        auto res = [] (double freq, double fc, double bw) {
            double x = (freq - fc) / (bw * 0.5);
            return 1.0 / std::sqrt (1.0 + x * x);
        };
        return 0.15 + res (f, f1, 110) + 0.7 * res (f, f2, 140) + 0.4 * res (f, f3, 200);
    };
    for (size_t i = 0; i < n; ++i)
    {
        double t = double (i) / sr;
        double f0 = f0At (t);
        phase += f0 / sr;
        phase -= std::floor (phase);
        double s = 0.0;
        for (int h = 1; h * f0 < sr * 0.45 && h < 80; ++h)
        {
            double f = h * f0;
            s += formantGain (f) / double (h) * std::sin (2.0 * kPi * h * phase);
        }
        out[i] = float (s * amp * 0.5);
    }
    return out;
}

inline std::vector<float> vowelConst (double sr, double seconds, double f0, double amp = 0.3)
{
    return vowel (sr, seconds, [f0] (double) { return f0; }, amp);
}

inline std::vector<float> noise (double sr, double seconds, double amp, uint32_t seed = 7)
{
    hf::Rng r (seed);
    std::vector<float> out (size_t (sr * seconds));
    for (auto& x : out)
        x = float (amp * r.bipolar ());
    return out;
}

// Median pitch (Hz) of a signal region, using the plugin's own tracker at a long window.
inline double medianPitch (const std::vector<float>& x, double sr, size_t from, size_t to, double minF0 = 50.0)
{
    hf::PitchTracker t;
    t.prepare (sr, 64.0);
    hf::TrackerConfig c;
    c.minF0 = minF0;
    c.windowMs = 50.0;
    t.configure (c);
    std::vector<double> est;
    for (size_t i = 0; i < x.size () && i < to; ++i)
    {
        if (t.push (x[i]) && i >= from)
        {
            const auto& f = t.latest ();
            if (f.voiced)
                est.push_back (f.f0);
        }
    }
    if (est.empty ())
        return 0.0;
    std::sort (est.begin (), est.end ());
    return est[est.size () / 2];
}

inline double cents (double a, double b) { return 1200.0 * std::log2 (a / b); }

inline double rms (const std::vector<float>& x, size_t from, size_t to)
{
    double s = 0.0;
    to = std::min (to, x.size ());
    for (size_t i = from; i < to; ++i)
        s += double (x[i]) * x[i];
    return to > from ? std::sqrt (s / double (to - from)) : 0.0;
}

// Magnitude spectrum (Hann window, naive DFT on a decimated grid) - small sizes only.
inline std::vector<double> spectrum (const std::vector<float>& x, size_t from, size_t len, double sr,
                                     double maxHz, double stepHz)
{
    std::vector<double> mag;
    for (double f = stepHz; f <= maxHz; f += stepHz)
    {
        double re = 0, im = 0;
        for (size_t i = 0; i < len; ++i)
        {
            double w = 0.5 - 0.5 * std::cos (2 * kPi * double (i) / double (len - 1));
            double v = x[from + i] * w;
            re += v * std::cos (2 * kPi * f * double (i) / sr);
            im -= v * std::sin (2 * kPi * f * double (i) / sr);
        }
        mag.push_back (std::sqrt (re * re + im * im));
    }
    return mag;
}

// Spectral envelope peak (smoothed) between lo and hi Hz - used to locate a formant.
inline double envelopePeakHz (const std::vector<float>& x, size_t from, size_t len, double sr, double lo, double hi)
{
    const double step = 10.0;
    auto mag = spectrum (x, from, len, sr, hi + 400, step);
    // smooth with a ~300 Hz moving max-then-average to get an envelope independent of F0
    size_t W = size_t (300 / step);
    std::vector<double> env (mag.size (), 0.0);
    for (size_t i = 0; i < mag.size (); ++i)
    {
        double mx = 0;
        for (size_t j = (i > W / 2 ? i - W / 2 : 0); j < std::min (mag.size (), i + W / 2); ++j)
            mx = std::max (mx, mag[j]);
        env[i] = mx;
    }
    std::vector<double> sm (env.size (), 0.0);
    for (size_t i = 0; i < env.size (); ++i)
    {
        double s = 0;
        int c = 0;
        for (size_t j = (i > W / 2 ? i - W / 2 : 0); j < std::min (env.size (), i + W / 2); ++j)
            s += env[j], ++c;
        sm[i] = s / c;
    }
    double best = 0, bf = lo;
    for (size_t i = 0; i < sm.size (); ++i)
    {
        double f = step * double (i + 1);
        if (f >= lo && f <= hi && sm[i] > best)
            best = sm[i], bf = f;
    }
    return bf;
}

// Spectral centroid (Hz) of the magnitude spectrum between lo and hi - a robust proxy for where
// the formant energy sits, independent of the exact F0.
inline double centroidHz (const std::vector<float>& x, size_t from, size_t len, double sr, double lo, double hi)
{
    const double step = 20.0;
    auto mag = spectrum (x, from, len, sr, hi, step);
    double num = 0.0, den = 0.0;
    for (size_t i = 0; i < mag.size (); ++i)
    {
        const double f = step * double (i + 1);
        if (f < lo)
            continue;
        num += f * mag[i];
        den += mag[i];
    }
    return den > 0.0 ? num / den : 0.0;
}

} // namespace hftest
