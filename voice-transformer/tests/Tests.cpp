// Headless tests.  voxmorph_tests [--snapshot out.png]
#include "PluginEditor.h"
#include "PluginProcessor.h"
#include <cstdlib>
#include <iostream>
#include <new>
#include <thread>

using namespace voxmorph;

// Counts heap use inside processBlock.
static thread_local bool watchHeap = false;
static std::atomic<int> heapCalls { 0 };
void* operator new (std::size_t size)
{
    if (watchHeap) ++heapCalls;
    if (void* p = std::malloc (size == 0 ? 1 : size)) return p;
    throw std::bad_alloc();
}
void* operator new[] (std::size_t size)                { return operator new (size); }
void operator delete (void* p) noexcept                { if (watchHeap) ++heapCalls; std::free (p); }
void operator delete[] (void* p) noexcept              { operator delete (p); }
void operator delete (void* p, std::size_t) noexcept   { operator delete (p); }
void operator delete[] (void* p, std::size_t) noexcept { operator delete (p); }

static int failures = 0, checks = 0;
#define CHECK(condition) do { ++checks; if (! (condition)) { ++failures; std::cout << "  FAILED line " << __LINE__ << ": " #condition "\n"; } } while (false)

struct FakeHost final : juce::AudioPlayHead
{
    explicit FakeHost (double sampleRate = 48000.0, bool hostDriven = true) : proc (std::make_unique<VoxMorphProcessor> (hostDriven)), rate (sampleRate)
    {
        proc->setPlayHead (this);
        proc->setRateAndBufferSizeDetails (rate, 512);
        proc->prepareToPlay (rate, 512);
    }
    juce::Optional<PositionInfo> getPosition() const override
    {
        PositionInfo info;
        info.setTimeInSamples (time);
        info.setIsPlaying (playing);
        return info;
    }
    /** Processes n samples in uneven blocks; input(t) is a function of the timeline. Returns the left output. */
    std::vector<float> run (int n, const std::function<float (int64_t)>& input, bool paced = false)
    {
        std::vector<float> result;
        juce::MidiBuffer midi;
        const int sizes[] { 512, 64, 333, 1, 480 };
        for (int done = 0, b = 0; done < n; ++b)
        {
            const int size = juce::jmin (n - done, sizes[b % 5]);
            juce::AudioBuffer<float> buffer (2, size);
            for (int i = 0; i < size; ++i)
                for (int ch = 0; ch < 2; ++ch)
                    buffer.setSample (ch, i, input (time + i));
            watchHeap = true;
            proc->processBlock (buffer, midi);
            watchHeap = false;
            result.insert (result.end(), buffer.getReadPointer (0), buffer.getReadPointer (0) + size);
            if (playing) time += size;
            done += size;
            if (paced && b % 20 == 0) juce::Thread::sleep (1);
        }
        return result;
    }
    bool waitFor (State s, int ms = 20000) const
    {
        for (int i = 0; i < ms / 2; ++i) { if (proc->getState() == s) return true; juce::Thread::sleep (2); }
        return false;
    }
    bool waitForTake (int ms = 5000) const
    {
        for (int i = 0; i < ms / 2; ++i)
        {
            if (proc->getState() != State::Recording && proc->getTake() != nullptr) return true;
            juce::Thread::sleep (2);
        }
        return false;
    }
    void set (const char* id, float v) const { auto* p = proc->apvts.getParameter (id); p->setValueNotifyingHost (p->convertTo0to1 (v)); }
    void capture (int64_t from, int n, const std::function<float (int64_t)>& input)
    {
        proc->startCapture();
        CHECK (waitFor (State::Recording));
        playing = true;
        time = from;
        run (n, input);
        playing = false;
        run (512, input);
        CHECK (waitForTake());
    }
    std::unique_ptr<VoxMorphProcessor> proc;
    double rate;
    int64_t time = 0;
    bool playing = false;
};

