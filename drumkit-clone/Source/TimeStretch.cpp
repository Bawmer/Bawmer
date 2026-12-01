#include "TimeStretch.h"

#include <juce_dsp/juce_dsp.h>
#include <cmath>
#include <vector>

namespace dkc
{
namespace
{
constexpr float twoPi = juce::MathConstants<float>::twoPi;

inline float wrapPhase (float p)
{
    return p - twoPi * std::round (p / twoPi);
}

/** Phase-vocoder time scaling of one channel by `factor` (output/input length). */
std::vector<float> phaseVocoder (const float* x, int n, float factor, int order)
{
    const int N = 1 << order, Hs = N / 4, bins = N / 2 + 1;
    const double Ha = Hs / (double) factor;                     // analysis hop
    const int outLength = (int) std::lround (n * (double) factor);

    std::vector<float> window ((size_t) N);
    for (int i = 0; i < N; ++i)
        window[(size_t) i] = 0.5f - 0.5f * std::cos (twoPi * (float) i / (float) N);

    juce::dsp::FFT fft (order);
    std::vector<float> buf ((size_t) N * 2), mag ((size_t) bins), phase ((size_t) bins),
                       prevPhase ((size_t) bins), synthPhase ((size_t) bins), outPhase ((size_t) bins);
    std::vector<float> out ((size_t) outLength + (size_t) N * 2, 0.0f), norm (out.size(), 0.0f);

    // frames are centred: input frame j starts at j*Ha - N/2, output frame at j*Hs - N/2
    const int numFrames = (int) std::ceil (outLength / (double) Hs) + 2;
    double prevPos = 0.0;
    for (int j = 0; j < numFrames; ++j)
    {
        const double pos = j * Ha;
        const int start = (int) std::lround (pos) - N / 2;
        for (int i = 0; i < N; ++i)
        {
            const int s = start + i;
            buf[(size_t) i] = (s >= 0 && s < n) ? x[s] * window[(size_t) i] : 0.0f;
        }
        std::fill (buf.begin() + N, buf.end(), 0.0f);
        fft.performRealOnlyForwardTransform (buf.data(), true);

        for (int k = 0; k < bins; ++k)
        {
            mag[(size_t) k] = std::hypot (buf[(size_t) k * 2], buf[(size_t) k * 2 + 1]);
            phase[(size_t) k] = std::atan2 (buf[(size_t) k * 2 + 1], buf[(size_t) k * 2]);
        }

        if (j == 0)
        {
            synthPhase = phase;
        }
        else
        {
            const double hopIn = std::lround (pos) - std::lround (prevPos);
            for (int k = 0; k < bins; ++k)
            {
                const float omega = twoPi * (float) k / (float) N;
                const float dev = wrapPhase (phase[(size_t) k] - prevPhase[(size_t) k] - omega * (float) hopIn);
                const float trueFreq = omega + (hopIn > 0 ? dev / (float) hopIn : 0.0f);
                synthPhase[(size_t) k] += trueFreq * (float) Hs;
            }
        }

        // identity phase locking: bins follow the phase of their spectral peak
        std::vector<int> peaks;
        for (int k = 1; k + 1 < bins; ++k)
            if (mag[(size_t) k] > mag[(size_t) k - 1] && mag[(size_t) k] >= mag[(size_t) k + 1])
                peaks.push_back (k);
        if (peaks.empty())
            peaks.push_back (0);
        size_t p = 0;
        for (int k = 0; k < bins; ++k)
        {
            while (p + 1 < peaks.size() && std::abs (peaks[p + 1] - k) < std::abs (peaks[p] - k))
                ++p;
            const int peak = peaks[p];
            outPhase[(size_t) k] = synthPhase[(size_t) peak] + phase[(size_t) k] - phase[(size_t) peak];
        }
        // keep the locked phases as the running synthesis phase, so locking doesn't drift
        synthPhase = outPhase;

        for (int k = 0; k < bins; ++k)
        {
            buf[(size_t) k * 2] = mag[(size_t) k] * std::cos (outPhase[(size_t) k]);
            buf[(size_t) k * 2 + 1] = mag[(size_t) k] * std::sin (outPhase[(size_t) k]);
        }
        fft.performRealOnlyInverseTransform (buf.data());

        const int outStart = j * Hs - N / 2 + N;    // +N: room for the first half-frame
        for (int i = 0; i < N; ++i)
        {
            const int o = outStart + i;
            if (o >= 0 && o < (int) out.size())
            {
                out[(size_t) o] += buf[(size_t) i] * window[(size_t) i];
                norm[(size_t) o] += window[(size_t) i] * window[(size_t) i];
            }
        }
        prevPhase = phase;
        prevPos = pos;
    }

    std::vector<float> result ((size_t) outLength);
    for (int i = 0; i < outLength; ++i)
    {
        const float w = norm[(size_t) (i + N)];
        result[(size_t) i] = w > 1.0e-3f ? out[(size_t) (i + N)] / w : 0.0f;
    }
    return result;
}

/** Reads x at speed `speed` with 4-point interpolation. */
std::vector<float> resampleBy (const std::vector<float>& x, double speed, int outLength)
{
    std::vector<float> y ((size_t) outLength);
    const int n = (int) x.size();
    auto at = [&] (int i) { return (i >= 0 && i < n) ? x[(size_t) i] : 0.0f; };
    for (int i = 0; i < outLength; ++i)
    {
        const double pos = i * speed;
        const int i1 = (int) std::floor (pos);
        const float f = (float) (pos - i1);
        const float y0 = at (i1 - 1), y1 = at (i1), y2 = at (i1 + 1), y3 = at (i1 + 2);
        // Catmull-Rom
        y[(size_t) i] = y1 + 0.5f * f * (y2 - y0 + f * (2.0f * y0 - 5.0f * y1 + 4.0f * y2 - y3 + f * (3.0f * (y1 - y2) + y3 - y0)));
    }
    return y;
}
} // namespace

juce::AudioBuffer<float> TimeStretch::process (const juce::AudioBuffer<float>& input, double sampleRate,
                                               float stretch, float semitones, bool preserveAttack)
{
    stretch = juce::jlimit (0.25f, 4.0f, stretch);
    semitones = juce::jlimit (-24.0f, 24.0f, semitones);
    const int n = input.getNumSamples();
    if (n < 64 || (std::abs (stretch - 1.0f) < 1.0e-4f && std::abs (semitones) < 1.0e-4f))
        return input;

    const double pitch = std::pow (2.0, semitones / 12.0);
    const float factor = (float) (stretch * pitch);              // vocoder scaling before resampling
    const int order = sampleRate > 60000.0 ? 12 : 11;
    const int outLength = juce::jmax (1, (int) std::lround (n * (double) stretch));

    // attack kept as-is, then cross-faded into the stretched body
    const int attack = preserveAttack ? juce::jmin (n / 4, (int) (0.012 * sampleRate)) : 0;
    const int fade = juce::jmin (attack, (int) (0.006 * sampleRate));

    juce::AudioBuffer<float> out (input.getNumChannels(), outLength);
    for (int ch = 0; ch < input.getNumChannels(); ++ch)
    {
        const float* x = input.getReadPointer (ch);
        std::vector<float> scaled;
        if (std::abs (factor - 1.0f) < 1.0e-4f)
            scaled.assign (x, x + n);
        else if (attack > 0)
        {
            const int bodyStart = attack - fade;
            auto body = phaseVocoder (x + bodyStart, n - bodyStart, factor, order);
            scaled.assign ((size_t) bodyStart + body.size(), 0.0f);
            std::copy (x, x + attack, scaled.begin());
            for (size_t i = 0; i < body.size(); ++i)
            {
                const size_t o = (size_t) bodyStart + i;
                const float g = i < (size_t) fade ? (float) i / (float) fade : 1.0f;
                scaled[o] = (o < (size_t) attack ? scaled[o] * (1.0f - g) : 0.0f) + body[i] * g;
            }
        }
        else
            scaled = phaseVocoder (x, n, factor, order);

        const auto shifted = std::abs (pitch - 1.0) < 1.0e-6 ? scaled : resampleBy (scaled, pitch, outLength);
        for (int i = 0; i < outLength; ++i)
            out.setSample (ch, i, i < (int) shifted.size() ? shifted[(size_t) i] : 0.0f);
    }
    return out;
}
}
