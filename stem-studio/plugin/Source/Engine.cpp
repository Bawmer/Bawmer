#include "Engine.h"

static constexpr int pluginApi = 1; // see PLUGIN_API in stemstudio/server.py

Engine::Engine() : Thread ("Stem Studio engine link") {}

Engine::~Engine()
{
    // A running job carries on in the engine: its files end up in the output folder either way.
    stopThread (15000);
}

juce::File Engine::home()
{
    const auto custom = juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_HOME", {});
    if (custom.isNotEmpty())
        return juce::File (custom);
   #if JUCE_WINDOWS
    return juce::File::getSpecialLocation (juce::File::windowsLocalAppData).getChildFile ("StemStudio");
   #else
    return juce::File::getSpecialLocation (juce::File::userHomeDirectory).getChildFile (".stemstudio");
   #endif
}

juce::File Engine::python()
{
    const auto custom = juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_PYTHON", {});
    if (custom.isNotEmpty())
        return juce::File (custom);
   #if JUCE_WINDOWS
    return home().getChildFile ("env/Scripts/pythonw.exe");
   #else
    return home().getChildFile ("env/bin/python");
   #endif
}

template <typename Change> void Engine::update (Change&& change)
{
    {
        const juce::ScopedLock sl (lock);
        change (state);
    }
    sendChangeMessage();
}

Engine::Snapshot Engine::snapshot() const
{
    const juce::ScopedLock sl (lock);
    return state;
}

void Engine::connect()
{
    {
        const juce::ScopedLock sl (lock);
        wantOnline = true;
    }
    startThread();
    notify();
}

void Engine::submit (const juce::File& audio, const juce::String& title, const juce::var& settings)
{
    update ([&] (Snapshot& s)
    {
        pending = std::make_unique<Request> (Request { audio, title, settings });
        wantCancel = false;
        s.job = Job::active;
        s.message = "Starting";
        s.progress = 0.0;
        s.folder = juce::File();
        ++s.jobNumber;
    });
    startThread();
    notify();
}

void Engine::cancel()
{
    {
        const juce::ScopedLock sl (lock);
        wantCancel = true;
    }
    notify();
}

void Engine::run()
{
    while (! threadShouldExit())
    {
        std::unique_ptr<Request> request;
        bool online = false, stop = false;
        {
            const juce::ScopedLock sl (lock);
            request = std::move (pending);
            online = std::exchange (wantOnline, false);
            stop = std::exchange (wantCancel, false);
        }

        if (request != nullptr)
        {
            if (jobId.isNotEmpty()) // replaced; before ensureOnline(), which may move on to another engine
                http ("DELETE", "/api/jobs/" + std::exchange (jobId, {}));
            if (ensureOnline())
                startJob (*request);
            else
                update ([] (Snapshot& s) { s.job = Job::failed; s.message = s.linkMessage; });
        }
        else if (online && jobId.isEmpty()) // a running job is only known to the engine we already talk to
            ensureOnline();

        if (stop && jobId.isNotEmpty())
            http ("DELETE", "/api/jobs/" + jobId);
        if (jobId.isNotEmpty())
            pollJob();

        wait (jobId.isNotEmpty() ? 300 : -1);
    }
}

bool Engine::ping()
{
    const auto file = juce::JSON::parse (home().getChildFile ("engine.json"));
    port = static_cast<int> (file.getProperty ("port", 0));
    if (port <= 0 || port > 65535)
        return false;
    const auto reply = http ("GET", "/api/info");
    if (reply.status != 200 || static_cast<int> (reply.body.getProperty ("plugin_api", 0)) != pluginApi)
        return false;
    update ([&] (Snapshot& s) { s.link = Link::online; s.linkMessage = {}; s.info = reply.body; });
    return true;
}