static float noiseAt (int64_t t) // deterministic noise, unique per timeline position
{
    auto x = (uint32_t) t * 2654435761u;
    x ^= x >> 15; x *= 2246822519u; x ^= x >> 13;
    return 0.4f * ((float) (x >> 8) / 8388608.0f - 1.0f);
}
static float silence (int64_t) { return 0.0f; }
static std::function<float (int64_t)> sine (double hz, double rate)
{
    return [=] (int64_t t) { return 0.4f * (float) std::sin (2.0 * kPi * hz * (double) t / rate); };
}
static double frequencyOf (const std::vector<float>& x, size_t from, size_t to, double rate)
{
    double first = -1.0, last = 0.0; int cycles = -1;
    for (size_t i = from + 1; i < to; ++i)
        if (x[i - 1] < 0.0f && x[i] >= 0.0f)
        {
            last = (double) i - x[i] / (x[i] - x[i - 1]);
            if (first < 0.0) first = last;
            ++cycles;
        }
    return cycles > 0 ? cycles * rate / (last - first) : 0.0;
}
static float maxDifference (const std::vector<float>& a, size_t from, size_t to, const std::function<float (size_t)>& expected)
{
    float worst = 0.0f;
    for (size_t i = from; i < to; ++i) worst = juce::jmax (worst, std::abs (a[i] - expected (i)));
    return worst;
}

static void testDsp()
{
    std::cout << "DSP blocks\n";
    std::vector<float> source (48000);
    for (size_t i = 0; i < source.size(); ++i) source[i] = noiseAt ((int64_t) i);
    TimelinePitchShifter shifter;
    shifter.prepare (48000.0);
    std::vector<float> out (source.size());
    for (size_t i = 0; i < out.size(); ++i) out[i] = shifter.next (source.data(), (int) source.size(), (double) i, 1.0, 1.0);
    CHECK (maxDifference (out, 0, out.size(), [&] (size_t i) { return source[i]; }) < 1.0e-6f);

    const auto tone = sine (220.0, 48000.0);
    for (size_t i = 0; i < source.size(); ++i) source[i] = tone ((int64_t) i);
    for (const double semitones : { -12.0, -5.0, 3.0, 12.0 })
    {
        const double ratio = std::pow (2.0, semitones / 12.0);
        shifter.reset();
        for (size_t i = 0; i < out.size(); ++i) out[i] = shifter.next (source.data(), (int) source.size(), (double) i, 1.0, ratio);
        const double cents = 1200.0 * std::log2 (frequencyOf (out, 4000, 44000, 48000.0) / (220.0 * ratio));
        float peak = 1.0f; // lowest 10 ms peak: grains that cancel would show up as a dip
        for (size_t i = 4000; i + 480 < 44000; i += 480)
            peak = juce::jmin (peak, juce::FloatVectorOperations::findMaximum (out.data() + i, 480));
        std::cout << "  " << semitones << " st: " << cents << " cents off, lowest peak " << peak << "\n";
        CHECK (std::abs (cents) < 3.0);
        CHECK (peak > 0.36f);
    }

    const auto down = resample (source, 48000.0, 16000.0), back = resample (down, 16000.0, 48000.0);
    CHECK (down.size() == 16000 && back.size() == 48000);
    CHECK (maxDifference (back, 500, 47500, [&] (size_t i) { return source[i]; }) < 2.0e-3f);

    std::vector<float> added;
    CHECK (overlapAdd (source, added, 5000, 700, [] (const float* a, float* b) { std::copy_n (a, 5000, b); }, {}));
    CHECK (maxDifference (added, 0, added.size(), [&] (size_t i) { return source[i]; }) < 1.0e-5f);
    CHECK (! overlapAdd (source, added, 5000, 700, [] (const float* a, float* b) { std::copy_n (a, 5000, b); }, [] (float p) { return p < 0.5f; }));
}

