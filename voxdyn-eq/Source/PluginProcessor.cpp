#include "PluginProcessor.h"
#include "PluginEditor.h"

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
void AnalyserFifo::push (const float* left, const float* right, int numSamples) noexcept
{
    const auto scope = fifo.write (numSamples); // writes less when the editor is closed and the FIFO is full

    int source = 0;
    scope.forEach ([&] (int index) noexcept
    {
        samples[(size_t) index] = 0.5f * (left[source] + right[source]);
        ++source;
    });
}

int AnalyserFifo::pull (float* destination, int maxSamples) noexcept
{
    const auto scope = fifo.read (maxSamples);

    int count = 0;
    scope.forEach ([&] (int index) noexcept { destination[count++] = samples[(size_t) index]; });
    return count;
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

void VoxDynAudioProcessor::applySmartAutoEq()
{
    const auto set = [this] (const juce::String& name, float value)
    {
        if (auto* parameter = apvts.getParameter (name))
        {
            parameter->beginChangeGesture();
            parameter->setValueNotifyingHost (parameter->convertTo0to1 (value));
            parameter->endChangeGesture();
        }
    };

    const auto useLearned = learner.hasLearned();

    for (int b = 0; b < kNumBands; ++b)
    {
        const auto& t = LevelLearner::targets[(size_t) b];
        const auto& d = kBandDefaults[(size_t) b];
        const auto level = learner.getLevelDb (b);

        set (ids::band (b, ids::active),   1.0f);
        set (ids::band (b, ids::freq),     t.freq);
        set (ids::band (b, ids::q),        t.q);
        set (ids::band (b, ids::gain),     t.gain);
        set (ids::band (b, ids::dynRange), t.dynRange);
        set (ids::band (b, ids::thresh),   useLearned ? juce::jlimit (-48.0f, 0.0f, level + t.thresholdOffset) : d.thresh);
        set (ids::band (b, ids::attack),   d.attack);
        set (ids::band (b, ids::release),  d.release);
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
