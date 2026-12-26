#pragma once
#include <juce_audio_formats/juce_audio_formats.h>
#include <atomic>
#include <memory>
#include <vector>

namespace voxmorph
{
/** One captured performance plus its transformed version. Immutable once published. */
struct Take
{
    using Ptr = std::shared_ptr<const Take>;
    struct PeakPair { float low = 0.0f, high = 0.0f; };

    juce::String id = juce::Uuid().toDashedString();
    double sampleRate = 48000.0;
    int64_t startSample = 0;            ///< timeline position of the first sample, at `sampleRate`
    std::vector<float> dry, wet;        ///< wet is empty until processed, otherwise as long as dry
    int wetPreset = -1;
    juce::String wetBackend;            ///< what produced wet, for display
    std::vector<PeakPair> dryPeaks, wetPeaks;

    bool hasWet() const noexcept { return ! wet.empty(); }
    double lengthSeconds() const noexcept { return (double) dry.size() / sampleRate; }

    static std::vector<PeakPair> makePeaks (const std::vector<float>& x, int bins = 2048)
    {
        std::vector<PeakPair> peaks;
        if (x.empty())
            return peaks;
        peaks.resize (std::min ((size_t) bins, x.size()));
        for (size_t b = 0; b < peaks.size(); ++b)
        {
            const size_t from = b * x.size() / peaks.size(), to = (b + 1) * x.size() / peaks.size();
            const auto range = juce::FloatVectorOperations::findMinAndMax (x.data() + from, to - from);
            peaks[b] = { range.getStart(), range.getEnd() };
        }
        return peaks;
    }

    // Takes referenced by a saved DAW project live as float WAVs (left = dry, right = processed), so
    // project files and undo snapshots stay small.
    static juce::File directory()
    {
        const auto custom = juce::SystemStats::getEnvironmentVariable ("VOXMORPH_TAKE_DIR", {});
        if (juce::File::isAbsolutePath (custom))
            return juce::File (custom);
        return juce::File::getSpecialLocation (juce::File::userApplicationDataDirectory).getChildFile ("VoxMorph/Takes");
    }
    static juce::File fileFor (const juce::String& takeId)
    {
        return directory().getChildFile (juce::File::createLegalFileName (takeId) + ".wav");
    }

    bool save() const
    {
        const auto file = fileFor (id);
        if (file.existsAsFile())
            return true; // takes are immutable
        if (dry.empty() || file.getParentDirectory().createDirectory().failed())
            return false;

        juce::TemporaryFile temp (file);
        {
            std::unique_ptr<juce::OutputStream> stream = temp.getFile().createOutputStream();
            if (stream == nullptr)
                return false;
            const auto writer = juce::WavAudioFormat().createWriterFor (stream, juce::AudioFormatWriterOptions()
                .withSampleRate (sampleRate).withNumChannels (hasWet() ? 2 : 1).withBitsPerSample (32)
                .withSampleFormat (juce::AudioFormatWriterOptions::SampleFormat::floatingPoint));
            const float* channels[] { dry.data(), hasWet() ? wet.data() : nullptr };
            if (writer == nullptr || ! writer->writeFromFloatArrays (channels, hasWet() ? 2 : 1, (int) dry.size()))
                return false;
        }
        return temp.overwriteTargetFileWithTemporary();
    }

    /** Reads the audio of a saved take; nullptr if the file is missing or damaged. */
    static std::shared_ptr<Take> load (const juce::String& takeId, int maxSamples)
    {
        auto stream = fileFor (takeId).createInputStream();
        if (stream == nullptr)
            return {};
        const std::unique_ptr<juce::AudioFormatReader> reader (juce::WavAudioFormat().createReaderFor (stream.release(), true));
        if (reader == nullptr || reader->lengthInSamples <= 0 || reader->lengthInSamples > maxSamples || reader->sampleRate <= 0.0)
            return {};

        auto take = std::make_shared<Take>();
        take->id = takeId;
        take->sampleRate = reader->sampleRate;
        take->dry.resize ((size_t) reader->lengthInSamples);
        if (reader->numChannels > 1)
            take->wet.resize (take->dry.size());
        float* channels[] { take->dry.data(), take->hasWet() ? take->wet.data() : nullptr };
        if (! reader->read (channels, take->hasWet() ? 2 : 1, 0, (int) take->dry.size()))
            return {};
        take->dryPeaks = makePeaks (take->dry);
        take->wetPeaks = makePeaks (take->wet);
        return take;
    }
};

//==============================================================================
/** Hands takes to the audio thread without locks: a single-reader hazard pointer. The audio thread
    announces the take it is reading; a replaced take is freed, on a worker or UI thread, only when it
    is not announced. */
class TakeExchange
{
public:
    // --- any non-realtime thread ---
    void publish (Take::Ptr next)
    {
        const juce::ScopedLock sl (lock);
        if (current != nullptr)
            retired.push_back (std::move (current));
        current = std::move (next);
        live.store (current.get());
        collect();
    }
    Take::Ptr get()
    {
        const juce::ScopedLock sl (lock);
        collect();
        return current;
    }

    // --- audio thread ---
    class Reader
    {
    public:
        explicit Reader (TakeExchange& e) noexcept : exchange (e)
        {
            do
            {
                take = exchange.live.load();
                exchange.hazard.store (take);
            } while (take != exchange.live.load()); // repeats only if a publish landed in between
        }
        ~Reader() { exchange.hazard.store (nullptr); }
        const Take* get() const noexcept { return take; }

    private:
        TakeExchange& exchange;
        const Take* take;
        JUCE_DECLARE_NON_COPYABLE (Reader)
    };

private:
    void collect()
    {
        const auto* inUse = hazard.load();
        retired.erase (std::remove_if (retired.begin(), retired.end(),
                                       [inUse] (const Take::Ptr& t) { return t.get() != inUse; }), retired.end());
    }

    juce::CriticalSection lock;
    Take::Ptr current;
    std::vector<Take::Ptr> retired;
    std::atomic<const Take*> live { nullptr }, hazard { nullptr };
};
} // namespace voxmorph