static void testHostSync()
{
    std::cout << "Capture, process and playhead sync\n";
    FakeHost host;
    host.proc->startCapture();
    CHECK (host.waitFor (State::Recording));
    host.time = 100000;
    auto passed = host.run (2000, noiseAt); // stopped: armed, passes audio, records nothing
    CHECK (host.proc->isArmed());
    host.playing = true;
    const int64_t start = host.time;
    passed = host.run (48000, noiseAt);
    CHECK (maxDifference (passed, 0, passed.size(), [&] (size_t i) { return noiseAt (start + (int64_t) i); }) == 0.0f);
    host.playing = false;
    host.run (512, noiseAt); // stopping the DAW ends the take
    CHECK (host.waitForTake());

    const auto take = host.proc->getTake();
    CHECK (take != nullptr && take->startSample == start && take->dry.size() == 48000);
    CHECK (maxDifference (take->dry, 0, take->dry.size(), [&] (size_t i) { return noiseAt (start + (int64_t) i); }) < 1.0e-7f);
    CHECK (host.proc->getState() == State::Idle);

    host.proc->startProcessing();
    CHECK (host.waitFor (State::Ready));
    const auto done = host.proc->getTake();
    CHECK (done->wet.size() == 48000 && done->wetBackend == "Stub DSP");

    // Dry playback from the middle of the take lands on the same timeline samples.
    host.set (ids::mix, 0.0f);
    host.run (4000, silence);
    host.playing = true;
    host.time = start + 12345;
    auto out = host.run (20000, silence);
    CHECK (maxDifference (out, 200, out.size(), [&] (size_t i) { return noiseAt (start + 12345 + (int64_t) i); }) < 1.0e-6f);
    host.time = start + 777; // loop wrap
    out = host.run (5000, silence);
    CHECK (maxDifference (out, 200, out.size(), [&] (size_t i) { return noiseAt (start + 777 + (int64_t) i); }) < 1.0e-6f);

    // Wet playback is the processed buffer at the playhead.
    host.set (ids::mix, 100.0f);
    host.time = start;
    out = host.run (48000 + 5000, silence);
    CHECK (maxDifference (out, 2000, 47000, [&] (size_t i) { return done->wet[i]; }) < 1.0e-5f);
    CHECK (maxDifference (out, 48300, out.size(), [] (size_t) { return 0.0f; }) == 0.0f);

    // Outside the take the live input passes.
    host.time = 0;
    out = host.run (5000, noiseAt);
    CHECK (maxDifference (out, 0, out.size(), [] (size_t i) { return noiseAt ((int64_t) i); }) < 1.0e-7f);
    CHECK (host.proc->getPlayheadSeconds() < 0.0);

    // Every control moving at once stays finite and allocation-free.
    host.time = start;
    host.set (ids::transpose, 7.0f);  host.set (ids::tone, 60.0f);  host.set (ids::doubler, 1.0f);  host.set (ids::gain, -6.0f);
    out = host.run (30000, silence);
    bool finite = true; float peak = 0.0f;
    for (float s : out) { finite = finite && std::isfinite (s); peak = juce::jmax (peak, std::abs (s)); }
    CHECK (finite && peak > 0.01f && peak < 2.0f);

    // A jump while recording ends the take before the jump.
    host.proc->startCapture();
    CHECK (host.waitFor (State::Recording));
    const int64_t second = host.time;
    host.run (6000, noiseAt);
    host.time = 500000;
    host.run (1000, noiseAt);
    host.playing = false;
    CHECK (host.waitForTake());
    for (int i = 0; i < 500 && host.proc->getTake() == done; ++i) juce::Thread::sleep (2);
    CHECK (host.proc->getTake()->startSample == second && host.proc->getTake()->dry.size() == 6000);

    host.proc->clear();
    for (int i = 0; i < 500 && host.proc->getTake() != nullptr; ++i) juce::Thread::sleep (2);
    CHECK (host.proc->getTake() == nullptr && host.proc->getState() == State::Idle);
}

static void testTransposeAndRates()
{
    std::cout << "Transpose and sample-rate change\n";
    FakeHost host (44100.0);
    host.capture (44100, 88200, sine (220.0, 44100.0));
    host.proc->startProcessing();
    CHECK (host.waitFor (State::Ready));
    host.set (ids::transpose, 12.0f);
    host.playing = true;
    host.time = 44100;
    auto out = host.run (80000, silence);
    CHECK (std::abs (frequencyOf (out, 5000, 75000, 44100.0) - 440.0) < 1.5);

    host.set (ids::transpose, 0.0f);
    host.set (ids::mix, 0.0f);
    host.rate = 96000.0;
    host.proc->prepareToPlay (96000.0, 512);
    host.time = 96000; // still one second into the project
    out = host.run (150000, silence);
    const auto expected = sine (220.0, 96000.0);
    CHECK (maxDifference (out, 1000, 150000, [&] (size_t i) { return expected (96000 + (int64_t) i); }) < 2.0e-3f);
}

