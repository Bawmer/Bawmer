#pragma once
#include "Engine.h"
#include "Session.h"

/** Audio effect that leaves its input untouched, records it on request, hands the recording
    (or a dropped file) to the engine, and auditions the stems that come back. */
class StemStudioProcessor : public juce::AudioProcessor,
                            public juce::ChangeBroadcaster,
                            private juce::ChangeListener,
                            private juce::AsyncUpdater
{
public:
    enum class Recording { off, armed, running };

    struct Source
    {
        juce::File file;
        double seconds = 0.0;
        double bpm = 0.0;      // project tempo while recording, 0 for dropped files
        juce::String startsAt; // "bar.beat" in the project, empty for dropped files
    };

    /** What the next split will do. An empty stem list means the engine's 18-stem default. */
    struct Options
    {
        juce::StringArray stems;
        juce::String quality { "studio" };
        bool midi = true;
        bool projectTempo = false;
    };

    StemStudioProcessor();
    ~StemStudioProcessor() override;

    // Message thread only
    bool setSource (const juce::File&);
    const Source& source() const { return currentSource; }
    bool startRecording();
    void stopRecording();
    Recording recording() const { return recordState; }
    double recordedSeconds() const;
    void split();
    bool openSession (const juce::File& folder);
    std::shared_ptr<const Session> session() const { return currentSession; }
    double projectBpm() const { return hostBpm; }

    Engine engine;
    StemPlayer player;
    Options options;
    juce::String notice; // last problem worth showing, cleared by the next action
    juce::Point<int> editorSize { 940, 660 };

    static juce::File recordings();
    static juce::String readableTypes() { return "*.wav;*.aif;*.aiff;*.flac;*.mp3;*.ogg;*.m4a"; }

    // juce::AudioProcessor
    void prepareToPlay (double, int) override;
    void releaseResources() override {}
    bool isBusesLayoutSupported (const BusesLayout&) const override;
    void processBlock (juce::AudioBuffer<float>&, juce::MidiBuffer&) override;
    using AudioProcessor::processBlock;
    juce::AudioProcessorEditor* createEditor() override;
    bool hasEditor() const override { return true; }
    const juce::String getName() const override { return JucePlugin_Name; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    // Hosts put silent effects to sleep; the stems must keep playing with nothing at the input.
    double getTailLengthSeconds() const override { return std::numeric_limits<double>::infinity(); }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram (int) override {}
    const juce::String getProgramName (int) override { return "Default"; }
    void changeProgramName (int, const juce::String&) override {}
    void getStateInformation (juce::MemoryBlock&) override;
    void setStateInformation (const void*, int) override;

private:
    using Writer = juce::AudioFormatWriter::ThreadedWriter;
    void changeListenerCallback (juce::ChangeBroadcaster*) override;
    void handleAsyncUpdate() override;
    void capture (const juce::AudioBuffer<float>&);
    void finishRecording();
    void restore (const juce::ValueTree&);

    juce::TimeSliceThread disk { "Stem Studio recorder" };
    juce::SpinLock writerLock; // held by the message thread only to swap the pointer
    std::unique_ptr<Writer> writer;
    int writerChannels = 0;
    juce::File recordingFile;
    std::atomic<Recording> recordState { Recording::off };
    std::atomic<bool> recordingEnded { false }, samplesLost { false };
    std::atomic<juce::int64> recordedSamples { 0 };
    std::atomic<double> hostBpm { 0.0 }, startBpm { 0.0 }, startBar { 0.0 }, startBeat { 0.0 };

    Source currentSource;
    std::shared_ptr<const Session> currentSession;
    int seenJob = 0;

    juce::CriticalSection restoreLock; // hosts may restore state from any thread
    juce::ValueTree toRestore;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (StemStudioProcessor)
};
