// HarmonyForge — real-time monophonic pitch tracker (YIN with PYIN-style continuity rules).
//
// The input is low-passed and decimated to an analysis rate of ~11–12 kHz (plenty for vocal F0
// up to ~1.2 kHz), and the cumulative-mean-normalised difference function is evaluated on a
// sliding window every ~4 ms. Each analysis frame yields F0, a voiced flag (with hysteresis),
// a confidence value and the window RMS, time-stamped at the window centre in input samples.
// No allocation after prepare().
#pragma once

#include "../dsp/DspCommon.h"

#include <array>
#include <cstdint>
#include <vector>

namespace hf {

struct PitchFrame
{
    int64_t time = 0;   // window centre, absolute input sample index
    float f0 = 0.0f;    // Hz (last voiced value is held through unvoiced frames)
    float conf = 0.0f;  // 0..1 periodicity
    float rms = 0.0f;
    bool voiced = false;
};

struct TrackerConfig
{
    double minF0 = 60.0;     // lowest trackable F0
    double maxF0 = 1200.0;   // highest trackable F0
    double windowMs = 34.0;  // analysis window
};

class PitchTracker
{
public:
    static constexpr int kFrameRing = 1024;

    void prepare (double sampleRate, double maxWindowMs = 64.0)
    {
        sr = sampleRate;
        dec = std::max (1, int (std::lround (sr / 12000.0)));
        ar = sr / dec;
        for (auto& f : aa)
        {
            f.setup (sr, Svf::Type::LowPass);
            f.set (std::min (3800.0, ar * 0.36), 0.7071);
        }
        maxWin = int (std::ceil (maxWindowMs * 0.001 * ar)) + 4;
        ringSize = nextPow2 (uint32_t (maxWin * 2 + 64));
        ring.assign (ringSize, 0.0f);
        diff.assign (size_t (maxWin), 0.0f);
        cmnd.assign (size_t (maxWin), 1.0f);
        win.assign (size_t (maxWin), 0.0f);
        hop = std::max (8, int (std::lround (ar * 0.004)));
        configure (cfg);
        reset ();
    }

    void configure (const TrackerConfig& c)
    {
        cfg = c;
        if (ar <= 0.0)
            return;
        W = std::clamp (int (std::lround (cfg.windowMs * 0.001 * ar)), 32, maxWin);
        tauMax = std::min (W / 2, int (std::ceil (ar / cfg.minF0)));
        tauMin = std::max (2, int (std::floor (ar / cfg.maxF0)));
    }

    void reset ()
    {
        for (auto& f : aa)
            f.reset ();
        std::fill (ring.begin (), ring.end (), 0.0f);
        writePos = 0;
        decPhase = 0;
        decCount = 0;
        inputCount = 0;
        sinceHop = 0;
        frameCount = 0;
        voicedState = false;
        lastF0 = 0.0f;
        hist[0] = hist[1] = hist[2] = 0.0f;
        histN = 0;
        frames.fill (PitchFrame {});
    }

    // Feed one input sample (full rate). Returns true when a new frame was produced.
    bool push (float x)
    {
        float y = aa[1].process (aa[0].process (x));
        ++inputCount;
        if (++decPhase < dec)
            return false;
        decPhase = 0;
        ring[size_t (writePos)] = y;
        writePos = (writePos + 1) & int (ringSize - 1);
        ++decCount;
        if (++sinceHop < hop || decCount < W)
            return false;
        sinceHop = 0;
        analyse ();
        return true;
    }

    // Latest frame and frame lookup by absolute input time (interpolated F0).
    const PitchFrame& latest () const { return frames[size_t ((frameCount - 1 + kFrameRing) % kFrameRing)]; }
    int64_t frames_produced () const { return frameCount; }
    int windowSamplesFullRate () const { return W * dec; }
    double analysisRate () const { return ar; }