bool Engine::ensureOnline()
{
    if (ping())
        return true;

    if (! python().existsAsFile())
    {
        update ([] (Snapshot& s)
        {
            s.link = Link::missing;
            s.linkMessage = "The separation engine is not installed. Run the Stem Studio setup again and keep \"Separation engine\" ticked.";
        });
        return false;
    }

    // Several plugin instances may ask at once; only one of them may start an engine. The
    // named lock covers other processes, the plain one the instances inside this DAW.
    static juce::CriticalSection insideThisProcess;
    juce::InterProcessLock acrossProcesses ("StemStudioEngineStart");
    update ([] (Snapshot& s) { s.link = Link::starting; s.linkMessage = "Starting the separation engine"; });

    const auto fail = [this] (const juce::String& text)
    {
        update ([&] (Snapshot& s) { s.link = Link::failed; s.linkMessage = text; });
        return false;
    };

    while (! insideThisProcess.tryEnter())
        if (threadShouldExit() || wait (100), threadShouldExit())
            return false;
    const std::unique_ptr<juce::CriticalSection, void (*) (juce::CriticalSection*)>
        leave (&insideThisProcess, [] (juce::CriticalSection* c) { c->exit(); });
    while (! acrossProcesses.enter (200))
        if (threadShouldExit())
            return false;

    if (ping()) // somebody else started it while we waited
        return true;

    // -I: ignore PYTHON* variables and the DAW's working directory
    if (! python().startAsProcess ("-I -m stemstudio --engine"))
        return fail ("The separation engine could not be started.");

    // Loading CUDA for the first time after a reboot can take a while.
    const auto deadline = juce::Time::getMillisecondCounter() + 120000;
    while (juce::Time::getMillisecondCounter() < deadline)
    {
        for (int i = 0; i < 5; ++i)
        {
            juce::Thread::sleep (100); // not wait(): a new request would cut it short
            if (threadShouldExit())
                return false;
        }
        if (ping())
            return true;
    }
    return fail ("The separation engine did not answer. If you updated the plugin, run the Stem Studio setup again. "
                 "Details: " + home().getChildFile ("engine.log").getFullPathName());
}

void Engine::startJob (const Request& request)
{
    auto* body = new juce::DynamicObject();
    const juce::var holder (body);
    body->setProperty ("path", request.audio.getFullPathName());
    body->setProperty ("title", request.title);
    body->setProperty ("settings", request.settings);
    const auto reply = http ("POST", "/api/jobs/local", holder);
    if (reply.status == 201)
    {
        jobId = reply.body["id"].toString();
        missedPolls = 0;
        return;
    }
    const auto detail = reply.body["detail"].isString() ? reply.body["detail"].toString()
                                                        : juce::String ("The engine did not accept the job.");
    update ([&] (Snapshot& s) { s.job = Job::failed; s.message = detail; });
}

void Engine::pollJob()
{
    const auto reply = http ("GET", "/api/jobs");
    juce::var job;
    if (auto* list = reply.body.getArray())
        for (auto& j : *list)
            if (j["id"].toString() == jobId)
                job = j;

    if (! job.isObject())
    {
        // Busy for a moment, or gone for good (the app was closed)?
        if (reply.status == 200 || ++missedPolls >= 10)
        {
            jobId = {};
            update ([] (Snapshot& s) { s.job = Job::failed; s.message = "Stem Studio was closed before the song was finished."; });
        }
        return;
    }
    missedPolls = 0;
    const auto name = job["state"].toString();
    const auto result = name == "done" ? Job::done : name == "failed" ? Job::failed
                      : name == "cancelled" ? Job::cancelled : Job::active;
    if (result != Job::active)
        jobId = {};
    update ([&] (Snapshot& s)
    {
        if (pending != nullptr)
            return; // already superseded by a newer request
        s.job = result;
        s.message = job["message"].toString();
        s.progress = static_cast<double> (job["progress"]);
        if (result == Job::done)
            s.folder = juce::File (job["folder"].toString());
    });
}

/** Plain HTTP over a loopback socket. juce::URL would go through the system proxy settings. */
Engine::Reply Engine::http (const juce::String& method, const juce::String& path, const juce::var& body, int timeoutMs)
{
    juce::StreamingSocket socket;
    if (! socket.connect ("127.0.0.1", port, 2000))
        return {};

    const auto content = body.isVoid() ? juce::String() : juce::JSON::toString (body, true);
    juce::String head;
    head << method << ' ' << path << " HTTP/1.1\r\nHost: 127.0.0.1:" << port
         << "\r\nX-Stem-Studio: plugin\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: "
         << static_cast<int> (content.getNumBytesAsUTF8()) << "\r\n\r\n" << content;
    const auto bytes = static_cast<int> (head.getNumBytesAsUTF8());
    for (int sent = 0; sent < bytes;)
    {
        const auto n = socket.write (head.toRawUTF8() + sent, bytes - sent);
        if (n <= 0)
            return {};
        sent += n;
    }

    juce::MemoryOutputStream received;
    const auto deadline = juce::Time::getMillisecondCounter() + static_cast<juce::uint32> (timeoutMs);
    char block[16384];
    while (juce::Time::getMillisecondCounter() < deadline && ! threadShouldExit())
    {
        const auto ready = socket.waitUntilReady (true, 200);
        if (ready < 0)
            break;
        if (ready == 0)
            continue;
        const auto n = socket.read (block, sizeof (block), false);
        if (n <= 0)
            break;
        received.write (block, static_cast<size_t> (n));
    }
    const auto text = received.toUTF8();
    Reply reply;
    if (text.startsWith ("HTTP/1."))
    {
        reply.status = text.substring (9, 12).getIntValue();
        reply.body = juce::JSON::parse (text.fromFirstOccurrenceOf ("\r\n\r\n", false, false));
    }
    return reply;
}
