// Lumen MC-64 — optional analog coloration (transformer + discrete amplifier models).
//
// Design goals: subtle, level dependent, controllable, and *completely absent* when disabled.
//   * Amplifier: an asymmetric tanh soft clipper, normalised to unity small-signal gain.
//     The bias (Character) sets the 2nd/3rd harmonic balance: 0 = symmetric (odd/3rd only),
//     1 = strongly asymmetric (dominant 2nd). Harmonic level rises smoothly with Drive and with
//     signal level, as with real class-A stages.
//   * Transformer: low-frequency saturation. A 1st-order split isolates the band below ~110 Hz,
//     which is driven harder than the rest, mimicking core saturation that grows at low
//     frequencies and high levels. Only the *difference* (the distortion) is added back, so the
//     linear frequency response stays flat.
//   * Everything nonlinear runs inside the oversampler; a 4 Hz DC blocker follows.
//   * Drive is gain-compensated: at low levels the stage has exactly unity gain.
#pragma once

#include "DspCommon.h"
#include "Envelope.h"
#include "Filters.h"
#include "Oversampler.h"

namespace lumen
{
struct ColorSettings
{
    bool transformer = true;
    bool amplifier = true;
    double driveDb = 6.0;   // 0..24 dB into the nonlinear stages
    double character = 0.35; // 0..1 : 3rd-heavy .. 2nd-heavy
    double amount = 1.0;     // 0..1 wet amount of the colour (hybrid blend)
    AnalogModel model = AnalogModel::vca; // gain-reduction-dependent distortion (amplifier stage)
};

/** Static curves, exposed for tests and the UI. */
struct Shapers
{
    /** Asymmetric soft clipper with f(0) = 0 and f'(0) = 1. */
    static double amp (double x, double k, double bias) noexcept
    {
        const double tb = std::tanh (k * bias);
        const double slope0 = k * (1.0 - tb * tb);
        return (std::tanh (k * (x + bias)) - tb) / slope0;
    }

    /** Symmetric rational soft saturation (odd harmonics, very gentle onset), f'(0) = 1. */
    static double core (double x) noexcept { return x / std::sqrt (1.0 + x * x); }
};

template <int MaxChannels>
class ColorStage
{
public:
    void prepare (double sampleRate, int maxBlock) noexcept
    {
        fs = sampleRate;
        os.prepare (maxBlock);
        driveSmoother.reset (fs, 30.0);
        charSmoother.reset (fs, 30.0);
        amountSmoother.reset (fs, 30.0);
        driveSmoother.setCurrentAndTarget (dbToGain (settings.driveDb));
        charSmoother.setCurrentAndTarget (settings.character);
        amountSmoother.setCurrentAndTarget (settings.amount);
        for (auto* s : { &transformerS, &amplifierS, &variMuS, &fetS })
            s->reset (fs, 20.0);
        configureOversampling (osLog2, osQuality, true);
    }

    void reset() noexcept
    {
        os.reset();
        grState = 0.0;
        for (auto* s : { &transformerS, &amplifierS, &variMuS, &fetS })
            s->setCurrentAndTarget (s->getTarget());
        for (int ch = 0; ch < MaxChannels; ++ch)
        {
            lfSplit[ch].reset();
            dcBlock[ch].reset();
        }
    }

    void configureOversampling (int factorLog2, OversamplingQuality q, bool force = false) noexcept
    {
        if (! force && factorLog2 == osLog2 && q == osQuality)
            return;
        osLog2 = factorLog2;
        osQuality = q;
        os.configure (osLog2, osQuality);
        const double highRate = fs * os.getFactor();
        for (int ch = 0; ch < MaxChannels; ++ch)
        {
            lfSplit[ch].setup (110.0, highRate);
            lfSplit[ch].reset();
            dcBlock[ch].setup (4.0, fs);
            dcBlock[ch].reset();
        }
    }

    int getLatencySamples() const noexcept { return os.getLatencySamples(); }

