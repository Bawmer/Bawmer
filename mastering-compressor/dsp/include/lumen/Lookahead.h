// Lumen MC-64 — lookahead gain-reduction shaping and click-free delay changes.
//
// Exact-onset lookahead
// ---------------------
// Audio is delayed by L samples, so the gain computed at time n is applied to x[n - L].
// Let t[n] >= 0 be the per-sample reduction target (dB) of the *undelayed* sidechain.
//
//   1. Sliding maximum over L + 1 samples:   m[n] = max_{0<=i<=L} t[n - i]
//   2. Smoothing kernel h of length W <= L + 1, h[j] >= 0, sum h = 1:
//                                            s[n] = sum_{j<W} h[j]·m[n - j]
//
// Claim: s[n] >= t[n - L] for every n (the sample being output is never under-compressed).
// Proof: for every 0 <= j < W <= L + 1, the window of m[n - j] is [n - j - L, n - j], which
// contains n - L because 0 <= j <= L. Hence m[n - j] >= t[n - L] for all j in the kernel, and
// s[n] = sum h[j]·m[n - j] >= t[n - L]·sum h[j] = t[n - L].                                    ∎
//
// Downstream ballistics may only *add* reduction (the engine applies r = max(envelope, s)), so
// the guarantee survives release smoothing, analog RC stages, hybrid blending (a convex
// combination of values >= t) and stereo linking (moves r towards the larger reduction).
//
// h is a triangle built from two cascaded moving averages of lengths a and b (a + b - 1 = W).
// Its step response is a piecewise-quadratic S-curve (C¹), each moving average costs O(1) per
// sample, and a running sum with Kahan compensation keeps it drift-free indefinitely.
#pragma once

#include "DspCommon.h"

namespace lumen
{
/** Moving average with fixed capacity, O(1) per sample, compensated running sum. The ring always
    holds MaxLength samples of history, so the length can glide while running (glideTo). */
template <int MaxLength>
class MovingAverage
{
public:
    void setLength (int n) noexcept
    {
        length = targetLength = clampValue (n, 1, MaxLength);
        reset();
    }

    /** Moves the length by one sample per processed sample, keeping the history: every output on
        the way is still a true average of the last few inputs, so there is no step and no gap. */
    void glideTo (int n) noexcept { targetLength = clampValue (n, 1, MaxLength); }

    void reset() noexcept
    {
        std::fill (std::begin (buffer), std::end (buffer), 0.0);
        pos = 0;
        sum = comp = 0.0;
        primed = false;
    }

    /** First call fills the history with x, so a held signal passes through unchanged. */
    inline double process (double x) noexcept
    {
        if (! primed)
        {
            std::fill (std::begin (buffer), std::end (buffer), x);
            sum = x * length;
            comp = 0.0;
            primed = true;
        }
        const double old = history (length - 1);
        buffer[static_cast<size_t> (pos)] = x;
        pos = (pos + 1 == MaxLength) ? 0 : pos + 1;
        add (x - old);
        if (length != targetLength)
        {
            if (length < targetLength)
                add (history (length++));
            else
                add (-history (--length));
        }
        return length == 1 ? x : sum / length;
    }

private:
    /** Sample written `age` samples before the newest one. */
    inline double history (int age) const noexcept
    {
        int p = pos - 1 - age;
        if (p < 0)
            p += MaxLength;
        return buffer[static_cast<size_t> (p)];
    }

    /** Kahan-compensated sum += v. */
    inline void add (double v) noexcept
    {
        const double y = v - comp;
        const double t = sum + y;
        comp = (t - sum) - y;
        sum = t;
    }

    double buffer[MaxLength] {};
    int length = 1, targetLength = 1, pos = 0;
    double sum = 0.0, comp = 0.0;
    bool primed = false;
};

/** Reduction-target shaper for lookahead. classic: sliding max only (the attack ballistics then
    start up to L samples early). exact: sliding max + triangular kernel (see proof above). */
template <int MaxLookahead>
class LookaheadShaper
{
public:
    void configure (int lookaheadSamples, int kernelLength, bool exactMode) noexcept
    {
        lookahead = clampValue (lookaheadSamples, 0, MaxLookahead - 1);
        exact = exactMode && lookahead > 0;
        const int W = clampValue (kernelLength, 1, lookahead + 1);
        const int a = (W + 1) / 2;
        const int b = W - a + 1; // a + b - 1 = W
        slidingMax.setWindow (lookahead + 1);
        slidingMax.reset();
        boxA.setLength (a);
        boxB.setLength (b);
        kernel = W;
    }