static void testStandalone()
{
    std::cout << "Standalone transport\n";
    FakeHost host (48000.0, false);
    host.proc->startCapture();
    CHECK (host.waitFor (State::Recording));
    host.run (24000, noiseAt);
    host.proc->stopCapture();
    CHECK (host.waitForTake());
    host.proc->startProcessing();
    CHECK (host.waitFor (State::Ready));
    host.set (ids::mix, 0.0f);
    host.run (3000, silence);
    host.proc->setPreview (true);
    const auto dry = host.proc->getTake();
    const auto out = host.run (30000, silence);
    CHECK (maxDifference (out, 200, 23900, [&] (size_t i) { return dry->dry[i]; }) < 1.0e-6f);
    CHECK (! host.proc->isPreviewing()); // stops at the end
}

static void testState()
{
    std::cout << "Project save and restore\n";
    juce::MemoryBlock saved;
    Take::Ptr original;
    const juce::File model (juce::File::getSpecialLocation (juce::File::tempDirectory).getChildFile ("nothing-here.onnx"));
    {
        FakeHost host;
        host.capture (5000, 20000, noiseAt);
        host.set (ids::preset, 2.0f);
        host.set (ids::transpose, -4.0f);
        host.proc->startProcessing();
        CHECK (host.waitFor (State::Ready));
        host.proc->setModelForSlot (3, model);
        original = host.proc->getTake();
        host.proc->getStateInformation (saved);
    } // the destructor must have finished writing the take
    CHECK (saved.getSize() < 4000);
    {
        FakeHost host;
        host.proc->setStateInformation (saved.getData(), (int) saved.getSize());
        CHECK (host.waitFor (State::Ready));
        const auto take = host.proc->getTake();
        CHECK (take != nullptr && take->dry == original->dry && take->wet == original->wet);
        CHECK (take != nullptr && take->startSample == 5000 && take->wetPreset == 2 && take->wetBackend == "Stub DSP");
        CHECK (host.proc->getPreset() == 2 && host.proc->getModelForSlot (3) == model);
        CHECK (juce::roundToInt (host.proc->apvts.getRawParameterValue (ids::transpose)->load()) == -4);
    }
    CHECK (Take::fileFor (original->id).deleteFile());
    {
        FakeHost host; // missing audio: say so, and keep the reference when saving again
        host.proc->setStateInformation (saved.getData(), (int) saved.getSize());
        for (int i = 0; i < 1000 && host.proc->getMessage().isEmpty(); ++i) juce::Thread::sleep (2);
        CHECK (host.proc->getMessage().contains ("missing") && host.proc->getState() == State::Idle);
        juce::MemoryBlock again;
        host.proc->getStateInformation (again);
        const auto session = juce::ValueTree::readFromData (again.getData(), again.getSize()).getChildWithName ("SESSION");
        CHECK (session["take"].toString() == original->id);
        host.proc->setStateInformation ("garbage", 7);
    }
}

static void testCancelAndStress()
{
    std::cout << "Cancel and thread stress\n";
    FakeHost host;
    host.capture (0, 48000 * 9, noiseAt);
    const auto before = host.proc->getTake();
    host.proc->startProcessing();
    host.proc->cancelProcessing();
    CHECK (host.waitFor (State::Idle));
    CHECK (host.proc->getTake() == before && host.proc->getMessage() == "Processing cancelled");

    std::atomic<bool> stop { false };
    std::thread audio ([&]
    {
        while (! stop) { host.playing = ! host.playing; host.time = 0; host.run (20000, noiseAt, true); }
    });
    juce::Random random (7);
    for (int i = 0; i < 400; ++i)
    {
        switch (random.nextInt (8))
        {
            case 0: case 1: host.proc->startCapture(); break;
            case 2: host.proc->stopCapture(); break;
            case 3: case 4: host.proc->startProcessing(); break;
            case 5: host.proc->cancelProcessing(); break;
            case 6: host.proc->setPreview (random.nextBool()); break;
            default: if (random.nextInt (4) == 0) host.proc->clear(); break;
        }
        if (const auto t = host.proc->getTake()) CHECK (! t->dry.empty());
        juce::Thread::sleep (random.nextInt (8));
    }
    host.proc->cancelProcessing();
    host.proc->stopCapture();
    juce::Thread::sleep (100);
    stop = true;
    audio.join();
    CHECK (host.proc->getState() == State::Idle || host.proc->getState() == State::Ready);
}

