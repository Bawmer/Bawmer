#pragma once

#include "KitAnalyzer.h"
#include "MidiExport.h"
#include <array>

namespace dkc
{
/** A step pattern over the kit's pads: 16th-note steps, one or two bars. */
struct Groove
{
    static constexpr int maxSteps = 32;

    int length = 16;                                                   // 16 or 32 steps
    std::array<std::array<uint8_t, maxSteps>, kMaxPads> velocity {};  // 0 = off, 1..127
    std::array<std::array<uint8_t, maxSteps>, kMaxPads> roll {};      // repeats within the step: 0/1 = single hit, 2..4

    bool isOn (int pad, int step) const      { return velocity[(size_t) pad][(size_t) step] > 0; }
    int repeats (int pad, int step) const    { return juce::jlimit (1, 4, (int) roll[(size_t) pad][(size_t) step]); }
    bool isEmpty() const;
    bool operator== (const Groove& o) const  { return length == o.length && velocity == o.velocity && roll == o.roll; }

    juce::String toString() const;                      // compact text, for saving with the project
    static Groove fromString (const juce::String&);

    /** One hit of the pattern, in quarter notes from the start of the loop. */
    struct Hit { double ppq; int pad; float velocity; };

    /** swing: 0.5 = straight, 0.75 = hard shuffle (odd 16ths pushed late). Rolls are spread over their step. */
    static double stepStart (int step, float swing);
    static double stepLength (int step, float swing);
    template <typename Fn> void forEachHit (float swing, Fn&& fn) const
    {
        for (int pad = 0; pad < kMaxPads; ++pad)
            for (int s = 0; s < length; ++s)
            {
                const int v = velocity[(size_t) pad][(size_t) s];
                if (v == 0) continue;
                const int n = repeats (pad, s);
                const double start = stepStart (s, swing), len = stepLength (s, swing);
                for (int k = 0; k < n; ++k)
                {
                    // rolls build up slightly towards the last hit
                    const float g = n == 1 ? 1.0f : 0.7f + 0.3f * (float) (k + 1) / (float) n;
                    fn (Hit { start + len * k / n, pad, juce::jlimit (1.0f, 127.0f, (float) v * g) / 127.0f });
                }
            }
    }
    double loopLengthPpq() const   { return length * 0.25; }
};

class GrooveMaker
{
public:
    /** The groove the analysis found: the kit's hits quantised to 16ths at the given tempo. */
    static Groove fromKit (const Kit&, double bpm, int length);

    /** Rolls a new groove for the kit, starting from `base`.
        variation 0..1: 0 keeps base, 1 is all new. rolls 0..1: how many drum rolls / ratchets. */
    static Groove roll (const Kit&, const Groove& base, float variation, float rolls, juce::int64 seed);

    /** MIDI for the groove, one part per pad (same options as the loop MIDI; options.swing is used). */
    static juce::MidiMessageSequence padSequence (const Kit&, const Groove&, int pad, const MidiOptions&);
    static juce::StringArray writeForDrag (const Kit&, const Groove&, const MidiOptions&, const juce::File& folder);
};
}