    // F0/voicing at input time t. If t is beyond the newest frame the newest is returned.
    PitchFrame at (int64_t t) const
    {
        if (frameCount == 0)
            return {};
        const PitchFrame& newest = latest ();
        if (t >= newest.time)
            return newest;
        int64_t oldestIdx = std::max<int64_t> (0, frameCount - kFrameRing + 1);
        // frames are spaced by hop*dec samples: index by arithmetic
        int64_t step = int64_t (hop) * dec;
        int64_t back = (newest.time - t) / step;
        int64_t idx = frameCount - 1 - back;
        if (idx <= oldestIdx)
            return frames[size_t (oldestIdx % kFrameRing)];
        const PitchFrame& b = frames[size_t (idx % kFrameRing)];
        const PitchFrame& a = frames[size_t ((idx - 1) % kFrameRing)];
        if (t >= b.time || !a.voiced || !b.voiced)
            return (t - a.time) < (b.time - t) ? a : b;
        PitchFrame r = b;
        double fr = double (t - a.time) / double (std::max<int64_t> (1, b.time - a.time));
        // linear interpolation between 4 ms frames (indistinguishable from log-domain here)
        r.f0 = float (a.f0 + (b.f0 - a.f0) * fr);
        r.conf = float (a.conf + (b.conf - a.conf) * fr);
        r.time = t;
        return r;
    }

private:
    void analyse ()
    {
        // gather the window (oldest first)
        int start = (writePos - W + int (ringSize)) & int (ringSize - 1);
        double energy = 0.0;
        for (int i = 0; i < W; ++i)
        {
            float v = ring[size_t ((start + i) & int (ringSize - 1))];
            win[size_t (i)] = v;
            energy += double (v) * v;
        }
        float rms = float (std::sqrt (energy / W));

        // YIN difference function
        const float* x = win.data ();
        for (int tau = 1; tau <= tauMax; ++tau)
        {
            // four independent accumulators let the compiler vectorise the reduction
            float s0 = 0.0f, s1 = 0.0f, s2 = 0.0f, s3 = 0.0f;
            const int n = W - tau;
            const float* y = x + tau;
            int j = 0;
            for (; j + 4 <= n; j += 4)
            {
                const float d0 = x[j] - y[j], d1 = x[j + 1] - y[j + 1], d2 = x[j + 2] - y[j + 2],
                            d3 = x[j + 3] - y[j + 3];
                s0 += d0 * d0;
                s1 += d1 * d1;
                s2 += d2 * d2;
                s3 += d3 * d3;
            }
            for (; j < n; ++j)
            {
                const float d = x[j] - y[j];
                s0 += d * d;
            }
            const float s = (s0 + s1) + (s2 + s3);
            // compensate for the shrinking overlap so long lags are not favoured
            diff[size_t (tau)] = s * float (W) / float (n);
        }
        // cumulative mean normalised difference
        cmnd[0] = 1.0f;
        double running = 0.0;
        for (int tau = 1; tau <= tauMax; ++tau)
        {
            running += diff[size_t (tau)];
            cmnd[size_t (tau)] = running > 0.0 ? float (double (diff[size_t (tau)]) * double (tau) / running) : 1.0f;
        }

        // absolute threshold: first dip below the threshold, then walk to its local minimum
        const float thresh = 0.15f;
        int best = -1;
        for (int tau = tauMin; tau <= tauMax; ++tau)
        {
            if (cmnd[size_t (tau)] < thresh)
            {
                while (tau + 1 <= tauMax && cmnd[size_t (tau + 1)] < cmnd[size_t (tau)])
                    ++tau;
                best = tau;
                break;
            }
        }
        if (best < 0)
        {
            float mn = 1e9f;
            for (int tau = tauMin; tau <= tauMax; ++tau)
                if (cmnd[size_t (tau)] < mn)
                    mn = cmnd[size_t (tau)], best = tau;
        }

        // continuity: if the new lag is a multiple of the previous period (a sub-harmonic /
        // period-doubling error) and the previous period is still a good dip, keep it. A jump
        // to a shorter lag (singer moves up an octave) is trusted: YIN already picks the
        // shortest good lag.
        if (voicedState && lastF0 > 0.0f)
        {
            int prevTau = int (std::lround (ar / lastF0));
            int lo = std::max (tauMin, int (prevTau * 0.94)), hi = std::min (tauMax, int (prevTau * 1.06) + 1);
            int cand = -1;
            float cv = 1e9f;
            for (int tau = lo; tau <= hi; ++tau)
                if (cmnd[size_t (tau)] < cv)
                    cv = cmnd[size_t (tau)], cand = tau;
            if (cand > 0 && cand < best)
            {
                double ratio = double (best) / cand;
                bool multiple = std::abs (ratio - 2.0) < 0.12 || std::abs (ratio - 3.0) < 0.15;
                if (multiple && cv < 0.3f)
                    best = cand;
            }
        }

        // parabolic interpolation of the minimum
        double tauF = best;
        if (best > tauMin && best < tauMax)
        {
            double a = cmnd[size_t (best - 1)], b = cmnd[size_t (best)], c = cmnd[size_t (best + 1)];
            double den = a - 2.0 * b + c;
            if (den > 1e-12)
                tauF = best + 0.5 * (a - c) / den;
        }
        float aper = cmnd[size_t (best)];
        float conf = std::clamp (1.0f - aper, 0.0f, 1.0f);
        float f0 = float (ar / std::max (1.0, tauF));

        // voiced decision with hysteresis + energy gate (~ -52 dBFS)
        bool loud = rms > 0.0025f;
        bool v = voicedState ? (aper < 0.35f && rms > 0.0018f) : (aper < 0.2f && loud);

        // 3-point median on voiced F0 to remove isolated spikes
        if (v)
        {
            hist[histN % 3] = f0;
            ++histN;
            if (histN >= 3)
            {
                float a = hist[0], b = hist[1], c = hist[2];
                float med = std::max (std::min (a, b), std::min (std::max (a, b), c));
                if (std::abs (f0 / med - 1.0f) > 0.08f)
                    f0 = med;
            }
            lastF0 = f0;
        }
        else
        {
            histN = 0;
        }
        voicedState = v;

        PitchFrame fr;
        int64_t newestInput = inputCount - 1;
        fr.time = newestInput - int64_t (W / 2) * dec;
        fr.f0 = v ? f0 : lastF0;
        fr.conf = conf;
        fr.rms = rms;
        fr.voiced = v && lastF0 > 0.0f;
        frames[size_t (frameCount % kFrameRing)] = fr;
        ++frameCount;
    }

    double sr = 48000.0, ar = 12000.0;
    int dec = 4;
    std::array<Svf, 2> aa;
    TrackerConfig cfg;
    int maxWin = 0, W = 400, tauMin = 10, tauMax = 200, hop = 48;
    uint32_t ringSize = 0;
    std::vector<float> ring, diff, cmnd, win;
    int writePos = 0, decPhase = 0, sinceHop = 0;
    int64_t decCount = 0, inputCount = 0, frameCount = 0;
    bool voicedState = false;
    float lastF0 = 0.0f;
    float hist[3] {};
    int histN = 0;
    std::array<PitchFrame, kFrameRing> frames {};
};

} // namespace hf
