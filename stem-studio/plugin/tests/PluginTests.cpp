// Headless checks of the plugin. With STEMSTUDIO_E2E=<audio file> it also runs a real split through
// the installed engine; with STEMSTUDIO_SHOT=<png> it saves a picture of the editor.
#include "Editor.h"
#include <iostream>

static int failures = 0;
#define CHECK(x) do { if (! (x)) { ++failures; std::cout << "FAILED line " << __LINE__ << ": " #x "\n"; } } while (false)

struct Transport : juce::AudioPlayHead
{
    juce::Optional<PositionInfo> getPosition() const override
    {
        PositionInfo p;
        p.setIsPlaying (playing);
        p.setBpm (128.0);
        p.setPpqPosition (ppq);
        p.setTimeSignature (TimeSignature { 4, 4 });
        return p;
    }
    bool playing = false;
    double ppq = 33.0; // bar 9, beat 2
};

static void prepare (StemStudioProcessor& p, double rate, int block)
{
    p.setRateAndBufferSizeDetails (rate, block); // as every plugin wrapper does
    p.prepareToPlay (rate, block);
}

static void pump (int ms) { juce::MessageManager::getInstance()->runDispatchLoopUntil (ms); }

static void ramp (juce::AudioBuffer<float>& b, int& n)
{
    for (int i = 0; i < b.getNumSamples(); ++i, ++n)
        for (int c = 0; c < b.getNumChannels(); ++c)
            b.setSample (c, i, static_cast<float> (n % 1000) * (c == 0 ? 0.0005f : -0.0005f));
}

static void testRecording()
{
    // set by CTest, so the user's own recordings are never touched
    if (juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_RECORDINGS", {}).isEmpty())
    {
        std::cout << "STEMSTUDIO_RECORDINGS is not set\n";
        ++failures;
        return;
    }
    StemStudioProcessor::recordings().deleteRecursively();
    auto p = std::make_unique<StemStudioProcessor>();
    Transport transport;
    p->setPlayHead (&transport);
    prepare (*p, 48000, 512);
    juce::AudioBuffer<float> b (2, 512);
    juce::MidiBuffer midi;
    int n = 0;

    CHECK (p->startRecording());
    ramp (b, n);
    p->processBlock (b, midi);
    CHECK (p->recording() == StemStudioProcessor::Recording::armed); // waits for the transport
    transport.playing = true;
    n = 0;
    for (int i = 0; i < 200; ++i)
    {
        ramp (b, n);
        const juce::AudioBuffer<float> before (b);
        p->processBlock (b, midi);
        CHECK (juce::exactlyEqual (b.getSample (1, 77), before.getSample (1, 77))); // input passes untouched
        if (i % 20 == 0)
            pump (5);
    }
    transport.playing = false;
    p->processBlock (b, midi);
    pump (100);
    CHECK (p->recording() == StemStudioProcessor::Recording::off);
    CHECK (juce::exactlyEqual (p->source().bpm, 128.0) && p->options.projectTempo);
    CHECK (p->source().startsAt == "9.2");
    CHECK (p->notice.isEmpty());

    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto file = p->source().file;
    {
        std::unique_ptr<juce::AudioFormatReader> r (formats.createReaderFor (file));
        CHECK (r != nullptr);
        if (r != nullptr)
        {
            CHECK (r->lengthInSamples == 200 * 512 && r->numChannels == 2 && juce::exactlyEqual (r->sampleRate, 48000.0));
            juce::AudioBuffer<float> all (2, 200 * 512), expected (2, 200 * 512);
            r->read (&all, 0, 200 * 512, 0, true, true);
            n = 0;
            ramp (expected, n);
            int wrong = 0;
            for (int i = 0; i < all.getNumSamples(); ++i)
                wrong += ! juce::exactlyEqual (all.getSample (0, i), expected.getSample (0, i));
            CHECK (wrong == 0);
        }
    }

    // state survives a project reload
    p->options.stems = { "bass", "drums" };
    p->options.quality = "max";
    juce::MemoryBlock state;
    p->getStateInformation (state);
    auto q = std::make_unique<StemStudioProcessor>();
    q->setStateInformation (state.getData(), static_cast<int> (state.getSize()));
    CHECK (q->options.stems == p->options.stems && q->options.quality == "max" && q->options.projectTempo);
    CHECK (q->source().file == file && q->source().startsAt == "9.2");
    q->setStateInformation ("garbage", 7);

    // nothing played: no empty file stays behind
    CHECK (p->startRecording());
    p->stopRecording();
    CHECK (p->notice.isNotEmpty() && p->source().file == file);
    CHECK (StemStudioProcessor::recordings().getNumberOfChildFiles (juce::File::findFiles) == 1);

    // a changed sample rate ends the recording cleanly
    transport.playing = true;
    CHECK (p->startRecording());
    for (int i = 0; i < 100; ++i)
        p->processBlock (b, midi);
    prepare (*p, 44100, 256);
    pump (50);
    CHECK (p->recording() == StemStudioProcessor::Recording::off);
}

static juce::File makeSession (const juce::File& folder)
{
    // two constant stems of 0.25 and 0.5, plus a third file that is missing
    folder.getChildFile ("Audio").createDirectory();
    for (int i = 0; i < 2; ++i)
    {
        juce::AudioBuffer<float> b (2, 44100 * 3);
        for (int c = 0; c < 2; ++c)
            juce::FloatVectorOperations::fill (b.getWritePointer (c), i == 0 ? 0.25f : 0.5f, b.getNumSamples());
        auto stream = std::make_unique<juce::FileOutputStream> (folder.getChildFile ("Audio/" + juce::String (i) + ".wav"));
        std::unique_ptr<juce::AudioFormatWriter> w (juce::WavAudioFormat().createWriterFor (stream.release(), 44100, 2, 32, {}, 0));
        w->writeFromAudioSampleBuffer (b, 0, b.getNumSamples());
    }
    folder.getChildFile ("session.json").replaceWithText (R"({"title": "Two", "bpm": 120, "duration": 3.0, "sample_rate": 44100, "key": "A minor", "warnings": ["Bass MIDI failed"],
        "chords_midi": "MIDI/00 Chords.mid", "chords": [{"start": 0, "end": 1.5, "name": "Am"}, {"start": 1.5, "end": 3, "name": "F/A"}], "tracks": [
        {"label": "A", "color": "#e8618c", "file": "Audio/0.wav", "midi": null, "notes": [], "silent": false, "peaks": [[-0.2, 0.2], [-0.5, 0.5]]},
        {"label": "B", "color": "#e5a03b", "file": "Audio/1.wav", "midi": "MIDI/1.mid", "notes": [[0, 1, 60, 90]], "silent": false, "peaks": []},
        {"label": "Gone", "color": "#8a909c", "file": "Audio/2.wav", "midi": null, "notes": [], "silent": true, "peaks": []}]})");
    return folder;
}

