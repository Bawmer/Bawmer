#pragma once

#include <juce_audio_basics/juce_audio_basics.h>

namespace dkc
{
/** Offline pitch shift and time stretch for one-shots.

    A phase vocoder with identity phase locking does the stretching; pitch is a stretch
    followed by resampling, so each is independent of the other. The first few
    milliseconds of the attack are kept as they are and cross-faded into the stretched
    body, so drum hits stay punchy instead of smearing. */
struct TimeStretch
{
    /** stretch: output length / input length (0.25 - 4). semitones: pitch change (-24 - +24).
        preserveAttack: keep the onset un-stretched (off for reversed samples). */
    static juce::AudioBuffer<float> process (const juce::AudioBuffer<float>& input, double sampleRate,
                                             float stretch, float semitones, bool preserveAttack = true);
};
}
