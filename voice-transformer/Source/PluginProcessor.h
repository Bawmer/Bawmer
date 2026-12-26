#pragma once
#include "InferenceEngine.h"
#include "PlaybackDsp.h"
#include "Take.h"
#include <juce_audio_utils/juce_audio_utils.h>
#include <deque>

namespace voxmorph
{
namespace ids
{
constexpr auto preset = "preset", transpose = "transpose", tone = "tone", mix = "mix", gain = "gain", doubler = "doubler";
}

enum class State { Idle, Recording, Processing, Ready };

class VoxMorphProcessor final : public juce::AudioProcessor, private juce::Thread
{
public:
    static constexpr int kMaxTakeSeconds = 600;

    /** hostDrivesTransport = false: no DAW timeline, so capture and playback use an internal one. */
    explicit VoxMorphProcessor (bool hostDrivesTransport);
    VoxMorphProcessor();
    ~VoxMorphProcessor() override;

    // --- transport row (message thread) ---------------------------------------------------------
    void startCapture();
    void stopCapture();
    void startProcessing();
    void cancelProcessing();
    void clear();
    void setPreview (bool shouldPlay);
    void seekPreview (double secondsIntoTake);

    /** An empty file clears the slot. */
    void setModelForSlot (int slot, const juce::File&);
    juce::File getModelForSlot (int slot) const;
    void probeHardware();
    /** Loads the model of the selected preset in the background, so the UI can show what will run. */
    void loadSelectedModel();

    // --- state for the editor -------------------------------------------------------------------
    State getState() const noexcept                 { return state.load(); }
    bool isArmed() const noexcept                   { return getState() == State::Recording && ! captureRunning.load(); }
    bool isPreviewing() const noexcept              { return previewing.load(); }
    float getProgress() const noexcept              { return progress.load(); }
    double getPlayheadSeconds() const noexcept      { return playheadSeconds.load(); } ///< into the take; < 0 = outside
    Take::Ptr getTake()                             { return takes.get(); }
    InferenceEngine::Status getEngineStatus() const { return engine.getStatus(); }
    juce::String getMessage() const;
    int getPreset() const                           { return juce::roundToInt (presetValue->load()); }
    /** Copies the capture in progress; returns its length in seconds. */
    double getLiveCapture (std::vector<Take::PeakPair>& peaks) const;

    struct Meter
    {
        void push (float peak) noexcept { if (peak > value.load (std::memory_order_relaxed)) value.store (peak, std::memory_order_relaxed); }
        float take() noexcept           { return value.exchange (0.0f, std::memory_order_relaxed); }
        std::atomic<float> value { 0.0f };
    };
    Meter inputMeter, outputMeter[2];

    juce::AudioProcessorValueTreeState apvts;

    // --- juce::AudioProcessor -------------------------------------------------------------------
    void prepareToPlay (double sampleRate, int maximumBlock) override;
    void releaseResources() override {}
    bool isBusesLayoutSupported (const BusesLayout&) const override;
    void processBlock (juce::AudioBuffer<float>&, juce::MidiBuffer&) override;
    using AudioProcessor::processBlock;
    juce::AudioProcessorEditor* createEditor() override;
    bool hasEditor() const override                          { return true; }
    const juce::String getName() const override              { return "VoxMorph"; }
    bool acceptsMidi() const override                        { return false; }
    bool producesMidi() const override                       { return false; }
    double getTailLengthSeconds() const override             { return 0.0; }
    int getNumPrograms() override                            { return 1; }
    int getCurrentProgram() override                         { return 0; }
    void setCurrentProgram (int) override                    {}
    const juce::String getProgramName (int) override         { return {}; }
    void changeProgramName (int, const juce::String&) override {}
    void getStateInformation (juce::MemoryBlock&) override;
    void setStateInformation (const void*, int) override;

private:
    struct Transport { bool playing = false; double time = 0.0; };

    // audio thread
    Transport readTransport() const noexcept;
    void capture (const juce::AudioBuffer<float>&, int numInputs, const Transport&) noexcept;
    void render (juce::AudioBuffer<float>&, int numInputs, int numOutputs, const Transport&) noexcept;

    // worker thread
    void run() override;
    void post (std::function<void()> job);
    void beginCapture();
    void finishCapture();
    void drainCapture();
    void processTake();
    void syncModel (int preset);
    void restoreTake (const juce::String& id, int64_t start, int preset, const juce::String& backend);
    void publish (Take::Ptr);
    void saveRequestedTakes();
    void settle(); ///< Ready or Idle, depending on the current take
    void setMessage (const juce::String&);

    const bool hostDriven;
    std::atomic<float> *presetValue, *transposeValue, *toneValue, *mixValue, *gainValue, *doublerValue;

    std::atomic<State> state { State::Idle };
    std::atomic<double> hostRate { 48000.0 };
    TakeExchange takes;
    InferenceEngine engine;

    // capture: audio thread -> worker
    static constexpr int kFifoSize = 1 << 19; // ~11 s at 48 kHz: survives fast offline renders
    juce::AbstractFifo fifo { kFifoSize };
    std::vector<float> fifoData = std::vector<float> ((size_t) kFifoSize);
    std::atomic<bool> audioInCapture { false }, captureRunning { false }, captureEnded { false }, captureOverrun { false };
    std::atomic<int64_t> captureStart { 0 };
    std::atomic<double> captureRate { 48000.0 };
    double captureExpectedTime = 0.0;       // audio thread while capturing

    std::vector<float> captured;            // worker
    mutable juce::CriticalSection liveLock; // worker <-> editor
    std::vector<Take::PeakPair> livePeaks;
    size_t livePeakSource = 0;
    double liveSeconds = 0.0;

    // playback: audio thread only
    TimelinePitchShifter shifter;
    TiltFilter tilt;
    Doubler doublerFx;
    juce::SmoothedValue<float> mixSmooth, gainSmooth, lowSmooth, highSmooth, doublerSmooth;
    const Take* lastTake = nullptr;         // compared, never dereferenced
    double position = 0.0, previewPosition = 0.0;
    float regionGain = 0.0f, regionStep = 0.01f;
    std::atomic<bool> previewing { false };
    std::atomic<double> previewSeek { -1.0 }, playheadSeconds { -1.0 };

    // worker plumbing
    juce::CriticalSection jobLock;
    std::deque<std::function<void()>> jobs;
    std::atomic<bool> cancelRequested { false };
    std::atomic<float> progress { 0.0f };

    mutable juce::CriticalSection infoLock;
    juce::String message;
    juce::File modelPaths[kNumPresets];
    std::vector<Take::Ptr> takesToSave;
    struct { juce::String id, backend; int64_t start = 0; int preset = -1; } savedRef; // what the DAW project stores

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (VoxMorphProcessor)
};
} // namespace voxmorph
