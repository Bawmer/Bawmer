#include "PluginProcessor.h"
#include "PluginEditor.h"

#include <algorithm>
#include <cmath>

using namespace voxdyn;

namespace
{
    float onePole (double milliseconds, double rate) noexcept
    {
        return (float) (1.0 - std::exp (-1.0 / juce::jmax (1.0e-9, milliseconds * 0.001 * rate)));
    }

    float toDb (float linear) noexcept
    {
        return 20.0f * std::log10 (juce::jmax (linear, 1.0e-7f));
    }

    /** Fraction of the dynamic range in use: 0 at the threshold, 1 from 12 dB above it. */
    float dynamicAmount (float overDb) noexcept
    {
        const auto t = juce::jlimit (0.0f, 1.0f, overDb / 12.0f);
        return t * t * (3.0f - 2.0f * t);
    }
}

//==============================================================================
void DynamicBand::prepare (BandType newType, double newRate) noexcept
{
    type = newType;
    rate = newRate;
    smoothing = onePole (20.0, rate / (double) kTick);
    lastAttack = lastRelease = -1.0f;
    reset();
}

void DynamicBand::reset() noexcept
{
    key.reset();
    main.reset();
    bell.reset();
    envelope = 0.0f;
    dynamicDb = 0.0f;
    needsSnap = true;
}

void DynamicBand::updateSmoothedSettings (bool snap) noexcept
{
    const auto coeff = snap ? 1.0f : smoothing;

    const auto approach = [coeff] (float& value, float goal) noexcept
    {
        value += (goal - value) * coeff;

        if (std::abs (goal - value) < 1.0e-4f)
            value = goal;
    };

    approach (logFreq,   std::log2 (settings.freq));
    approach (gainDb,    settings.gain);
    approach (logQ,      std::log2 (settings.q));
    approach (rangeDb,   settings.dynRange);
    approach (threshDb,  settings.thresh);
    approach (activeMix, settings.active ? 1.0f : 0.0f);
}

void DynamicBand::beginTick() noexcept
{
    const auto snap = needsSnap;
    needsSnap = false;
    updateSmoothedSettings (snap);

    if (std::abs (settings.attack - lastAttack) > 1.0e-4f)
    {
        lastAttack = settings.attack;
        attackCoeff = onePole (lastAttack, rate);
    }

    if (std::abs (settings.release - lastRelease) > 1.0e-4f)
    {
        lastRelease = settings.release;
        releaseCoeff = onePole (lastRelease, rate);
    }

    const auto frequency = limitFrequency (std::exp2 ((double) logFreq), rate);
    const auto newG = (float) std::tan (juce::MathConstants<double>::pi * frequency / rate);
    const auto newInvQ = std::exp2 (-logQ);

    // Unity-peak band-pass for the detector, tuned to the band itself.
    keyK = newInvQ;
    keyA1 = 1.0f / (1.0f + newG * (newG + keyK));
    keyA2 = newG * keyA1;
    keyA3 = newG * keyA2;

    dynamicDb = rangeDb * dynamicAmount (toDb (envelope) - threshDb) * activeMix;

    const auto newAmp = std::pow (10.0f, (gainDb * activeMix + dynamicDb) / 40.0f);

    if (snap)
    {
        g.snap (newG);
        invQ.snap (newInvQ);
        amp.snap (newAmp);
        sqrtAmp.snap (std::sqrt (newAmp));
        mix.snap (activeMix);
    }
    else
    {
        g.aim (newG);
        invQ.aim (newInvQ);
        amp.aim (newAmp);
        sqrtAmp.aim (std::sqrt (newAmp));
        mix.aim (activeMix);
    }
}

void DynamicBand::process (float* left, float* right,
                           const float* keyLeft, const float* keyRight, int numSamples) noexcept
{
    float v1 = 0.0f, v2 = 0.0f;

    // Linked detector: the louder channel drives both, so the stereo image never shifts.
    for (int i = 0; i < numSamples; ++i)
    {
        key.tick (0, keyLeft[i], keyA1, keyA2, keyA3, v1, v2);
        auto level = std::abs (v1);
        key.tick (1, keyRight[i], keyA1, keyA2, keyA3, v1, v2);
        level = juce::jmax (level, std::abs (v1)) * keyK;
        envelope += (level - envelope) * (level > envelope ? attackCoeff : releaseCoeff);
    }

    float* const channels[] { left, right };

    switch (type)
    {
        case BandType::highPass:
            for (int i = 0; i < numSamples; ++i)
            {
                const auto gn = g.next();
                const auto k = invQ.next();
                const auto a = amp.next();
                const auto wet = mix.next();
                sqrtAmp.next();

                const auto a1 = 1.0f / (1.0f + gn * (gn + k));
                const auto a2 = gn * a1;
                const auto a3 = gn * a2;

                const auto bellK = 1.0f / (kHighPassBellQ * a);
                const auto b1 = 1.0f / (1.0f + gn * (gn + bellK));
                const auto b2 = gn * b1;
                const auto b3 = gn * b2;
                const auto bellM = bellK * (a * a - 1.0f);

                for (size_t ch = 0; ch < 2; ++ch)
                {
                    const auto in = channels[ch][i];
                    main.tick (ch, in, a1, a2, a3, v1, v2);
                    const auto filtered = in - wet * (k * v1 + v2);
                    bell.tick (ch, filtered, b1, b2, b3, v1, v2);
                    channels[ch][i] = filtered + bellM * v1;
                }
            }
            break;

        case BandType::peak:
            for (int i = 0; i < numSamples; ++i)
            {
                const auto gn = g.next();
                const auto a = amp.next();
                const auto k = invQ.next() / a;
                sqrtAmp.next();
                mix.next();

                const auto a1 = 1.0f / (1.0f + gn * (gn + k));
                const auto a2 = gn * a1;
                const auto a3 = gn * a2;
                const auto m1 = k * (a * a - 1.0f);

                for (size_t ch = 0; ch < 2; ++ch)
                {
                    const auto in = channels[ch][i];
                    main.tick (ch, in, a1, a2, a3, v1, v2);
                    channels[ch][i] = in + m1 * v1;
                }
            }
            break;

        case BandType::highShelf:
            for (int i = 0; i < numSamples; ++i)
            {
                const auto a = amp.next();
                const auto gn = g.next() * sqrtAmp.next();
                const auto k = invQ.next();
                mix.next();

                const auto a1 = 1.0f / (1.0f + gn * (gn + k));
                const auto a2 = gn * a1;
                const auto a3 = gn * a2;
                const auto m0 = a * a;
                const auto m1 = k * (1.0f - a) * a;
                const auto m2 = 1.0f - a * a;

                for (size_t ch = 0; ch < 2; ++ch)
                {
                    const auto in = channels[ch][i];
                    main.tick (ch, in, a1, a2, a3, v1, v2);
                    channels[ch][i] = m0 * in + m1 * v1 + m2 * v2;
                }
            }
            break;
    }
}

//==============================================================================
ResonanceSuppressor::ResonanceSuppressor()
{
    // Periodic Hann: applied twice (analysis and synthesis), its square sums to 1.5 at 75 % overlap.
    for (size_t i = 0; i < window.size(); ++i)
        window[i] = (float) (0.5 - 0.5 * std::cos (juce::MathConstants<double>::twoPi * (double) i / kFftSize));
}

