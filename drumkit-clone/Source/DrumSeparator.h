#pragma once

#include "KitAnalyzer.h"
#include <memory>

namespace dkc
{
/** Neural drum isolation: pulls the drums out of a full mix before the kit is built.

    Runs the drums network of Spleeter's pretrained 4-stem model (Deezer, MIT licence)
    natively - a convolutional U-Net that predicts a soft mask over the magnitude
    spectrogram - so no ML runtime is needed. The weights live in drums-unet.bin next
    to the plugin (Contents/Resources in the bundle). */
class DrumSeparator
{
public:
    static constexpr double modelSampleRate = 44100.0;
    static constexpr int fftSize = 4096, hopSize = 1024;
    static constexpr int netFrames = 512;      // frames per network pass (~11.9 s)
    static constexpr int netBins = 1536;       // bins fed to the network (0 - 16.5 kHz)

    struct Net;

    /** Where the weights are looked for, first match wins. */
    static juce::Array<juce::File> modelSearchPaths();

    /** Loads (once) and returns the network, or nullptr with an error. Thread-safe. */
    static std::shared_ptr<const Net> loadModel (juce::String& error);
    static bool isModelAvailable();

    /** Runs the U-Net on a magnitude spectrogram laid out [T][F][2] (T and F multiples
        of 64) and writes the drum mask (0..1) in the same layout. */
    static void runNet (const Net&, const float* spectrogram, int T, int F, float* mask);

    /** Separates the drums from any audio (any rate, mono or stereo). The result has the
        input's rate, channel count and length. progress gets 0..1; return false to cancel. */
    static bool separate (const juce::AudioBuffer<float>& input, double sampleRate,
                          juce::AudioBuffer<float>& drums, const ProgressFn& progress, juce::String& error);

    /** The STFT -> mask -> inverse STFT path at 44.1 kHz stereo; maskFn fills the mask
        for one network block. Exposed for testing (an all-ones mask must give the input back). */
    using MaskFn = std::function<void (const float* spectrogram, int T, int F, float* mask)>;
    static bool processStft (const juce::AudioBuffer<float>& stereo44k, juce::AudioBuffer<float>& out,
                             const MaskFn&, const ProgressFn&);

    /** Band-limited resampling with the delay compensated. */
    static juce::AudioBuffer<float> resample (const juce::AudioBuffer<float>&, double fromRate, double toRate);
};
}