static void testPlayer (const juce::File& folder)
{
    juce::String error;
    CHECK (Session::load (folder.getChildFile ("nothing"), error) == nullptr && error.isNotEmpty());
    auto p = std::make_unique<StemStudioProcessor>();
    p->setNonRealtime (true);
    prepare (*p, 48000, 480); // another rate than the files
    CHECK (p->openSession (makeSession (folder.getChildFile ("Two"))));
    CHECK (p->session()->key == "A minor" && p->session()->chords.size() == 2 && p->session()->chords[1].name == "F/A");
    CHECK (p->notice == "Bass MIDI failed");
    CHECK (p->session()->chordMidi.getFileName() == "00 Chords.mid");
    juce::AudioBuffer<float> b (2, 480);
    juce::MidiBuffer midi;
    const auto level = [&]
    {
        for (int i = 0; i < 10; ++i)
        {
            b.clear();
            p->processBlock (b, midi);
        }
        return b.getSample (0, 240);
    };
    CHECK (juce::exactlyEqual (level(), 0.0f));
    p->player.play();
    CHECK (std::abs (level() - 0.75f) < 1e-3f);
    p->player.setAudible (0, false);
    CHECK (std::abs (level() - 0.5f) < 1e-3f);
    p->player.setPosition (2.0);
    CHECK (std::abs (level() - 0.5f) < 1e-3f);
    CHECK (std::abs (p->player.position() - 2.1) < 0.05);
    p->player.stop();
    CHECK (juce::exactlyEqual (level(), 0.0f));
}

/** Answers like the real engine, which knows only its own jobs. */
struct FakeEngine : juce::Thread
{
    explicit FakeEngine (bool ownsJob) : Thread ("fake engine"), owns (ownsJob)
    {
        CHECK (listener.createListener (0, "127.0.0.1"));
        startThread();
    }
    ~FakeEngine() override
    {
        signalThreadShouldExit();
        listener.close();
        stopThread (5000);
    }
    void announce()
    {
        Engine::home().createDirectory();
        Engine::home().getChildFile ("engine.json").replaceWithText ("{\"port\": " + juce::String (listener.getBoundPort()) + "}");
    }
    void run() override
    {
        while (! threadShouldExit())
        {
            const std::unique_ptr<juce::StreamingSocket> client (listener.waitForNextConnection());
            if (client == nullptr)
                continue;
            char text[4096] {};
            client->waitUntilReady (true, 1000);
            client->read (text, sizeof (text) - 1, false);
            const juce::String request (text);
            juce::String status ("200 OK"), body ("{\"plugin_api\": 1}");
            if (request.startsWith ("POST"))
            {
                status = "201 Created";
                body = "{\"id\": \"job\"}";
            }
            else if (request.startsWith ("GET /api/jobs"))
                body = owns ? "[{\"id\": \"job\", \"state\": \"running\", \"message\": \"Working\", \"progress\": 0.5}]" : "[]";
            const auto answer = "HTTP/1.1 " + status + "\r\n\r\n" + body;
            client->write (answer.toRawUTF8(), static_cast<int> (answer.getNumBytesAsUTF8()));
        }
    }
    juce::StreamingSocket listener;
    const bool owns;
};