    void setSettings (const ColorSettings& s) noexcept
    {
        settings = s;
        driveSmoother.setTarget (dbToGain (s.driveDb));
        charSmoother.setTarget (s.character);
        amountSmoother.setTarget (s.amount);
        // switches are crossfaded, so toggling a part or a model during playback does not click
        transformerS.setTarget (s.transformer ? 1.0 : 0.0);
        amplifierS.setTarget (s.amplifier ? 1.0 : 0.0);
        variMuS.setTarget (s.model == AnalogModel::variMu ? 1.0 : 0.0);
        fetS.setTarget (s.model == AnalogModel::fet ? 1.0 : 0.0);
    }

    /** In-place; channels already at the base rate. Parameter smoothing is updated per base sample
        (held over the oversampled sub-samples).

        grDb (optional, one value per sample): the gain reduction being applied. Models whose
        distortion depends on compression use it in the amplifier stage:
          variMu : bias (asymmetry -> 2nd harmonic) rises by up to +0.25 at 20 dB GR
          fet    : drive into the stage rises by up to +10 dB at 20 dB GR (odd harmonics), at
                   half the static bias
        Averaged per 16-sample sub-block and smoothed, so it cannot zipper. */
    void process (double* const* channels, int numChannels, int numSamples, const double* grDb = nullptr) noexcept
    {
        numChannels = std::min (numChannels, MaxChannels);
        for (int start = 0; start < numSamples; start += kSubBlock)
        {
            const int n = std::min (kSubBlock, numSamples - start);
            // parameters are smoothed at sub-block granularity (16 samples): click-free and cheap
            double drive = 1.0, character = 0.0, amount = 0.0, transformer = 0.0, amplifier = 0.0, variMu = 0.0, fet = 0.0;
            if (transformerS.getCurrent() == 0.0 && transformerS.isSmoothing())
                for (int ch = 0; ch < numChannels; ++ch)
                    lfSplit[ch].reset(); // idle while the transformer was off
            for (int i = 0; i < n; ++i)
            {
                drive = driveSmoother.next();
                character = charSmoother.next();
                amount = amountSmoother.next();
                transformer = transformerS.next();
                amplifier = amplifierS.next();
                variMu = variMuS.next();
                fet = fetS.next();
            }
            double grAvg = 0.0;
            if (grDb != nullptr)
            {
                for (int i = 0; i < n; ++i)
                    grAvg += grDb[start + i];
                grAvg /= n;
            }
            grState += 0.5 * (std::min (grAvg, 20.0) - grState);
            // VCA and Opto have no reduction-dependent distortion (both weights 0)
            const double modelDrive = drive * dbToGain (0.5 * grState * fet);
            const double bias = (0.02 + 0.2 * character) * (1.0 - 0.5 * fet) + 0.25 * grState / 20.0 * variMu;
            const double invDrive = 1.0 / modelDrive;
            const double k = 1.0;

            double* sub[MaxChannels];
            for (int ch = 0; ch < numChannels; ++ch)
                sub[ch] = channels[ch] + start;

            os.process (sub, numChannels, n, [&] (int ch, double x) noexcept {
                double y = x * modelDrive;
                if (transformer > 0.0)
                {
                    // low band driven ~6 dB harder than the rest; only the distortion is added back
                    const double lf = lfSplit[ch].lowpass (y);
                    const double lfDriven = 2.0 * lf;
                    y += transformer * 0.5 * (Shapers::core (lfDriven) - lfDriven);
                }
                if (amplifier > 0.0)
                    y += amplifier * (Shapers::amp (y, k, bias) - y);
                y *= invDrive;
                return x + amount * (y - x);
            });

            for (int ch = 0; ch < numChannels; ++ch)
                for (int i = 0; i < n; ++i)
                    sub[ch][i] = dcBlock[ch].highpass (sub[ch][i]);
        }
    }

private:
    static constexpr int kSubBlock = 16;
    double fs = 48000.0;
    ColorSettings settings;
    Oversampler<MaxChannels> os;
    OnePole lfSplit[MaxChannels];
    OnePole dcBlock[MaxChannels];
    LinearSmoother driveSmoother, charSmoother, amountSmoother;
    LinearSmoother transformerS, amplifierS, variMuS, fetS; // 0..1 weights of the switchable parts
    double grState = 0.0;
    int osLog2 = 0;
    OversamplingQuality osQuality = OversamplingQuality::linearPhaseHQ;
};

} // namespace lumen
