#pragma once
#include <juce_events/juce_events.h>

/** Talks to the Stem Studio app on this computer (127.0.0.1), and starts it in the background
    when it is not running. The neural networks live there: a DAW process has no room for them.

    All network and process work happens on this object's own thread. Listeners are told on
    the message thread and then read a snapshot(). */
class Engine : private juce::Thread, public juce::ChangeBroadcaster
{
public:
    enum class Link { idle, starting, online, missing, failed };
    enum class Job { none, active, done, failed, cancelled };

    struct Snapshot
    {
        Link link = Link::idle;
        juce::String linkMessage;
        juce::var info; // answer of /api/info, never modified after it is set
        Job job = Job::none;
        juce::String message;
        double progress = 0.0;
        juce::File folder; // of the finished job
        int jobNumber = 0; // counts submissions, so a listener sees each result once
    };

    Engine();
    ~Engine() override;

    void connect();
    void submit (const juce::File& audio, const juce::String& title, const juce::var& settings);
    void cancel();
    Snapshot snapshot() const;

    static juce::File home(); // %LOCALAPPDATA%\StemStudio
    static juce::File python();

private:
    struct Reply { int status = 0; juce::var body; };
    struct Request { juce::File audio; juce::String title; juce::var settings; };

    void run() override;
    bool ensureOnline();
    bool ping();
    void startJob (const Request&);
    void pollJob();
    Reply http (const juce::String& method, const juce::String& path, const juce::var& body = {}, int timeoutMs = 10000);
    template <typename Change> void update (Change&&);

    mutable juce::CriticalSection lock;
    Snapshot state;
    bool wantOnline = false, wantCancel = false;
    std::unique_ptr<Request> pending;

    // worker thread only
    int port = 0, missedPolls = 0;
    juce::String jobId;
};