void ResonanceSuppressor::prepare (double sampleRate) noexcept
{
    rate = sampleRate;

    const auto binHz = rate / kFftSize;
    const auto hopRate = rate / kHopSize;
    attackCoeff = onePole (5.0, hopRate);
    releaseCoeff = onePole (80.0, hopRate);

    // Wide enough to bridge the gaps between the harmonics of a voice, so that a harmonic is
    // compared with its neighbouring harmonics rather than with the valley beside it.
    bridgeBins = juce::jmax (3, (int) std::ceil (220.0 / binHz));

    // The local average is taken over about 0.6 octave on each side, skipping the bin's own plateau.
    for (int k = 0; k < kNumBins; ++k)
    {
        auto& r = reference[(size_t) k];
        const auto minimumSpan = bridgeBins;
        const auto gap = bridgeBins + 2; // reach of the peak hold plus the Hann main lobe

        r.leftHi  = k - gap;
        r.leftLo  = juce::jmax (1, juce::jmin (r.leftHi - minimumSpan, (int) ((double) k * 0.66)));
        r.rightLo = k + gap + 1;
        r.rightHi = juce::jmin (kNumBins, juce::jmax (r.rightLo + minimumSpan, (int) ((double) k * 1.52)));
    }

    wetMix.reset (rate, 0.015);
    deltaMix.reset (rate, 0.015);
}

void ResonanceSuppressor::stop() noexcept
{
    running = false;
    primed = 0;
    reduction.fill (0.0f);

    for (auto& ring : outputRing)
        ring.fill (0.0f);

    for (auto& a : attenuation)
        a.store (0.0f, std::memory_order_relaxed);
}

void ResonanceSuppressor::reset (const Settings& s) noexcept
{
    settings = s;
    stop();

    for (auto& ring : inputRing)
        ring.fill (0.0f);

    position = hopCounter = 0;

    // After a reset the rings hold silence, which is already a valid delayed signal.
    running = settings.enabled;
    primed = running ? kFftSize : 0;
    wetMix.setCurrentAndTargetValue (settings.enabled ? 1.0f : 0.0f);
    deltaMix.setCurrentAndTargetValue (settings.delta ? 1.0f : 0.0f);
}

void ResonanceSuppressor::process (float* left, float* right, int numSamples, const Settings& s) noexcept
{
    settings = s;
    deltaMix.setTargetValue (s.delta ? 1.0f : 0.0f);

    if (s.enabled)
        running = true;

    float* const channels[] { left, right };

    for (int i = 0; i < numSamples; ++i)
    {
        // Overlap-add needs a full window of history before its output can be faded in.
        wetMix.setTargetValue (s.enabled && primed >= kFftSize ? 1.0f : 0.0f);
        const auto wet = wetMix.getNextValue();
        const auto delta = deltaMix.getNextValue();
        const auto p = (size_t) position;

        for (size_t ch = 0; ch < 2; ++ch)
        {
            const auto in = channels[ch][i];
            const auto original = inputRing[ch][p]; // exactly kFftSize samples old
            const auto processed = outputRing[ch][p];
            inputRing[ch][p] = in;
            outputRing[ch][p] = 0.0f;

            const auto selected = processed + delta * (original - 2.0f * processed);
            channels[ch][i] = in + wet * (selected - in);
        }

        position = (position + 1) & (kFftSize - 1);

        if (running)
            primed = juce::jmin (kFftSize, primed + 1);

        if (++hopCounter >= kHopSize)
        {
            hopCounter = 0;

            if (running)
                processFrame();
        }
    }

    if (running && ! s.enabled && ! wetMix.isSmoothing() && wetMix.getCurrentValue() <= 0.0f)
        stop();
}

void ResonanceSuppressor::processFrame() noexcept
{
    constexpr auto mask = (size_t) (kFftSize - 1);
    const auto start = (size_t) position;

    // Both channels share one complex transform: left in the real part, right in the imaginary.
    for (size_t i = 0; i < (size_t) kFftSize; ++i)
    {
        const auto src = (start + i) & mask;
        frame[i] = { inputRing[0][src] * window[i], inputRing[1][src] * window[i] };
    }

    fft.perform (frame.data(), spectrum.data(), false);
    updateGainReduction();

    // A real gain that is symmetric around Nyquist treats both channels identically.
    for (size_t k = 1; k < (size_t) kNumBins; ++k)
    {
        if (reduction[k] > 1.0e-3f)
        {
            const auto gain = std::pow (10.0f, reduction[k] * -0.05f);
            spectrum[k] *= gain;
            spectrum[(size_t) kFftSize - k] *= gain;
        }
    }

    fft.perform (spectrum.data(), frame.data(), true);

    constexpr auto overlapScale = 2.0f / 3.0f;

    for (size_t i = 0; i < (size_t) kFftSize; ++i)
    {
        const auto dst = (start + i) & mask;
        const auto w = window[i] * overlapScale;
        outputRing[0][dst] += frame[i].real() * w;
        outputRing[1][dst] += frame[i].imag() * w;
    }
}

void ResonanceSuppressor::updateGainReduction() noexcept
{
    // |L|^2 + |R|^2 recovered from the packed transform, scaled so a full-scale sine reads 0 dB.
    constexpr auto scale = 0.25f * (4.0f / kFftSize) * (4.0f / kFftSize);
    auto loudest = -200.0f;

    for (size_t k = 1; k < (size_t) kNumBins; ++k)
    {
        const auto power = (std::norm (spectrum[k]) + std::norm (spectrum[(size_t) kFftSize - k])) * scale;
        levelDb[k] = 10.0f * std::log10 (power + 1.0e-14f);
        loudest = juce::jmax (loudest, levelDb[k]);
    }

    levelDb[0] = levelDb[1];
    target.fill (0.0f);

    const auto maxCut = kMaxResoCutDb * settings.depth;

    if (loudest > -75.0f && maxCut > 0.01f)
    {
        // Ignoring anything 60 dB below the loudest bin keeps empty regions from dragging the
        // average down and making ordinary content look resonant.
        const auto floorDb = loudest - 60.0f;

        for (auto& level : levelDb)
            level = juce::jmax (level, floorDb);

        for (int k = 0; k < kNumBins; ++k)
        {
            const auto lo = juce::jmax (0, k - bridgeBins);
            const auto hi = juce::jmin (kNumBins - 1, k + bridgeBins);
            auto peak = levelDb[(size_t) lo];

            for (int j = lo + 1; j <= hi; ++j)
                peak = juce::jmax (peak, levelDb[(size_t) j]);

            peakDb[(size_t) k] = peak;
        }

        prefix[0] = 0.0;

        for (size_t k = 0; k < (size_t) kNumBins; ++k)
            prefix[k + 1] = prefix[k] + (double) peakDb[k];

        const auto average = [this] (int lo, int hi) noexcept
        {
            return hi > lo ? (float) ((prefix[(size_t) hi] - prefix[(size_t) lo]) / (double) (hi - lo)) : -200.0f;
        };

        const auto binHz = (float) (rate / kFftSize);
        const auto lowHz  = juce::jmin (settings.minFreq, settings.maxFreq);
        const auto highHz = juce::jmax (settings.minFreq, settings.maxFreq);
        const auto firstBin = juce::jlimit (2, kNumBins - 2, (int) std::ceil (lowHz / binHz));
        const auto lastBin  = juce::jlimit (firstBin, kNumBins - 2, (int) std::floor (highHz / binHz));

        // Higher selectivity: a bin must stand further above its surroundings to be treated.
        const auto margin = 1.0f + 7.0f * settings.selectivity;

        // Half-width of a notch: a quarter octave at minimum sharpness, 1/48 octave at maximum.
        const auto t = juce::jlimit (0.0f, 1.0f, (settings.sharpness - 0.1f) / 0.9f);
        const auto spread = std::exp2 (0.25f * std::pow (1.0f / 12.0f, t)) - 1.0f;

        for (int k = firstBin; k <= lastBin; ++k)
        {
            const auto level = levelDb[(size_t) k];

            if (level < levelDb[(size_t) k - 1] || level < levelDb[(size_t) k + 1] || level < -75.0f)
                continue; // only local maxima can be resonances

            // The mean of both sides follows the natural slope of a voice. It may not fall more than
            // 6 dB below the louder side, which leaves steep edges (a low-pass, say) alone.
            const auto& r = reference[(size_t) k];
            const auto leftDb = average (r.leftLo, r.leftHi);
            const auto rightDb = average (r.rightLo, r.rightHi);
            const auto surroundings = juce::jmax (0.5f * (leftDb + rightDb), juce::jmax (leftDb, rightDb) - 6.0f);
            const auto over = level - surroundings - margin;

            if (over <= 0.0f)
                continue;

            const auto cut = maxCut * std::tanh (over / maxCut);

            // Flat over the Hann main lobe (+-2 bins), then a raised-cosine skirt.
            const auto skirt = 1.0f + (float) k * spread;
            const auto reach = 2 + (int) skirt;

            // Skirts stop at the range limits: nothing outside them is ever touched.
            for (int j = juce::jmax (firstBin, k - reach); j <= juce::jmin (lastBin, k + reach); ++j)
            {
                const auto distance = juce::jmax (0.0f, (float) std::abs (j - k) - 2.0f) / (skirt + 1.0f);
                const auto shape = 0.5f + 0.5f * std::cos (juce::MathConstants<float>::pi * juce::jmin (1.0f, distance));
                target[(size_t) j] = juce::jmax (target[(size_t) j], cut * shape);
            }
        }
    }

    for (size_t k = 0; k < (size_t) kNumBins; ++k)
    {
        auto& r = reduction[k];
        r += (target[k] - r) * (target[k] > r ? attackCoeff : releaseCoeff);

        if (r < 1.0e-4f)
            r = 0.0f;

        attenuation[k].store (r, std::memory_order_relaxed);
    }
}

