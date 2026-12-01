#include "LinkService.h"

namespace bubleon {

// ------------------------------------------------------------------------------- CaptureWriter
CaptureWriter::CaptureWriter() : juce::Thread("BUB LEON capture") {}

CaptureWriter::~CaptureWriter() { stop(); }

bool CaptureWriter::start(const juce::File& f, double sampleRate) {
    stop();
    f.getParentDirectory().createDirectory();
    if (f.existsAsFile()) return false;                       // never overwrite
    auto stream = std::make_unique<juce::FileOutputStream>(f);
    if (!stream->openedOk()) return false;
    juce::WavAudioFormat wav;
    std::unique_ptr<juce::AudioFormatWriter> w(wav.createWriterFor(stream.get(), sampleRate, 2, 24, {}, 0));
    if (w == nullptr) return false;
    stream.release();                                          // owned by the writer now
    {
        const juce::ScopedLock sl(lock);
        writer = std::move(w);
        file = f;
    }
    fifo.reset();
    written.store(0);
    overruns.store(0);
    recording.store(true);
    startThread();
    return true;
}

void CaptureWriter::stop() {
    if (!recording.exchange(false) && !isThreadRunning()) return;
    stopThread(4000);
    const juce::ScopedLock sl(lock);
    writer.reset();                                            // flushes and closes the file
}

void CaptureWriter::push(const float* l, const float* r, int n) noexcept {
    if (!recording.load(std::memory_order_relaxed)) return;
    int s1, z1, s2, z2;
    fifo.prepareToWrite(n, s1, z1, s2, z2);
    if (z1 + z2 < n) overruns.fetch_add(1);
    if (z1 > 0) { ring.copyFrom(0, s1, l, z1); ring.copyFrom(1, s1, r, z1); }
    if (z2 > 0) { ring.copyFrom(0, s2, l + z1, z2); ring.copyFrom(1, s2, r + z1, z2); }
    fifo.finishedWrite(z1 + z2);
}

void CaptureWriter::run() {
    juce::AudioBuffer<float> chunk(2, 8192);
    auto drain = [&] {
        for (;;) {
            const int ready = juce::jmin(fifo.getNumReady(), 8192);
            if (ready <= 0) return;
            int s1, z1, s2, z2;
            fifo.prepareToRead(ready, s1, z1, s2, z2);
            for (int ch = 0; ch < 2; ++ch) {
                if (z1 > 0) chunk.copyFrom(ch, 0, ring, ch, s1, z1);
                if (z2 > 0) chunk.copyFrom(ch, z1, ring, ch, s2, z2);
            }
            fifo.finishedRead(z1 + z2);
            const juce::ScopedLock sl(lock);
            if (writer) writer->writeFromAudioSampleBuffer(chunk, 0, z1 + z2);
            written.fetch_add(z1 + z2);
        }
    };
    while (!threadShouldExit()) {
        drain();
        wait(20);
    }
    drain();
}

// ------------------------------------------------------------------------------- LinkService
LinkService::LinkService(MeterValues& m, CaptureWriter& c, std::function<void()> reset)
    : juce::Thread("BUB LEON link"), meters(m), capture(c), resetMeters(std::move(reset)) {
    instance = juce::String::toHexString(juce::Random::getSystemRandom().nextInt()).substring(0, 6);
    if (auto port = juce::SystemStats::getEnvironmentVariable("BUBLEON_PLUGIN_PORT", {}); port.isNotEmpty())
        backendPort = port.getIntValue();
    tx = std::make_unique<juce::DatagramSocket>(false);
    rx = std::make_unique<juce::DatagramSocket>(false);
    if (rx->bindToPort(0, "127.0.0.1")) boundPort.store(rx->getBoundPort());
    startThread();
    startTimerHz(20);
}

LinkService::~LinkService() {
    stopTimer();
    signalThreadShouldExit();
    if (rx) rx->shutdown();
    stopThread(2000);
    capture.stop();
}

juce::File LinkService::homeFolder() {
    auto env = juce::SystemStats::getEnvironmentVariable("BUBLEON_HOME", {});
    if (env.isNotEmpty()) return juce::File(env);
#if JUCE_WINDOWS
    return juce::File(juce::SystemStats::getEnvironmentVariable("APPDATA", {})).getChildFile("BubLeon");
#else
    return juce::File::getSpecialLocation(juce::File::userHomeDirectory).getChildFile(".bubleon");
#endif
}

bool LinkService::tokenMatches(const juce::String& token) const {
    const auto expected = homeFolder().getChildFile("api_token").loadFileAsString().trim();
    if (expected.isEmpty() || token.length() != expected.length()) return false;
    int diff = 0;                                              // constant-time comparison
    for (int i = 0; i < expected.length(); ++i) diff |= (int) (expected[i] ^ token[i]);
    return diff == 0;
}

void LinkService::send(const juce::var& obj) {
    const auto text = juce::JSON::toString(obj, true);
    tx->write("127.0.0.1", backendPort, text.toRawUTF8(), (int) text.getNumBytesAsUTF8());
}

void LinkService::timerCallback() {
    auto* o = new juce::DynamicObject();
    o->setProperty("type", "meters");
    o->setProperty("inst", instance);
    o->setProperty("ver", JucePlugin_VersionString);
    o->setProperty("cmd", boundPort.load());
    o->setProperty("sr", sampleRate.load());
    o->setProperty("m", meters.momentary.load());
    o->setProperty("s", meters.shortTerm.load());
    o->setProperty("i", meters.integrated.load());
    o->setProperty("lra", meters.lra.load());
    o->setProperty("tp", meters.truePeak.load());
    o->setProperty("pk", meters.samplePeak.load());
    o->setProperty("corr", meters.correlation.load());
    juce::Array<juce::var> bands;
    for (auto& b : meters.bands) bands.add(b.load());
    o->setProperty("bands", bands);
    auto* cap = new juce::DynamicObject();
    cap->setProperty("on", capture.isRecording());
    cap->setProperty("sec", (double) capture.framesWritten() / juce::jmax(1.0, sampleRate.load()));
    o->setProperty("cap", juce::var(cap));
    send(juce::var(o));
}

juce::String LinkService::startCapture(const juce::String& rawName) {
    auto name = juce::File::createLegalFileName(rawName.isEmpty() ? "capture" : rawName).substring(0, 80);
    auto dir = homeFolder().getChildFile("captures");     // the only folder the plugin writes to
    auto f = dir.getNonexistentChildFile(name, ".wav", false);
    if (!capture.start(f, sampleRate.load())) return "could not open " + f.getFullPathName();
    auto* o = new juce::DynamicObject();
    o->setProperty("type", "capture"); o->setProperty("inst", instance);
    o->setProperty("state", "recording"); o->setProperty("file", f.getFullPathName());
    send(juce::var(o));
    return {};
}

juce::String LinkService::stopCapture() {
    const auto f = capture.currentFile();
    capture.stop();
    auto* o = new juce::DynamicObject();
    o->setProperty("type", "capture"); o->setProperty("inst", instance);
    o->setProperty("state", "stopped"); o->setProperty("file", f.getFullPathName());
    o->setProperty("frames", (juce::int64) capture.framesWritten());
    o->setProperty("overruns", capture.overruns.load());
    send(juce::var(o));
    return {};
}

void LinkService::handleCommand(const juce::String& text) {
    const auto v = juce::JSON::parse(text);
    if (!v.isObject()) return;
    if (!tokenMatches(v["token"].toString())) {
        const juce::ScopedLock sl(lock);
        error = "rejected command with invalid token";
        return;
    }
    const auto cmd = v["cmd"].toString();
    {
        const juce::ScopedLock sl(lock);
        lastCmd = cmd;
        error.clear();
    }
    received.fetch_add(1);
    if (cmd == "capture_start") {
        if (auto err = startCapture(v["name"].toString()); err.isNotEmpty()) {
            const juce::ScopedLock sl(lock);
            error = err;
        }
    } else if (cmd == "capture_stop") {
        stopCapture();
    } else if (cmd == "reset") {
        if (resetMeters) resetMeters();
    }
}

void LinkService::run() {
    char buffer[8192];
    while (!threadShouldExit()) {
        if (rx == nullptr || boundPort.load() == 0) { wait(200); continue; }
        if (rx->waitUntilReady(true, 100) != 1) continue;
        juce::String senderIP;
        int senderPort = 0;
        const int n = rx->read(buffer, (int) sizeof(buffer) - 1, false, senderIP, senderPort);
        if (n <= 0 || senderIP != "127.0.0.1") continue;           // localhost only
        handleCommand(juce::String::fromUTF8(buffer, n));
    }
}

}  // namespace bubleon