static void testModels()
{
    std::cout << "Models\n";
    const juce::File models (VOXMORPH_TEST_MODELS);
    InferenceEngine engine;
    std::vector<float> in (100000), out;
    const auto tone = sine (440.0, 44100.0);
    for (size_t i = 0; i < in.size(); ++i) in[i] = tone ((int64_t) i);
    juce::String used;
   #if USE_ONNX_GPU
    engine.probeHardware();
    std::cout << "  GPU: " << (engine.getStatus().gpuReady ? "ready, " : "not available, ") << engine.getStatus().gpuDetail << "\n";
    CHECK (! engine.getStatus().gpuDetail.contains ("could not be loaded") && ! engine.getStatus().gpuDetail.contains ("too old"));
    for (const auto* name : { "half_gain_24k.onnx", "half_gain_fixed.onnx" })
    {
        CHECK (engine.loadModel (models.getChildFile (name)));
        CHECK (engine.runInference (in, 44100.0, 0, out, used, {}) == InferenceEngine::Outcome::ok);
        std::cout << "  " << used << " " << engine.getStatus().error << "\n";
        CHECK (used.startsWith (name));
        CHECK (maxDifference (out, 1000, 99000, [&] (size_t i) { return 0.5f * in[i]; }) < 2.0e-3f);
    }
    CHECK (! engine.loadModel (models.getChildFile ("mel_features.onnx")));
    CHECK (engine.getStatus().error.contains ("feature model"));
    CHECK (! engine.loadModel (models.getSiblingFile ("Tests.cpp")));
   #else
    CHECK (! engine.loadModel (models.getChildFile ("half_gain_24k.onnx")));
    CHECK (engine.getStatus().error.contains ("inactive"));
   #endif
    // Whatever went wrong above, processing still works.
    CHECK (engine.getStatus().device == Device::stub);
    CHECK (engine.runInference (in, 44100.0, 0, out, used, {}) == InferenceEngine::Outcome::ok && used == "Stub DSP");
}

static int snapshot (const juce::File& file)
{
    FakeHost host;
    const auto voice = [] (int64_t t)
    {
        const double s = (double) t / 48000.0, note = 180.0 + 40.0 * std::floor (std::fmod (s, 4.0));
        const double env = std::pow (std::abs (std::sin (kPi * s * 1.3)), 0.6) * (0.55 + 0.45 * std::sin (s * 0.9));
        return (float) (0.5 * env * (std::sin (2 * kPi * note * s) + 0.4 * std::sin (4 * kPi * note * s) + 0.2 * std::sin (6 * kPi * note * s)));
    };
    host.capture (0, 48000 * 8, voice);
    host.set (ids::transpose, 3.0f);  host.set (ids::tone, -25.0f);  host.set (ids::mix, 80.0f);  host.set (ids::doubler, 1.0f);
    host.proc->startProcessing();
    host.waitFor (State::Ready);
    const std::unique_ptr<juce::AudioProcessorEditor> editor (host.proc->createEditor());
    host.playing = true;
    host.time = 48000 * 3;
    host.run (6000, voice);
    juce::Thread::sleep (300);
    juce::MessageManager::getInstance()->runDispatchLoopUntil (100);
    dynamic_cast<VoxMorphEditor&> (*editor).refresh();
    file.deleteFile();
    juce::FileOutputStream stream (file);
    return juce::PNGImageFormat().writeImageToStream (editor->createComponentSnapshot (editor->getLocalBounds(), true, 2.0f), stream) ? 0 : 1;
}

int main (int argc, char** argv)
{
    juce::ScopedJuceInitialiser_GUI gui;
    const juce::ArgumentList args (argc, argv);
    if (args.containsOption ("--snapshot"))
        return snapshot (juce::File::getCurrentWorkingDirectory().getChildFile (args[1].text));

    const auto begin = juce::Time::getMillisecondCounter();
    testDsp();
    testHostSync();
    testTransposeAndRates();
    testStandalone();
    testState();
    testCancelAndStress();
    testModels();
    CHECK (heapCalls == 0);
    {
        const int before = heapCalls; // the detector itself must work
        watchHeap = true;
        delete std::make_unique<std::vector<float>> (10).release();
        watchHeap = false;
        CHECK (heapCalls > before);
        heapCalls = before;
    }
    std::cout << checks << " checks, " << failures << " failed, " << heapCalls << " heap calls in processBlock, "
              << (juce::Time::getMillisecondCounter() - begin) << " ms\n";
    return failures == 0 ? 0 : 1;
}