//==============================================================================
const std::array<LevelLearner::Target, kNumBands> LevelLearner::targets
{ {
    // freq,    Q,      gain,  range, threshold relative to the learned average level
    { 90.0f,    0.707f, 0.0f,  0.0f,  0.0f },
    { 260.0f,   1.4f,  -1.0f, -4.5f, -1.0f },
    { 520.0f,   1.8f,  -0.5f, -3.5f, -1.0f },
    { 2800.0f,  1.2f,   1.0f,  3.0f, -2.0f },
    { 6500.0f,  3.2f,   0.0f, -6.0f,  4.0f },
    { 12000.0f, 0.707f, 1.5f,  2.5f, -3.0f }
} };

void LevelLearner::prepare (double sampleRate) noexcept
{
    const auto intervalRate = sampleRate / kInterval;
    attackCoeff = onePole (1.0, sampleRate);
    releaseCoeff = onePole (80.0, sampleRate);
    averageCoeff = onePole (3000.0, intervalRate);
    updatesNeeded = juce::jmax (1, (int) intervalRate); // one second above the gate
    counter = 0;
    learned = false;

    for (size_t b = 0; b < detectors.size(); ++b)
    {
        auto& d = detectors[b];
        d = {};

        const auto g = (float) std::tan (juce::MathConstants<double>::pi
                                         * limitFrequency (targets[b].freq, sampleRate) / sampleRate);
        d.k = 1.0f / targets[b].q;
        d.a1 = 1.0f / (1.0f + g * (g + d.k));
        d.a2 = g * d.a1;
        d.a3 = g * d.a2;
        levels[b] = kGateDb;
    }
}

void LevelLearner::process (const float* left, const float* right, int numSamples) noexcept
{
    float v1 = 0.0f, v2 = 0.0f;

    for (int i = 0; i < numSamples; ++i)
    {
        for (auto& d : detectors)
        {
            d.filter.tick (0, left[i], d.a1, d.a2, d.a3, v1, v2);
            auto level = std::abs (v1);
            d.filter.tick (1, right[i], d.a1, d.a2, d.a3, v1, v2);
            level = juce::jmax (level, std::abs (v1)) * d.k;
            d.envelope += (level - d.envelope) * (level > d.envelope ? attackCoeff : releaseCoeff);
        }

        if (++counter < kInterval)
            continue;

        counter = 0;

        for (size_t b = 0; b < detectors.size(); ++b)
        {
            auto& d = detectors[b];
            const auto level = toDb (d.envelope);

            if (level <= kGateDb)
                continue;

            // A running mean at first, turning into a three-second average.
            d.updates = juce::jmin (d.updates + 1, updatesNeeded * 60);
            d.average += (level - d.average) * juce::jmax (averageCoeff, 1.0f / (float) d.updates);
            levels[b].store (d.average, std::memory_order_relaxed);
        }

        if (detectors[1].updates >= updatesNeeded)
            learned.store (true, std::memory_order_relaxed);
    }
}

//==============================================================================
namespace
{
    /** Long-term average speech spectrum in third-octave levels (after Byrne et al., 1994), with a
        gentle lift from 1 kHz upwards towards the balance of a mixed vocal. */
    float referenceDb (float frequency) noexcept
    {
        static constexpr std::array<std::pair<float, float>, 25> points
        { {
            { 63.0f, 38.6f },   { 80.0f, 43.5f },   { 100.0f, 54.4f },  { 125.0f, 57.7f },   { 160.0f, 56.8f },
            { 200.0f, 60.2f },  { 250.0f, 60.3f },  { 315.0f, 59.0f },  { 400.0f, 62.1f },   { 500.0f, 62.1f },
            { 630.0f, 60.5f },  { 800.0f, 56.8f },  { 1000.0f, 53.7f }, { 1250.0f, 53.0f },  { 1600.0f, 52.0f },
            { 2000.0f, 48.7f }, { 2500.0f, 48.1f }, { 3150.0f, 46.8f }, { 4000.0f, 45.6f },  { 5000.0f, 44.5f },
            { 6300.0f, 44.3f }, { 8000.0f, 43.7f }, { 10000.0f, 43.4f }, { 12500.0f, 41.3f }, { 16000.0f, 40.7f }
        } };

        const auto lift = juce::jlimit (0.0f, 4.0f, 1.6f * std::log2 (frequency / 1000.0f));

        if (frequency <= points.front().first)
            return points.front().second;

        for (size_t i = 1; i < points.size(); ++i)
        {
            if (frequency <= points[i].first)
            {
                const auto t = std::log (frequency / points[i - 1].first) / std::log (points[i].first / points[i - 1].first);
                return points[i - 1].second + t * (points[i].second - points[i - 1].second) + lift;
            }
        }

        return points.back().second + lift;
    }

    float percentile (std::vector<float> values, float fraction)
    {
        if (values.empty())
            return 0.0f;

        const auto position = values.begin() + (std::ptrdiff_t) (fraction * (float) (values.size() - 1));
        std::nth_element (values.begin(), position, values.end());
        return *position;
    }

    float powerToDb (float power) noexcept
    {
        return 10.0f * std::log10 (juce::jmax (power, 1.0e-12f));
    }
}

