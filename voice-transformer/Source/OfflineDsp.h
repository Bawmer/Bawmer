#pragma once
// Worker-thread helpers: sample-rate conversion and overlap-add chunking for neural models.
#include "PlaybackDsp.h"
#include <functional>

namespace voxmorph
{
/** Progress 0..1; return false to cancel. */
using ProgressFn = std::function<bool (float)>;

/** Kaiser-windowed sinc resampler. Zero-phase, so timing is kept. Empty result = cancelled. */
inline std::vector<float> resample (const std::vector<float>& in, double fromRate, double toRate,
                                    const ProgressFn& keepGoing = {})
{
    if (in.empty() || std::abs (fromRate - toRate) < 1.0e-6)
        return in;

    static constexpr int zeroCrossings = 32, phases = 512; // static: MSVC needs it for the lambda
    static constexpr double beta = 9.0;
    static const std::vector<float> table = []
    {
        const auto bessel = [] (double x)
        {
            double sum = 1.0, term = 1.0;
            for (int k = 1; k < 40; ++k) { term *= (x / (2.0 * k)) * (x / (2.0 * k)); sum += term; }
            return sum;
        };
        std::vector<float> t ((size_t) (zeroCrossings * phases + 2), 0.0f);
        for (int n = 0; n <= zeroCrossings * phases; ++n)
        {
            const double x = (double) n / phases, r = x / zeroCrossings;
            const double sinc = n == 0 ? 1.0 : std::sin (kPi * x) / (kPi * x);
            t[(size_t) n] = (float) (sinc * bessel (beta * std::sqrt (std::max (0.0, 1.0 - r * r))) / bessel (beta));
        }
        return t;
    }();

    const double step = fromRate / toRate;
    const double cutoff = 0.95 * std::min (1.0, toRate / fromRate);
    const double halfWidth = zeroCrossings / cutoff;
    const auto inLength = (long long) in.size();
    std::vector<float> out ((size_t) std::ceil ((double) in.size() / step));

    for (size_t i = 0; i < out.size(); ++i)
    {
        if ((i & 0xffff) == 0 && keepGoing && ! keepGoing ((float) i / (float) out.size()))
            return {};
        const double centre = (double) i * step;
        const auto first = std::max (0LL, (long long) std::ceil (centre - halfWidth));
        const auto last  = std::min (inLength - 1, (long long) std::floor (centre + halfWidth));
        double sum = 0.0;
        for (auto k = first; k <= last; ++k)
        {
            const double t = std::abs ((double) k - centre) * cutoff * phases;
            const auto idx = (size_t) t;
            const float f = (float) (t - (double) idx);
            sum += in[(size_t) k] * (table[idx] + f * (table[idx + 1] - table[idx]));
        }
        out[i] = (float) (sum * cutoff);
    }
    return out;
}

/** Runs a fixed-size block function over a signal of any length with cross-faded overlaps.
    processChunk (in, out) gets `chunk` samples each time; the tail is zero-padded. */
inline bool overlapAdd (const std::vector<float>& in, std::vector<float>& out, int chunk, int overlap,
                        const std::function<void (const float*, float*)>& processChunk, const ProgressFn& progress)
{
    chunk = std::max (1, chunk);
    overlap = std::clamp (overlap, 0, chunk / 2);
    const int hop = chunk - overlap;
    const size_t length = in.size();
    std::vector<float> chunkIn ((size_t) chunk), chunkOut ((size_t) chunk), weight (length, 0.0f);
    out.assign (length, 0.0f);

    for (size_t start = 0; start < length; start += (size_t) hop)
    {
        if (progress && ! progress ((float) start / (float) length))
            return false;
        const size_t valid = std::min ((size_t) chunk, length - start);
        std::copy_n (in.begin() + (std::ptrdiff_t) start, valid, chunkIn.begin());
        std::fill (chunkIn.begin() + (std::ptrdiff_t) valid, chunkIn.end(), 0.0f);
        processChunk (chunkIn.data(), chunkOut.data());

        for (size_t n = 0; n < valid; ++n)
        {
            const size_t edge = std::min (n, (size_t) chunk - 1 - n);
            const float w = overlap > 0 ? std::min (1.0f, ((float) edge + 0.5f) / (float) overlap) : 1.0f;
            out[start + n] += w * chunkOut[n];
            weight[start + n] += w;
        }
        if (start + valid >= length)
            break;
    }
    for (size_t n = 0; n < length; ++n)
        out[n] /= std::max (weight[n], 1.0e-9f); // also undoes the fades at both ends of the take
    return true;
}
} // namespace voxmorph