    /** New kernel length at an unchanged lookahead (the attack time moved). Keeps the running
        maximum and glides both boxes. Each length moves monotonically between two settings that
        satisfy a + b - 1 <= lookahead + 1, so zero overshoot holds during the glide too. */
    void setKernelLength (int kernelLength) noexcept
    {
        kernel = clampValue (kernelLength, 1, lookahead + 1);
        const int a = (kernel + 1) / 2;
        boxA.glideTo (a);
        boxB.glideTo (kernel - a + 1);
    }

    void reset() noexcept
    {
        slidingMax.reset();
        boxA.reset();
        boxB.reset();
    }

    bool isExact() const noexcept { return exact; }
    int getKernelLength() const noexcept { return kernel; }

    inline double process (double target) noexcept
    {
        const double m = slidingMax.process (target);
        if (! exact)
            return m;
        return boxB.process (boxA.process (m));
    }

private:
    SlidingMax<MaxLookahead> slidingMax;
    MovingAverage<MaxLookahead> boxA, boxB;
    int lookahead = 0, kernel = 1;
    bool exact = false;
};

/** Delay line whose delay can change while running: the old and new taps are crossfaded with an
    equal-gain raised-cosine over fadeSamples, so lookahead / latency changes do not click.
    A change that arrives while a fade is running is deferred until that fade completes (only the
    latest pending value is kept): restarting a fade from a single tap mid-blend would jump. */
template <int MaxSamples>
class CrossfadingDelay
{
public:
    void clear() noexcept
    {
        std::fill (std::begin (buffer), std::end (buffer), 0.0);
        writePos = 0;
        fadePos = fadeLength = 0;
        hasPending = false;
    }

    void setFadeLength (int samples) noexcept { fadeSamples = std::max (1, samples); }

    void setDelay (int samples, bool immediate = false) noexcept
    {
        samples = clampValue (samples, 0, MaxSamples - 1);
        if (immediate)
        {
            delay = oldDelay = samples;
            fadeLength = fadePos = 0;
            hasPending = false;
            return;
        }
        if (fadeLength > 0)
        {
            pendingDelay = samples;
            hasPending = (samples != delay);
            return;
        }
        if (samples == delay)
            return;
        startFade (samples);
    }

    int getDelay() const noexcept { return delay; }

    inline double process (double x) noexcept
    {
        buffer[static_cast<size_t> (writePos)] = x;
        double y = read (delay);
        if (fadeLength > 0)
        {
            const double t = static_cast<double> (fadePos) / fadeLength;
            const double w = 0.5 - 0.5 * std::cos (kPi * t); // 0 -> 1
            y = read (oldDelay) + w * (y - read (oldDelay));
            if (++fadePos >= fadeLength)
            {
                fadeLength = fadePos = 0;
                if (hasPending)
                {
                    hasPending = false;
                    if (pendingDelay != delay)
                        startFade (pendingDelay);
                }
            }
        }
        writePos = (writePos + 1 == MaxSamples) ? 0 : writePos + 1;
        return y;
    }

private:
    inline double read (int d) const noexcept
    {
        int p = writePos - d;
        if (p < 0)
            p += MaxSamples;
        return buffer[static_cast<size_t> (p)];
    }

    void startFade (int newDelay) noexcept
    {
        oldDelay = delay; // no fade is running here, so the output is exactly the current tap
        delay = newDelay;
        fadeLength = fadeSamples;
        fadePos = 0;
    }

    double buffer[MaxSamples] {};
    int writePos = 0, delay = 0, oldDelay = 0, fadePos = 0, fadeLength = 0, fadeSamples = 960;
    int pendingDelay = 0;
    bool hasPending = false;
};

} // namespace lumen