float VocalAnalyser::bandFrequency (float index) noexcept
{
    return kLowestBandHz * std::exp2 (index / (float) kBandsPerOctave);
}

void VocalAnalyser::start (double sampleRate)
{
    listening = false;
    rate = sampleRate;

    // About 12 Hz per bin at any sample rate, which resolves the harmonics of a low voice.
    const auto order = juce::jlimit (11, 15, juce::roundToInt (std::log2 (rate / 11.7)));
    size = 1 << order;
    fft = std::make_unique<juce::dsp::FFT> (order);

    window.resize ((size_t) size);
    juce::dsp::WindowingFunction<float>::fillWindowingTables (window.data(), (size_t) size,
                                                              juce::dsp::WindowingFunction<float>::hann, false);
    history.assign ((size_t) size, 0.0f);
    transform.assign ((size_t) size * 2, 0.0f);
    cumulative.assign ((size_t) size / 2 + 2, 0.0);
    frames.clear();
    filled = usableFrames = 0;

    // Drop anything left over from an earlier run before letting the audio thread in.
    while (fifo.pull (history.data(), size) > 0) {}

    listening.store (true, std::memory_order_release);
}

float VocalAnalyser::getProgress() const noexcept
{
    if (size == 0)
        return 0.0f;

    const auto seconds = (double) usableFrames * (size / 2) / rate;
    return juce::jlimit (0.0f, 1.0f, (float) seconds / kSecondsNeeded);
}

float VocalAnalyser::getLoudest() const noexcept
{
    auto loudest = -200.0f;

    for (const auto& frame : frames)
        loudest = juce::jmax (loudest, frame.level);

    return loudest;
}

std::vector<const VocalAnalyser::Frame*> VocalAnalyser::getUsableFrames() const
{
    // Breaths, room noise and headphone bleed lie well below the voice itself.
    const auto gate = juce::jmax (-55.0f, getLoudest() - 30.0f);
    std::vector<const Frame*> usable;

    for (const auto& frame : frames)
        if (frame.level > gate)
            usable.push_back (&frame);

    return usable;
}

bool VocalAnalyser::update (double sampleRate)
{
    if (! isListening())
        return false;

    if (! juce::exactlyEqual (sampleRate, rate))
    {
        start (sampleRate);
        return false;
    }

    const auto framesBefore = frames.size();

    for (int count; (count = fifo.pull (history.data() + filled, size - filled)) > 0;)
    {
        filled += count;

        if (filled == size)
        {
            analyseFrame();
            std::copy (history.begin() + size / 2, history.end(), history.begin());
            filled = size / 2;
        }
    }

    if (frames.size() != framesBefore)
        usableFrames = (int) getUsableFrames().size();

    if (getProgress() < 1.0f)
        return false;

    listening = false;
    return true;
}

void VocalAnalyser::analyseFrame()
{
    std::fill (transform.begin(), transform.end(), 0.0f);
    juce::FloatVectorOperations::multiply (transform.data(), history.data(), window.data(), size);
    fft->performFrequencyOnlyForwardTransform (transform.data(), true);

    // Scaled so that the powers add up to the mean square of the signal (Hann: 3/8 of N).
    const auto scale = 2.0 / (0.375 * (double) size * (double) size);
    cumulative[0] = 0.0;

    for (int k = 0; k <= size / 2; ++k)
        cumulative[(size_t) k + 1] = cumulative[(size_t) k] + scale * (double) transform[(size_t) k] * (double) transform[(size_t) k];

    const auto powerBelow = [this] (float frequency)
    {
        const auto position = juce::jlimit (0.0, (double) (size / 2), (double) frequency * size / rate + 0.5);
        const auto index = (size_t) position;
        return cumulative[index] + (position - (double) index) * (cumulative[index + 1] - cumulative[index]);
    };

    Frame frame;

    for (int b = 0; b < kNumPowerBands; ++b)
        frame.power[(size_t) b] = (float) juce::jmax (0.0, powerBelow (bandFrequency ((float) b + 0.5f))
                                                         - powerBelow (bandFrequency ((float) b - 0.5f)));

    const auto voicePower = (float) (powerBelow (4000.0f) - powerBelow (80.0f));
    const auto hissPower = (float) (powerBelow (13000.0f) - powerBelow (4000.0f));
    frame.level = powerToDb (voicePower + hissPower);
    frame.sibilant = hissPower > voicePower;
    frame.pitch = frame.sibilant ? 0.0f : findPitch();

    // Bounded, so that leaving it armed over quiet noise cannot grow without limit.
    if (frames.size() >= 4096)
        frames.erase (frames.begin(), frames.begin() + 2048);

    frames.push_back (frame);
}

float VocalAnalyser::findPitch()
{
    // Autocorrelation: the inverse transform of the power spectrum, using the range below 1.5 kHz.
    const auto lastBin = (int) (1500.0 * size / rate);
    std::vector<float> work ((size_t) size * 2, 0.0f);

    for (int k = 1; k <= lastBin; ++k)
        work[(size_t) k * 2] = transform[(size_t) k] * transform[(size_t) k];

    fft->performRealOnlyInverseTransform (work.data());

    const auto shortest = (int) (rate / 500.0);
    const auto longest = juce::jmin (size / 2, (int) (rate / 70.0));
    auto best = 0.0f;

    for (int lag = shortest; lag <= longest; ++lag)
        best = juce::jmax (best, work[(size_t) lag]);

    if (best < 0.4f * work[0])
        return 0.0f;

    // The first strong peak, rather than the strongest, avoids landing an octave too low.
    for (int lag = shortest + 1; lag < longest; ++lag)
    {
        const auto value = work[(size_t) lag];

        if (value > 0.85f * best && value >= work[(size_t) lag - 1] && value >= work[(size_t) lag + 1])
            return (float) (rate / lag);
    }

    return 0.0f;
}

float VocalAnalyser::detectorLevelDb (const Frame& frame, float frequency, float q) noexcept
{
    // What the band's own side-chain detector reads: a unity-peak band-pass, on a peak scale.
    auto power = 0.0f;

    for (int b = 0; b < kNumPowerBands; ++b)
    {
        const auto ratio = bandFrequency ((float) b) / frequency;
        const auto detune = q * (ratio - 1.0f / ratio);
        power += frame.power[(size_t) b] / (1.0f + detune * detune);
    }

    return powerToDb (2.0f * power);
}

