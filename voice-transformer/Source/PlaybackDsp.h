#pragma once
// Allocation-free building blocks used on the audio thread (and reused offline by the stub).
#include <algorithm>
#include <cmath>
#include <vector>

namespace voxmorph
{
constexpr double kPi = 3.14159265358979323846;

/** 4-point Hermite read. Returns the exact sample at integer positions and 0 out of range. */
inline float readInterpolated (const float* x, int length, double position) noexcept
{
    const double floorPos = std::floor (position);
    if (floorPos < -2.0 || floorPos > (double) length + 1.0)
        return 0.0f;

    const int i = (int) floorPos;
    const float f = (float) (position - floorPos);
    const auto at = [x, length] (int k) noexcept { return k >= 0 && k < length ? x[k] : 0.0f; };

    if (f == 0.0f)
        return at (i);

    const float a = at (i - 1), b = at (i), c = at (i + 1), d = at (i + 2);
    const float c1 = 0.5f * (c - a);
    const float c2 = a - 2.5f * b + 2.0f * c - 0.5f * d;
    const float c3 = 0.5f * (d - a) + 1.5f * (b - c);
    return ((c3 * f + c2) * f + c1) * f + b;
}

/** Pitch shifter for audio that is already in memory.

    Two Hann grains overlap by 50%. Each new grain is centred on the timeline and then nudged by at
    most ~7 ms to line up with the grain that is playing (SOLA). Because the whole take is
    available, grains can look ahead: there is no latency, and the output cannot drift from the
    DAW's playhead. With no transposition the output is the source, sample for sample.
*/
class TimelinePitchShifter
{
public:
    /** Allocates. Not for the audio thread. */
    void prepare (double sampleRate)
    {
        hop = std::max (32, (int) std::lround (sampleRate * 0.0215));
        window.resize ((size_t) (2 * hop));
        for (size_t n = 0; n < window.size(); ++n)
        {
            const double s = std::sin (kPi * ((double) n + 0.5) / (double) window.size());
            window[n] = (float) (s * s); // sums to exactly 1 with a 50% overlap
        }
        searchStep   = std::max (1, (int) std::lround (sampleRate / 16000.0));
        searchRange  = (int) (sampleRate / 140.0);
        compareCount = (int) (sampleRate * 0.010) / searchStep;
        reset();
    }

    void reset() noexcept { needsStart = true; }

    /** Next output sample. timeline = source position of this sample; increment = source samples per
        output sample at original pitch; pitchRatio is picked up at the next grain boundary. */
    float next (const float* x, int length, double timeline, double increment, double pitchRatio) noexcept
    {
        const int size = 2 * hop;
        if (needsStart)
        {
            grains[0] = { timeline, increment * pitchRatio, hop };
            current = 0;
            counter = 0;
            needsStart = false;
        }
        if (counter == 0)
        {
            const Grain& playing = grains[current];
            const double inc = increment * pitchRatio;
            double start = timeline + (double) hop * (increment - inc);
            if (pitchRatio != 1.0)
                start += bestOffset (x, length, playing.position, start);
            current ^= 1;
            grains[current] = { start, inc, 0 };
        }
        if (++counter >= hop)
            counter = 0;

        float out = 0.0f;
        for (auto& g : grains)
        {
            if (g.age >= size)
                continue;
            out += window[(size_t) g.age] * readInterpolated (x, length, g.position);
            g.position += g.increment;
            ++g.age;
        }
        return out;
    }

private:
    struct Grain { double position = 0.0, increment = 1.0; int age = 1 << 30; };

    double bestOffset (const float* x, int length, double reference, double candidate) const noexcept
    {
        const int ref = (int) std::lround (reference), cand = (int) std::lround (candidate);
        const auto at = [x, length] (int k) noexcept { return k >= 0 && k < length ? x[k] : 0.0f; };
        const auto score = [&] (int offset) noexcept
        {
            float corr = 0.0f, energy = 1.0e-9f;
            for (int k = 0; k < compareCount; ++k)
            {
                const float a = at (ref + k * searchStep), b = at (cand + offset + k * searchStep);
                corr += a * b;
                energy += b * b;
            }
            return corr / std::sqrt (energy);
        };

        int best = 0;
        float bestScore = score (0);
        const auto consider = [&] (int offset) noexcept
        {
            const float s = score (offset);
            if (s > bestScore) { bestScore = s; best = offset; }
        };
        for (int o = searchStep; o <= searchRange; o += searchStep) { consider (o); consider (-o); }
        const int coarse = best;
        for (int o = 1; o < searchStep; ++o) { consider (coarse + o); consider (coarse - o); }
        // keep the sub-sample phase of the playing grain
        return (double) (cand + best) - candidate + (reference - (double) ref);
    }

    std::vector<float> window;
    Grain grains[2];
    int hop = 1024, counter = 0, current = 0, searchStep = 3, searchRange = 340, compareCount = 160;
    bool needsStart = true;
};

/** Complementary one-pole split around 1 kHz. Both gains at 1.0 reproduce the input. */
class TiltFilter
{
public:
    void prepare (double sampleRate, double pivotHz = 1000.0) noexcept
    {
        const double g = std::tan (kPi * std::min (pivotHz, sampleRate * 0.45) / sampleRate);
        coefficient = (float) (g / (1.0 + g));
        reset();
    }
    void reset() noexcept { state = 0.0f; }

    float process (float x, float lowGain, float highGain) noexcept
    {
        const float v = (x - state) * coefficient;
        const float low = v + state;
        state = low + v;
        return low * lowGain + (x - low) * highGain;
    }

private:
    float coefficient = 0.1f, state = 0.0f;
};

/** Two slowly modulated short delays, one per side. */
class Doubler
{
public:
    void prepare (double newSampleRate)
    {
        sampleRate = newSampleRate;
        size_t size = 1;
        while ((double) size < sampleRate * 0.05) size <<= 1;
        buffer.assign (size, 0.0f);
        reset();
    }
    void reset() noexcept
    {
        std::fill (buffer.begin(), buffer.end(), 0.0f);
        write = 0;
        phase = 0.0;
    }
    /** amount 0..1; at 0 both outputs equal the input. */
    void process (float in, float amount, float& left, float& right) noexcept
    {
        buffer[write] = in;
        const float gain = 1.0f / (1.0f + 0.35f * amount);
        left  = gain * (in + 0.7f * amount * read (0.0137 + 0.0011 * std::sin (phase)));
        right = gain * (in + 0.7f * amount * read (0.0213 + 0.0013 * std::cos (phase)));
        phase += 2.0 * kPi * 0.43 / sampleRate;
        if (phase > 2.0 * kPi) phase -= 2.0 * kPi;
        write = (write + 1) & (buffer.size() - 1);
    }

private:
    float read (double seconds) const noexcept
    {
        const double d = seconds * sampleRate;
        const size_t whole = (size_t) d, mask = buffer.size() - 1;
        const float f = (float) (d - (double) whole);
        const float a = buffer[(write - whole) & mask], b = buffer[(write - whole - 1) & mask];
        return a + f * (b - a);
    }
    std::vector<float> buffer { 0.0f, 0.0f };
    size_t write = 0;
    double phase = 0.0, sampleRate = 48000.0;
};
} // namespace voxmorph
