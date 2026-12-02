// HarmonyForge — key/scale detection from the sung melody.
//
// Voiced pitch frames accumulate a duration- and confidence-weighted pitch-class histogram
// with a ~25 s memory. The histogram is correlated with the Krumhansl–Kessler major and minor
// key profiles (24 candidates). The reported key changes only when a new candidate wins by a
// margin, and confidence combines the correlation margin with the amount of evidence.
#pragma once

#include <algorithm>
#include <array>
#include <cmath>

namespace hf {

struct KeyResult
{
    int root = 0;       // 0 = C
    bool minor = false; // detected scale: major or natural minor
    float confidence = 0.0f;
    bool valid = false;
};

class KeyDetector
{
public:
    void reset ()
    {
        hist.fill (0.0);
        result = {};
        evidence = 0.0;
        sinceEval = 0.0;
    }

    // midi: fractional pitch of a voiced frame, weightSec: frame duration * confidence
    void addFrame (double midi, double weightSec, double frameSec)
    {
        double decay = std::exp (-frameSec / 25.0);
        for (auto& h : hist)
            h *= decay;
        evidence *= decay;
        int pc = ((int (std::lround (midi)) % 12) + 12) % 12;
        // notes sung off-centre count less
        double dev = std::abs (midi - std::round (midi));
        double w = weightSec * (1.0 - std::min (0.9, dev * 1.6));
        hist[size_t (pc)] += w;
        evidence += w;
        sinceEval += frameSec;
        if (sinceEval >= 0.25)
        {
            sinceEval = 0.0;
            evaluate ();
        }
    }

    // also decay while silent so stale material fades out
    void addSilence (double frameSec)
    {
        double decay = std::exp (-frameSec / 60.0);
        for (auto& h : hist)
            h *= decay;
        evidence *= decay;
    }

    const KeyResult& current () const { return result; }

    // correlation of the histogram against a profile rotated to `root`
    double correlation (int root, bool minor) const
    {
        static const double maj[12] = {6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88};
        static const double mnr[12] = {6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17};
        const double* p = minor ? mnr : maj;
        double mh = 0.0, mp = 0.0;
        for (int i = 0; i < 12; ++i)
            mh += hist[size_t (i)], mp += p[i];
        mh /= 12.0, mp /= 12.0;
        double num = 0.0, dh = 0.0, dp = 0.0;
        for (int i = 0; i < 12; ++i)
        {
            double a = hist[size_t ((i + root) % 12)] - mh;
            double b = p[i] - mp;
            num += a * b, dh += a * a, dp += b * b;
        }
        return (dh > 1e-12 && dp > 1e-12) ? num / std::sqrt (dh * dp) : 0.0;
    }

    void evaluate ()
    {
        if (evidence < 0.5)
            return; // need at least ~half a second of confident singing
        double best = -2.0, second = -2.0;
        int bestKey = 0;
        for (int k = 0; k < 24; ++k)
        {
            double c = correlation (k % 12, k >= 12);
            if (c > best)
                second = best, best = c, bestKey = k;
            else if (c > second)
                second = c;
        }
        double curC = result.valid ? correlation (result.root, result.minor) : -2.0;
        if (!result.valid || best > curC + 0.04)
        {
            result.root = bestKey % 12;
            result.minor = bestKey >= 12;
            result.valid = true;
            curC = best;
        }
        double margin = std::max (0.0, curC - second);
        double ev = std::min (1.0, evidence / 6.0);
        result.confidence = float (std::clamp (std::max (0.0, curC) * (0.4 + 3.0 * margin) * ev, 0.0, 1.0));
    }

private:
    std::array<double, 12> hist {};
    double evidence = 0.0, sinceEval = 0.0;
    KeyResult result;
};

} // namespace hf