VocalAnalyser::Settings VocalAnalyser::calculateSettings() const
{
    std::vector<const Frame*> voiced, sibilant;
    std::vector<float> pitches;

    for (const auto* frame : getUsableFrames())
    {
        (frame->sibilant ? sibilant : voiced).push_back (frame);

        if (frame->pitch > 0.0f)
            pitches.push_back (frame->pitch);
    }

    if (voiced.empty())
        voiced = sibilant;

    // Average spectrum of the sung or spoken parts, smoothed over half an octave, against the reference.
    std::array<float, kNumPowerBands> average {}, deviation {};

    for (const auto* frame : voiced)
        for (size_t b = 0; b < average.size(); ++b)
            average[b] += frame->power[b] / (float) voiced.size();

    for (int b = 0; b < kNumPowerBands; ++b)
    {
        auto power = 0.0f, reference = 0.0f;

        for (int j = juce::jmax (0, b - 3); j <= juce::jmin (kNumPowerBands - 1, b + 3); ++j)
        {
            power += average[(size_t) j];
            reference += std::pow (10.0f, referenceDb (bandFrequency ((float) j)) * 0.1f);
        }

        deviation[(size_t) b] = powerToDb (power) - powerToDb (reference);
    }

    const auto toBand = [] (float frequency)
    {
        return juce::jlimit (0, kNumPowerBands - 1,
                             juce::roundToInt ((float) kBandsPerOctave * std::log2 (frequency / kLowestBandHz)));
    };

    const auto meanDeviation = [&] (float low, float high)
    {
        const auto first = toBand (low), last = toBand (high);
        auto sum = 0.0f;

        for (int b = first; b <= last; ++b)
            sum += deviation[(size_t) b];

        return sum / (float) (last - first + 1);
    };

    // The median, so that one strong build-up or hole does not shift the level it is judged against.
    const auto overall = percentile ({ deviation.begin() + toBand (200.0f), deviation.begin() + toBand (5000.0f) + 1 }, 0.5f);

    for (auto& d : deviation)
        d -= overall;

    struct Extreme { float frequency, amount; };

    const auto find = [&] (float low, float high, bool highest)
    {
        auto best = toBand (low);

        for (int b = best; b <= toBand (high); ++b)
            if (highest ? deviation[(size_t) b] > deviation[(size_t) best] : deviation[(size_t) b] < deviation[(size_t) best])
                best = b;

        return Extreme { bandFrequency ((float) best), deviation[(size_t) best] };
    };

    const auto levels = [] (const std::vector<const Frame*>& source, float frequency, float q)
    {
        std::vector<float> result;

        for (const auto* frame : source)
            result.push_back (detectorLevelDb (*frame, frequency, q));

        return result;
    };

    const auto limitThreshold = [] (float decibels) { return juce::jlimit (-48.0f, 0.0f, decibels); };

    Settings settings {};

    // 1: high-pass, safely below the lowest notes.
    const auto lowPitch = pitches.size() >= 5 ? percentile (pitches, 0.1f) : 0.0f;
    const auto middlePitch = pitches.size() >= 5 ? percentile (pitches, 0.5f) : 0.0f;
    settings[0] = { lowPitch > 0.0f ? juce::jlimit (55.0f, 160.0f, lowPitch * 0.65f) : 85.0f,
                    0.0f, 0.707f, 0.0f, kBandDefaults[0].thresh };

    // 2 and 3: the worst build-up in the low-mids and mids. Half of the excess is taken out all the
    // time, and louder phrases, where build-up is most audible, are turned down further.
    const auto setBuildUpBand = [&] (int index, float low, float high, float q)
    {
        const auto excess = find (low, high, true);
        const auto cut = -juce::jlimit (0.0f, 6.0f, 0.5f * (excess.amount - 1.0f));
        const auto loudness = levels (voiced, excess.frequency, q);
        const auto swing = percentile (loudness, 0.9f) - percentile (loudness, 0.5f);

        settings[(size_t) index] = { excess.frequency, cut, q, -juce::jlimit (1.5f, 6.0f, 0.6f * swing),
                                     limitThreshold (percentile (loudness, 0.4f)) };
    };

    setBuildUpBand (1, juce::jlimit (150.0f, 280.0f, middlePitch), 420.0f, 1.3f);
    setBuildUpBand (2, 480.0f, 1200.0f, 1.6f);

    // 4: presence. A harsh voice is cut where it sticks out most, a dull one lifted where it lacks most.
    {
        const auto harsh = find (2000.0f, 5000.0f, true);
        const auto dull = find (2000.0f, 5000.0f, false);
        const auto isHarsh = harsh.amount > 3.0f && harsh.amount > -dull.amount;
        const auto& chosen = isHarsh ? harsh : dull;
        const auto gain = isHarsh ? -juce::jlimit (0.0f, 4.0f, 0.5f * (harsh.amount - 1.0f))
                                  : juce::jlimit (0.0f, 4.5f, -0.5f * (dull.amount + 1.0f));
        constexpr auto q = 1.1f;

        settings[3] = { chosen.frequency, gain, q, isHarsh ? -3.0f : 1.5f,
                        limitThreshold (percentile (levels (voiced, chosen.frequency, q), 0.5f)) };
    }

    // 5: de-esser, tuned to where this singer's sibilants actually peak.
    constexpr auto deEssQ = 2.5f;
    const auto hasSibilants = sibilant.size() >= 3;
    settings[4] = { kBandDefaults[4].freq, 0.0f, deEssQ, -3.0f,
                    limitThreshold (percentile (levels (voiced, kBandDefaults[4].freq, deEssQ), 0.95f)) };

    if (hasSibilants)
    {
        const auto low = toBand (4500.0f), high = toBand (11000.0f);
        auto strongest = 0.0f;

        for (int b = low; b <= high; ++b)
        {
            auto power = 0.0f;

            for (const auto* frame : sibilant)
                for (int j = b - 3; j <= juce::jmin (kNumPowerBands - 1, b + 3); ++j)
                    power += frame->power[(size_t) j];

            if (power > strongest)
            {
                strongest = power;
                settings[4].freq = bandFrequency ((float) b);
            }
        }

        std::vector<float> voicedLevels, sibilantLevels;

        for (const auto* frame : voiced)
            voicedLevels.push_back (frame->level);

        for (const auto* frame : sibilant)
            sibilantLevels.push_back (frame->level);

        // The louder the sibilants are next to the voice, the harder they are turned down.
        const auto excess = percentile (sibilantLevels, 0.5f) - percentile (voicedLevels, 0.5f) + 12.0f;
        const auto essLevel = percentile (levels (sibilant, settings[4].freq, deEssQ), 0.5f);
        const auto voiceLevel = percentile (levels (voiced, settings[4].freq, deEssQ), 0.9f);
        settings[4].dynRange = -juce::jlimit (3.0f, 10.0f, 3.0f + 0.5f * excess);
        settings[4].thresh = limitThreshold (juce::jmax (essLevel - 10.0f, juce::jmin (voiceLevel, essLevel - 4.0f)));
    }

    // 6: air. A nearly empty top end is a limited recording, where a big boost would only add hiss.
    {
        constexpr auto frequency = 11000.0f, q = 0.707f;
        const auto top = meanDeviation (9000.0f, 15000.0f);
        const auto gain = juce::jlimit (-3.0f, top < -20.0f ? 1.5f : 5.0f, -0.4f * (top + 1.0f));

        settings[5] = { frequency, gain, q, 0.0f, kBandDefaults[5].thresh };

        // Any lift backs off again on sibilants, so that adding air does not undo the de-esser.
        if (hasSibilants && gain > 0.0f)
        {
            settings[5].dynRange = -juce::jmin (3.0f, gain);
            settings[5].thresh = limitThreshold (percentile (levels (sibilant, frequency, q), 0.5f) - 10.0f);
        }
    }

    return settings;
}

