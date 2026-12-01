#pragma once

#include <juce_audio_basics/juce_audio_basics.h>
#include <juce_audio_formats/juce_audio_formats.h>
#include <functional>
#include <vector>

namespace dkc
{
constexpr int kMaxPads = 16;

enum PadType { Kick = 0, Snare, Clap, Hat, OpenHat, Tom, Perc, Cymbal, numPadTypes };

const char* padTypeName (int type);

/** Non-destructive edit of a pad's one-shot. */
struct SampleEdit
{
    float start = 0.0f, end = 1.0f;   // trim, as fractions of the original (before reversing)
    float fadeIn = 0.0f, fadeOut = 0.0f;  // seconds, applied to what is played
    bool reverse = false;
    float pitch = 0.0f;               // semitones, length kept
    float stretch = 1.0f;             // length factor, pitch kept

    bool isDefault() const
    {
        return start <= 0.0f && end >= 1.0f && fadeIn <= 0.0f && fadeOut <= 0.0f && ! reverse && pitch == 0.0f && stretch == 1.0f;
    }
    bool operator== (const SampleEdit& o) const
    {
        return start == o.start && end == o.end && fadeIn == o.fadeIn && fadeOut == o.fadeOut && reverse == o.reverse
            && pitch == o.pitch && stretch == o.stretch;
    }
    bool operator!= (const SampleEdit& o) const   { return ! operator== (o); }
};

/** One isolated one-shot, ready to play. */
struct PadSample
{
    juce::String name;
    int type = Perc;
    int hitCount = 0;                 // how many hits in the source were grouped into this pad
    double sampleRate = 44100.0;
    juce::AudioBuffer<float> original;    // as found (or loaded); never changed by edits
    SampleEdit edit;
    juce::AudioBuffer<float> audio;       // original with the edit applied: what plays and exports
    std::vector<float> thumb;         // peak envelope for drawing

    /** Rebuilds audio (and the thumbnail) from original + edit. */
    void applyEdit();
    void rebuildThumb (int points = 96);
};

/** A detected hit, for the overview display. */
struct HitMark
{
    float position = 0.0f;            // 0..1 through the source
    int pad = -1;                     // -1 = not assigned to a pad
    double seconds = 0.0;             // onset time in the source
    float velocity = 1.0f;            // 0..1, relative to the loudest hit of the same pad
};

enum class Isolation { notUsed = 0, isolated, drumsOnly, unavailable };

struct Kit : public juce::ReferenceCountedObject
{
    using Ptr = juce::ReferenceCountedObjectPtr<Kit>;

    Isolation isolation = Isolation::notUsed;
    std::shared_ptr<const juce::AudioBuffer<float>> drumStem;   // the AI-isolated drums (not saved with the project)
    double stemSampleRate = 44100.0;

    juce::String sourceName;
    double sourceSeconds = 0.0;
    int totalHits = 0;
    double bpm = 120.0;               // estimated tempo of the source
    std::vector<PadSample> pads;
    std::vector<float> overview;      // peak envelope of the whole source
    std::vector<HitMark> hits;
};

struct AnalysisSettings
{
    enum AiMode { aiAuto = 0, aiOn, aiOff };

    float sensitivity = 0.5f;         // 0..1, higher finds quieter hits
    float separation = 0.5f;          // 0..1, higher splits similar sounds into more pads
    int maxPads = kMaxPads;
    int aiIsolation = aiAuto;         // Auto: isolate full mixes, leave drum-only material alone
    std::function<void (bool isolating)> onStage;
};

/** progress callback: receives 0..1, return false to cancel. */
using ProgressFn = std::function<bool (float)>;

class KitAnalyzer
{
public:
    /** Finds hits, groups them by sound and isolates a one-shot per group.
        Returns nullptr if cancelled. */
    static Kit::Ptr analyse (const juce::AudioBuffer<float>& source, double sampleRate,
                             const AnalysisSettings& settings, const ProgressFn& progress);

    /** A rough guess at what kind of drum a one-shot is (a PadType). */
    static int guessType (const juce::AudioBuffer<float>&, double sampleRate);

    /** Estimates the tempo from onset times (seconds) and strengths. */
    static double estimateTempo (const std::vector<std::pair<double, float>>& onsets, double totalSeconds);

    /** Loads (up to 10 minutes of) an audio file and analyses it. */
    static Kit::Ptr analyseFile (const juce::File& file, const AnalysisSettings& settings,
                                 const ProgressFn& progress, juce::String& error);
};
}
