// BUB LEON Link — localhost UDP link to the BUB LEON backend + master-bus capture writer.
#pragma once

#include <JuceHeader.h>

#include <atomic>

namespace bubleon {

struct MeterValues {
    std::atomic<double> momentary{-120}, shortTerm{-120}, integrated{-120}, lra{0};
    std::atomic<double> truePeak{-120}, samplePeak{-120}, correlation{1};
    std::array<std::atomic<double>, 7> bands{};
};

// Lock-free capture: the audio thread pushes stereo frames into a FIFO; a background thread writes WAV.
class CaptureWriter : private juce::Thread {
public:
    CaptureWriter();
    ~CaptureWriter() override;

    bool start(const juce::File& file, double sampleRate);   // message/link thread
    void stop();                                             // message/link thread
    void push(const float* l, const float* r, int n) noexcept;   // audio thread
    bool isRecording() const noexcept { return recording.load(); }
    juce::int64 framesWritten() const noexcept { return written.load(); }
    juce::File currentFile() const { const juce::ScopedLock sl(lock); return file; }
    std::atomic<int> overruns{0};

private:
    void run() override;
    juce::AbstractFifo fifo{48000 * 20};
    juce::AudioBuffer<float> ring{2, 48000 * 20};
    std::unique_ptr<juce::AudioFormatWriter> writer;
    juce::File file;
    juce::CriticalSection lock;
    std::atomic<bool> recording{false};
    std::atomic<juce::int64> written{0};
};

class LinkService : private juce::Thread, private juce::Timer {
public:
    LinkService(MeterValues& meters, CaptureWriter& capture, std::function<void()> resetMeters);
    ~LinkService() override;

    void setSampleRate(double sr) noexcept { sampleRate.store(sr); }
    static juce::File homeFolder();
    juce::String instanceId() const { return instance; }
    int commandPort() const noexcept { return boundPort.load(); }
    int commandsReceived() const noexcept { return received.load(); }
    juce::String lastCommand() const { const juce::ScopedLock sl(lock); return lastCmd; }
    juce::String lastError() const { const juce::ScopedLock sl(lock); return error; }

    // Manual capture from the plugin UI (same path as remote commands).
    juce::String startCapture(const juce::String& name);
    juce::String stopCapture();

private:
    void run() override;               // command listener
    void timerCallback() override;     // meter frames at 20 Hz
    void handleCommand(const juce::String& json);
    void send(const juce::var& obj);
    bool tokenMatches(const juce::String& token) const;

    MeterValues& meters;
    CaptureWriter& capture;
    std::function<void()> resetMeters;
    std::unique_ptr<juce::DatagramSocket> rx, tx;
    std::atomic<int> boundPort{0}, received{0};
    std::atomic<double> sampleRate{48000};
    juce::String instance, lastCmd, error;
    juce::CriticalSection lock;
    int backendPort = 47811;
};

}  // namespace bubleon