//==============================================================================
juce::AudioProcessorValueTreeState::ParameterLayout VoxDynAudioProcessor::createLayout()
{
    using FloatParam = juce::AudioParameterFloat;
    using BoolParam  = juce::AudioParameterBool;
    using Range      = juce::NormalisableRange<float>;
    using Attributes = juce::AudioParameterFloatAttributes;

    const auto id = [] (const juce::String& name) { return juce::ParameterID { name, 1 }; };

    const auto withCentre = [] (float lo, float hi, float centre)
    {
        Range range (lo, hi);
        range.setSkewForCentre (centre);
        return range;
    };

    const auto number = [] (int decimals, const char* unit)
    {
        const juce::String suffix (unit);

        return Attributes()
            .withLabel (suffix.trim())
            .withStringFromValueFunction ([decimals, suffix] (float v, int)
            {
                // Avoids showing "-0.0".
                const auto shown = std::abs (v) < 0.5f * std::pow (10.0f, (float) -decimals) ? 0.0f : v;
                return juce::String (shown, decimals) + suffix;
            })
            .withValueFromStringFunction ([] (const juce::String& text) { return text.getFloatValue(); });
    };

    const auto frequency = Attributes()
        .withLabel ("Hz")
        .withStringFromValueFunction ([] (float v, int)
        {
            return v >= 1000.0f ? juce::String (v * 0.001f, 2) + " kHz"
                                : juce::String (juce::roundToInt (v)) + " Hz";
        })
        .withValueFromStringFunction ([] (const juce::String& text)
        {
            return text.getFloatValue() * (text.containsIgnoreCase ("k") ? 1000.0f : 1.0f);
        });

    const Range decibels (-18.0f, 18.0f);

    juce::AudioProcessorValueTreeState::ParameterLayout layout;

    for (int b = 0; b < kNumBands; ++b)
    {
        const auto& d = kBandDefaults[(size_t) b];
        const auto prefix = "Band " + juce::String (b + 1) + " ";

        auto group = std::make_unique<juce::AudioProcessorParameterGroup> (
            "band" + juce::String (b + 1), "Band " + juce::String (b + 1) + " " + d.name, "|");

        group->addChild (
            std::make_unique<BoolParam>  (id (ids::band (b, ids::active)), prefix + "Active", true),
            std::make_unique<FloatParam> (id (ids::band (b, ids::freq)), prefix + "Freq",
                                          withCentre (20.0f, 20000.0f, 632.456f), d.freq, frequency),
            std::make_unique<FloatParam> (id (ids::band (b, ids::gain)), prefix + "Gain", decibels, d.gain, number (1, " dB")),
            std::make_unique<FloatParam> (id (ids::band (b, ids::q)), prefix + "Q",
                                          withCentre (0.2f, 10.0f, 1.414f), d.q, number (2, "")),
            std::make_unique<FloatParam> (id (ids::band (b, ids::dynRange)), prefix + "Dyn Range", decibels, d.dynRange, number (1, " dB")),
            std::make_unique<FloatParam> (id (ids::band (b, ids::thresh)), prefix + "Threshold",
                                          Range (-48.0f, 0.0f), d.thresh, number (1, " dB")),
            std::make_unique<FloatParam> (id (ids::band (b, ids::attack)), prefix + "Attack",
                                          withCentre (0.5f, 100.0f, 10.0f), d.attack, number (1, " ms")),
            std::make_unique<FloatParam> (id (ids::band (b, ids::release)), prefix + "Release",
                                          withCentre (10.0f, 500.0f, 100.0f), d.release, number (0, " ms")));

        layout.add (std::move (group));
    }

    layout.add (
        std::make_unique<FloatParam> (id (ids::outputGain), "Output Gain", Range (-24.0f, 24.0f), 0.0f, number (1, " dB")),
        std::make_unique<BoolParam>  (id (ids::oversampling2x), "2x Oversampling", false),
        std::make_unique<BoolParam>  (id (ids::deEssLookahead), "De-Esser Lookahead", false),
        std::make_unique<FloatParam> (id (ids::deEssLookaheadMs), "De-Esser Lookahead Time",
                                      Range (0.5f, kMaxLookaheadMs), 3.0f, number (1, " ms")),
        std::make_unique<BoolParam>  (id (ids::resoEnabled), "Auto-Reso", true),
        std::make_unique<FloatParam> (id (ids::resoDepth), "Reso Depth", Range (0.0f, 100.0f), 35.0f, number (0, " %")),
        std::make_unique<FloatParam> (id (ids::resoSharpness), "Reso Sharpness", Range (0.1f, 1.0f), 0.65f, number (2, "")),
        std::make_unique<FloatParam> (id (ids::resoSelectivity), "Reso Selectivity", Range (0.0f, 1.0f), 0.55f, number (2, "")),
        std::make_unique<FloatParam> (id (ids::resoMinFreq), "Reso Min Freq",
                                      withCentre (200.0f, 4000.0f, 900.0f), 300.0f, frequency),
        std::make_unique<FloatParam> (id (ids::resoMaxFreq), "Reso Max Freq",
                                      withCentre (3000.0f, 16000.0f, 7000.0f), 10000.0f, frequency),
        std::make_unique<BoolParam>  (id (ids::resoDelta), "Reso Delta Listen", false));

    return layout;
}

//==============================================================================
VoxDynAudioProcessor::VoxDynAudioProcessor()
    : AudioProcessor (BusesProperties()
                          .withInput  ("Input",  juce::AudioChannelSet::stereo(), true)
                          .withOutput ("Output", juce::AudioChannelSet::stereo(), true)),
      apvts (*this, nullptr, "VoxDynEQState", createLayout()),
      oversampler (2, 1, juce::dsp::Oversampling<float>::filterHalfBandPolyphaseIIR, true, true),
      oversamplerLatency ([this]
      {
          // The whole-sample latency is only known once the internal alignment delay has been set up.
          oversampler.initProcessing ((size_t) kChunk);
          return juce::roundToInt (oversampler.getLatencyInSamples());
      }())
{
    const auto raw = [this] (const juce::String& name)
    {
        auto* value = apvts.getRawParameterValue (name);
        jassert (value != nullptr);
        return value;
    };

    for (int b = 0; b < kNumBands; ++b)
        bandParams[(size_t) b] = { raw (ids::band (b, ids::active)),   raw (ids::band (b, ids::freq)),
                                   raw (ids::band (b, ids::gain)),     raw (ids::band (b, ids::q)),
                                   raw (ids::band (b, ids::dynRange)), raw (ids::band (b, ids::thresh)),
                                   raw (ids::band (b, ids::attack)),   raw (ids::band (b, ids::release)) };

    outputGainParam      = raw (ids::outputGain);
    oversamplingParam    = raw (ids::oversampling2x);
    lookaheadParam       = raw (ids::deEssLookahead);
    lookaheadMsParam     = raw (ids::deEssLookaheadMs);
    resoEnabledParam     = raw (ids::resoEnabled);
    resoDepthParam       = raw (ids::resoDepth);
    resoSharpnessParam   = raw (ids::resoSharpness);
    resoSelectivityParam = raw (ids::resoSelectivity);
    resoMinFreqParam     = raw (ids::resoMinFreq);
    resoMaxFreqParam     = raw (ids::resoMaxFreq);
    resoDeltaParam       = raw (ids::resoDelta);

    startTimerHz (10);
}

VoxDynAudioProcessor::~VoxDynAudioProcessor()
{
    stopTimer();
}

//==============================================================================
bool VoxDynAudioProcessor::isBusesLayoutSupported (const BusesLayout& layouts) const
{
    const auto in = layouts.getMainInputChannelSet();
    const auto out = layouts.getMainOutputChannelSet();
    const auto mono = juce::AudioChannelSet::mono();
    const auto stereo = juce::AudioChannelSet::stereo();

    return (in == out && (out == mono || out == stereo)) || (in == mono && out == stereo);
}

int VoxDynAudioProcessor::getLookaheadSamples() const noexcept
{
    return lookaheadParam->load() > 0.5f
             ? juce::roundToInt ((double) lookaheadMsParam->load() * 0.001 * currentRate.load())
             : 0;
}