static void testJobSurvivesAnotherEngine (const juce::File& song)
{
    if (juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_HOME", {}).isEmpty())
        return; // never write into the real installation
    FakeEngine first (true), second (false);
    first.announce();
    Engine engine;
    engine.submit (song, "Song", {});
    for (int i = 0; i < 100 && engine.snapshot().message != "Working"; ++i)
        pump (50);
    CHECK (engine.snapshot().message == "Working");
    second.announce(); // the desktop app was started
    engine.connect();  // and the plugin window opened again
    pump (1500);
    CHECK (engine.snapshot().job == Engine::Job::active && engine.snapshot().message == "Working");
}

static void testEndToEnd (const juce::File& song)
{
    auto p = std::make_unique<StemStudioProcessor>();
    prepare (*p, 48000, 512);
    CHECK (p->setSource (song));
    p->options.stems = { "kick", "bass" };
    p->options.quality = "fast";
    p->split();
    const auto deadline = juce::Time::getMillisecondCounter() + 20u * 60u * 1000u;
    while (p->engine.snapshot().job == Engine::Job::active && juce::Time::getMillisecondCounter() < deadline)
        pump (200);
    pump (300);
    const auto s = p->engine.snapshot();
    std::cout << "end to end: " << s.message << "  " << s.folder.getFullPathName() << "\n";
    CHECK (s.job == Engine::Job::done);
    CHECK (p->session() != nullptr && p->session()->tracks.size() == 3);
    if (p->session() != nullptr)
        for (auto& t : p->session()->tracks)
            CHECK (t.audio.existsAsFile() && (t.midi == juce::File() || t.midi.existsAsFile()));
    CHECK (song.existsAsFile());

    p->split(); // and cancelling works
    for (int i = 0; i < 100 && p->engine.snapshot().message == "Starting"; ++i)
        pump (50);
    p->engine.cancel();
    for (int i = 0; i < 600 && p->engine.snapshot().job == Engine::Job::active; ++i)
        pump (100);
    CHECK (p->engine.snapshot().job == Engine::Job::cancelled);
}

static void screenshot (const juce::File& png)
{
    auto p = std::make_unique<StemStudioProcessor>();
    prepare (*p, 48000, 512);
    const juce::File session (juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_SHOT_SESSION", {}));
    const juce::File song (juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_SHOT_SONG", {}));
    if (song.existsAsFile())
        p->setSource (song);
    if (session.isDirectory())
        p->openSession (session);
    std::unique_ptr<juce::AudioProcessorEditor> editor (p->createEditor());
    p->editorBeingDeleted (nullptr);
    p->player.setPosition (juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_SHOT_AT", "0").getDoubleValue());
    for (int i = 0; i < 600 && p->engine.snapshot().info.isVoid() && p->engine.snapshot().link != Engine::Link::missing; ++i)
        pump (100);
    pump (300);
    const auto save = [] (juce::Component& c, const juce::File& f)
    {
        f.deleteFile();
        juce::FileOutputStream out (f);
        juce::PNGImageFormat().writeImageToStream (c.createComponentSnapshot (c.getLocalBounds(), true, 2.0f), out);
    };
    save (*editor, png);
    const auto info = p->engine.snapshot().info;
    if (info.isObject())
    {
        Look look;
        StemPicker picker (info, { "vocal", "bass" }, [] (juce::StringArray) {});
        picker.setLookAndFeel (&look);
        picker.setOpaque (false);
        save (picker, png.getSiblingFile (png.getFileNameWithoutExtension() + "-picker.png"));
        picker.setLookAndFeel (nullptr);
    }
}

int main()
{
    const juce::ScopedJuceInitialiser_GUI gui;
    const auto shot = juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_SHOT", {});
    const auto song = juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_E2E", {});
    if (shot.isNotEmpty())
        screenshot (juce::File (shot));
    else if (song.isNotEmpty())
        testEndToEnd (juce::File (song));
    else
    {
        const juce::TemporaryFile temporary;
        const auto folder = temporary.getFile();
        folder.createDirectory();
        testRecording();
        testPlayer (folder);
        testJobSurvivesAnotherEngine (folder);
        folder.deleteRecursively();
    }
    std::cout << (failures == 0 ? "all plugin checks passed\n" : "plugin checks FAILED\n");
    return failures == 0 ? 0 : 1;
}