int VoxDynAudioProcessor::calculateLatency() const noexcept
{
    return (oversamplingParam->load() > 0.5f ? oversamplerLatency : 0)
         + getLookaheadSamples()
         + (resoEnabledParam->load() > 0.5f ? kFftSize : 0);
}

ResonanceSuppressor::Settings VoxDynAudioProcessor::getResonanceSettings() const noexcept
{
    ResonanceSuppressor::Settings reso;
    reso.enabled     = resoEnabledParam->load() > 0.5f;
    reso.delta       = resoDeltaParam->load() > 0.5f;
    reso.depth       = resoDepthParam->load() * 0.01f;
    reso.sharpness   = resoSharpnessParam->load();
    reso.selectivity = resoSelectivityParam->load();
    reso.minFreq     = resoMinFreqParam->load();
    reso.maxFreq     = resoMaxFreqParam->load();
    return reso;
}

double VoxDynAudioProcessor::getTailLengthSeconds() const
{
    return (double) calculateLatency() / currentRate.load();
}

void VoxDynAudioProcessor::timerCallback()
{
    // Parameters can change on the audio thread, where notifying the host is not allowed, so the
    // latency is reported from here. Waiting for it to settle avoids a burst of host restarts
    // while the look-ahead time is being dragged.
    const auto latency = calculateLatency();

    if (latency == pendingLatency && latency != getLatencySamples())
        setLatencySamples (latency);

    pendingLatency = latency;

    if (vocalAnalyser.update (currentRate.load()))
        applyVocalAnalysis();
}

//==============================================================================
void VoxDynAudioProcessor::prepareToPlay (double sampleRate, int)
{
    currentRate = sampleRate;

    const auto maxLookahead = (int) std::ceil (sampleRate * kMaxLookaheadMs * 0.001) + 1;

    for (auto& ring : lookaheadRing)
        ring.assign ((size_t) juce::nextPowerOfTwo (maxLookahead * 2 + 2), 0.0f);

    for (auto& ring : bypassRing)
        ring.assign ((size_t) juce::nextPowerOfTwo (maxLookahead + kFftSize + oversamplerLatency + 2), 0.0f);

    oversampler.initProcessing ((size_t) kChunk);
    duckStep = (float) (1.0 / (0.005 * sampleRate));
    outputGain.reset (sampleRate, 0.03);
    bypassMix.reset (sampleRate, 0.01);

    learner.prepare (sampleRate);
    suppressor.prepare (sampleRate);
    resetDsp();
    setLatencySamples (calculateLatency());
}

void VoxDynAudioProcessor::releaseResources() {}

void VoxDynAudioProcessor::reset()
{
    resetDsp();
}

void VoxDynAudioProcessor::configureFilterRate (bool oversampled) noexcept
{
    oversamplingActive = oversampled;
    const auto rate = currentRate.load() * (oversampled ? 2.0 : 1.0);
    filterRate = rate;

    oversampler.reset();

    for (size_t b = 0; b < bands.size(); ++b)
        bands[b].prepare (kBandDefaults[b].type, rate);

    for (auto& ring : lookaheadRing)
        std::fill (ring.begin(), ring.end(), 0.0f);

    lookaheadWrite = 0;
    lookaheadDelay = lookaheadNextDelay = getLookaheadSamples() * (oversampled ? 2 : 1);
    lookaheadFade = 1.0f;
    lookaheadFadeStep = (float) (1.0 / (0.01 * rate));
    tickPhase = 0;
}

void VoxDynAudioProcessor::resetDsp() noexcept
{
    configureFilterRate (oversamplingParam->load() > 0.5f);

    for (auto& ring : bypassRing)
        std::fill (ring.begin(), ring.end(), 0.0f);

    bypassWrite = 0;
    duckGain = 1.0f;
    duckHold = 0;
    outputGain.setCurrentAndTargetValue (juce::Decibels::decibelsToGain (outputGainParam->load()));
    bypassMix.setCurrentAndTargetValue (0.0f);
    suppressor.reset (getResonanceSettings());

    for (auto& value : bandDynamicDb)
        value = 0.0f;
}

void VoxDynAudioProcessor::pushBandSettings() noexcept
{
    for (size_t b = 0; b < bands.size(); ++b)
    {
        const auto& p = bandParams[b];
        bands[b].setSettings ({ p.active->load() > 0.5f, p.freq->load(), p.gain->load(), p.q->load(),
                                p.dynRange->load(), p.thresh->load(), p.attack->load(), p.release->load() });
    }
}

//==============================================================================
void VoxDynAudioProcessor::processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&)
{
    processInternal (buffer, false);
}

void VoxDynAudioProcessor::processBlockBypassed (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&)
{
    processInternal (buffer, true);
}

void VoxDynAudioProcessor::processInternal (juce::AudioBuffer<float>& buffer, bool bypassed) noexcept
{
    const juce::ScopedNoDenormals noDenormals;

    const auto numInputs = getMainBusNumInputChannels();
    const auto numOutputs = getMainBusNumOutputChannels();
    const auto numSamples = buffer.getNumSamples();

    if (numInputs < 1 || numOutputs < 1 || buffer.getNumChannels() < juce::jmax (numInputs, numOutputs)
        || bypassRing[0].empty())
        return;

    for (int offset = 0; offset < numSamples; offset += kChunk)
    {
        const auto count = juce::jmin (kChunk, numSamples - offset);

        // Mono is processed as two identical channels.
        for (int ch = 0; ch < 2; ++ch)
        {
            const auto* source = buffer.getReadPointer (juce::jmin (ch, numInputs - 1), offset);
            auto& destination = work[(size_t) ch];

            // A single NaN or infinity from upstream would otherwise stay in the filters forever.
            for (int i = 0; i < count; ++i)
                destination[(size_t) i] = std::isfinite (source[i]) ? source[i] : 0.0f;
        }

        processChunk (count, bypassed);

        for (int ch = 0; ch < juce::jmin (2, numOutputs); ++ch)
            buffer.copyFrom (ch, offset, work[(size_t) ch].data(), count);
    }

    for (int ch = numOutputs; ch < buffer.getNumChannels(); ++ch)
        buffer.clear (ch, 0, numSamples);
}

void VoxDynAudioProcessor::processChunk (int numSamples, bool bypassed) noexcept
{
    auto* left = work[0].data();
    auto* right = work[1].data();

    learner.process (left, right, numSamples);
    vocalAnalyser.push (left, right, numSamples);

    // Change the filter rate only once the output has been faded to silence.
    const auto wantsOversampling = oversamplingParam->load() > 0.5f;

    if (wantsOversampling != oversamplingActive && duckGain <= 0.0f)
    {
        configureFilterRate (wantsOversampling);
        duckHold = getLookaheadSamples() + 4 * oversamplerLatency; // stay muted until the delay has refilled
    }

    // Latency-aligned dry signal for bypass.
    {
        const auto delay = (oversamplingActive ? oversamplerLatency : 0)
                         + lookaheadNextDelay / (oversamplingActive ? 2 : 1)
                         + (resoEnabledParam->load() > 0.5f ? kFftSize : 0);
        const auto mask = (int) bypassRing[0].size() - 1;

        for (size_t ch = 0; ch < 2; ++ch)
        {
            auto write = bypassWrite;

            for (int i = 0; i < numSamples; ++i)
            {
                bypassRing[ch][(size_t) write] = work[ch][(size_t) i];
                dry[ch][(size_t) i] = bypassRing[ch][(size_t) ((write - delay) & mask)];
                write = (write + 1) & mask;
            }
        }

        bypassWrite = (bypassWrite + numSamples) & mask;
    }

    pushBandSettings();

    if (oversamplingActive)
    {
        float* const channels[] { left, right };
        juce::dsp::AudioBlock<float> block (channels, 2, (size_t) numSamples);
        auto upsampled = oversampler.processSamplesUp (block);
        processEq (upsampled.getChannelPointer (0), upsampled.getChannelPointer (1), (int) upsampled.getNumSamples());
        oversampler.processSamplesDown (block);
    }
    else
    {
        processEq (left, right, numSamples);
    }

    if (wantsOversampling != oversamplingActive || duckGain < 1.0f)
    {
        for (int i = 0; i < numSamples; ++i)
        {
            if (wantsOversampling != oversamplingActive)
                duckGain = juce::jmax (0.0f, duckGain - duckStep);
            else if (duckHold > 0)
                --duckHold;
            else
                duckGain = juce::jmin (1.0f, duckGain + duckStep);

            left[i] *= duckGain;
            right[i] *= duckGain;
        }
    }

    suppressor.process (left, right, numSamples, getResonanceSettings());

    outputGain.setTargetValue (juce::Decibels::decibelsToGain (outputGainParam->load()));
    bypassMix.setTargetValue (bypassed ? 1.0f : 0.0f);

    for (int i = 0; i < numSamples; ++i)
    {
        const auto gain = outputGain.getNextValue();
        const auto bypass = bypassMix.getNextValue();
        left[i]  = left[i]  * gain * (1.0f - bypass) + dry[0][(size_t) i] * bypass;
        right[i] = right[i] * gain * (1.0f - bypass) + dry[1][(size_t) i] * bypass;
    }

    analyserFifo.push (left, right, numSamples);

    for (size_t b = 0; b < bands.size(); ++b)
        bandDynamicDb[b].store (bypassed ? 0.0f : bands[b].getDynamicGainDb(), std::memory_order_relaxed);
}

void VoxDynAudioProcessor::processEq (float* left, float* right, int numSamples) noexcept
{
    float* const channels[] { left, right };
    const auto mask = (int) lookaheadRing[0].size() - 1;

    // A new delay time starts a cross-fade as soon as the previous one has finished.
    const auto wantedDelay = getLookaheadSamples() * (oversamplingActive ? 2 : 1);

    if (lookaheadFade >= 1.0f)
    {
        lookaheadDelay = lookaheadNextDelay;

        if (wantedDelay != lookaheadDelay)
        {
            lookaheadNextDelay = wantedDelay;
            lookaheadFade = 0.0f;
        }
    }

    for (int i = 0; i < numSamples; ++i)
    {
        lookaheadFade = juce::jmin (1.0f, lookaheadFade + lookaheadFadeStep);

        for (size_t ch = 0; ch < 2; ++ch)
        {
            auto& ring = lookaheadRing[ch];
            const auto in = channels[ch][i];
            ring[(size_t) lookaheadWrite] = in;

            const auto from = ring[(size_t) ((lookaheadWrite - lookaheadDelay) & mask)];
            const auto to   = ring[(size_t) ((lookaheadWrite - lookaheadNextDelay) & mask)];
            const auto out  = from + lookaheadFade * (to - from);

            undelayed[ch][(size_t) i] = in;
            delayed[ch][(size_t) i] = out;
            channels[ch][i] = out;
        }

        lookaheadWrite = (lookaheadWrite + 1) & mask;
    }

    for (int offset = 0; offset < numSamples;)
    {
        if (tickPhase == 0)
            for (auto& band : bands)
                band.beginTick();

        const auto count = juce::jmin (DynamicBand::kTick - tickPhase, numSamples - offset);

        for (int b = 0; b < kNumBands; ++b)
        {
            // The de-esser listens ahead of the delay; every other band listens in time with the audio.
            const auto& keySource = b == kDeEssBand ? undelayed : delayed;
            bands[(size_t) b].process (left + offset, right + offset,
                                       keySource[0].data() + offset, keySource[1].data() + offset, count);
        }

        offset += count;
        tickPhase = (tickPhase + count) % DynamicBand::kTick;
    }
}

//==============================================================================
float VoxDynAudioProcessor::getBandDynamicGainDb (int band) const noexcept
{
    return bandDynamicDb[(size_t) band].load (std::memory_order_relaxed);
}

void VoxDynAudioProcessor::setParameter (const juce::String& parameterID, float value)
{
    if (auto* parameter = apvts.getParameter (parameterID))
    {
        parameter->beginChangeGesture();
        parameter->setValueNotifyingHost (parameter->convertTo0to1 (value));
        parameter->endChangeGesture();
    }
}

void VoxDynAudioProcessor::toggleVocalAnalysis()
{
    if (vocalAnalyser.isListening())
        vocalAnalyser.cancel();
    else
        vocalAnalyser.start (currentRate.load());
}

void VoxDynAudioProcessor::applyVocalAnalysis()
{
    const auto settings = vocalAnalyser.calculateSettings();

    for (int b = 0; b < kNumBands; ++b)
    {
        const auto& s = settings[(size_t) b];
        const auto& d = kBandDefaults[(size_t) b];

        setParameter (ids::band (b, ids::active),   1.0f);
        setParameter (ids::band (b, ids::freq),     s.freq);
        setParameter (ids::band (b, ids::gain),     s.gain);
        setParameter (ids::band (b, ids::q),        s.q);
        setParameter (ids::band (b, ids::dynRange), s.dynRange);
        setParameter (ids::band (b, ids::thresh),   s.thresh);
        setParameter (ids::band (b, ids::attack),   d.attack);
        setParameter (ids::band (b, ids::release),  d.release);
    }

    ++numVocalAnalyses;
}

void VoxDynAudioProcessor::applySmartAutoEq()
{
    const auto useLearned = learner.hasLearned();

    for (int b = 0; b < kNumBands; ++b)
    {
        const auto& t = LevelLearner::targets[(size_t) b];
        const auto& d = kBandDefaults[(size_t) b];
        const auto level = learner.getLevelDb (b);

        setParameter (ids::band (b, ids::active),   1.0f);
        setParameter (ids::band (b, ids::freq),     t.freq);
        setParameter (ids::band (b, ids::q),        t.q);
        setParameter (ids::band (b, ids::gain),     t.gain);
        setParameter (ids::band (b, ids::dynRange), t.dynRange);
        setParameter (ids::band (b, ids::thresh),   useLearned ? juce::jlimit (-48.0f, 0.0f, level + t.thresholdOffset) : d.thresh);
        setParameter (ids::band (b, ids::attack),   d.attack);
        setParameter (ids::band (b, ids::release),  d.release);
    }
}

//==============================================================================
void VoxDynAudioProcessor::getStateInformation (juce::MemoryBlock& destData)
{
    if (const auto xml = apvts.copyState().createXml())
        copyXmlToBinary (*xml, destData);
}

void VoxDynAudioProcessor::setStateInformation (const void* data, int sizeInBytes)
{
    if (const auto xml = getXmlFromBinary (data, sizeInBytes))
        if (xml->hasTagName (apvts.state.getType()))
            apvts.replaceState (juce::ValueTree::fromXml (*xml));
}

juce::AudioProcessorEditor* VoxDynAudioProcessor::createEditor()
{
    return new VoxDynAudioProcessorEditor (*this);
}

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new VoxDynAudioProcessor();
}
