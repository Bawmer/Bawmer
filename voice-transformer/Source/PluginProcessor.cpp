#include "PluginProcessor.h"
#include "PluginEditor.h"

namespace voxmorph
{
namespace
{
juce::AudioProcessorValueTreeState::ParameterLayout makeParameters()
{
    using namespace juce;
    const auto number = [] (const char* id, const char* name, NormalisableRange<float> range, float initial, const char* unit, int decimals)
    {
        return std::make_unique<AudioParameterFloat> (ParameterID { id, 1 }, name, range, initial, AudioParameterFloatAttributes()
            .withLabel (unit)
            .withStringFromValueFunction ([decimals] (float v, int) { return String (v, decimals); }));
    };
    AudioProcessorValueTreeState::ParameterLayout layout;
    // Changing the preset needs a new Process pass, so automating it would do nothing useful.
    layout.add (std::make_unique<AudioParameterChoice> (ParameterID { ids::preset, 1 }, "Preset", presetNames(), 0,
                                                        AudioParameterChoiceAttributes().withAutomatable (false)),
                number (ids::transpose, "Transpose",   { -12.0f, 12.0f, 1.0f },     0.0f, "st", 0),
                number (ids::tone,      "Tone",        { -100.0f, 100.0f, 1.0f },   0.0f, "%", 0),
                number (ids::mix,       "Dry/Wet Mix", { 0.0f, 100.0f, 0.1f },    100.0f, "%", 0),
                number (ids::gain,      "Output Gain", { -24.0f, 12.0f, 0.1f },     0.0f, "dB", 1),
                std::make_unique<AudioParameterBool> (ParameterID { ids::doubler, 1 }, "Doubler", false));
    return layout;
}
} // namespace

VoxMorphProcessor::VoxMorphProcessor()
    : VoxMorphProcessor (juce::PluginHostType::getPluginLoadedAs() != wrapperType_Standalone) {}

VoxMorphProcessor::VoxMorphProcessor (bool hostDrivesTransport)
    : AudioProcessor (BusesProperties().withInput ("Input", juce::AudioChannelSet::stereo())
                                       .withOutput ("Output", juce::AudioChannelSet::stereo())),
      Thread ("VoxMorph worker"),
      apvts (*this, nullptr, "PARAMETERS", makeParameters()),
      hostDriven (hostDrivesTransport),
      presetValue (apvts.getRawParameterValue (ids::preset)),
      transposeValue (apvts.getRawParameterValue (ids::transpose)),
      toneValue (apvts.getRawParameterValue (ids::tone)),
      mixValue (apvts.getRawParameterValue (ids::mix)),
      gainValue (apvts.getRawParameterValue (ids::gain)),
      doublerValue (apvts.getRawParameterValue (ids::doubler))
{
    startThread (Priority::low);
}

VoxMorphProcessor::~VoxMorphProcessor()
{
    cancelRequested = true;
    signalThreadShouldExit();
    notify();
    stopThread (-1); // never kill a thread that may be inside CUDA; it stops at the next chunk
    saveRequestedTakes();
}

//==============================================================================
// Message-thread API
void VoxMorphProcessor::startCapture()
{
    if (getState() == State::Recording || getState() == State::Processing)
        return;
    previewing = false;
    post ([this] { beginCapture(); });
}

void VoxMorphProcessor::stopCapture()
{
    post ([this] { if (getState() == State::Recording) finishCapture(); });
}

void VoxMorphProcessor::startProcessing()
{
    if (takes.get() == nullptr)
        return;
    auto expected = State::Idle;
    if (! state.compare_exchange_strong (expected, State::Processing))
    {
        expected = State::Ready;
        if (! state.compare_exchange_strong (expected, State::Processing))
            return;
    }
    progress = 0.0f;
    cancelRequested = false;
    post ([this] { processTake(); });
}

void VoxMorphProcessor::cancelProcessing() { cancelRequested = true; }

void VoxMorphProcessor::clear()
{
    cancelRequested = true;
    previewing = false;
    post ([this]
    {
        if (getState() == State::Recording)
            finishCapture();
        publish (nullptr);
        settle();
        setMessage ({});
    });
}

void VoxMorphProcessor::setPreview (bool shouldPlay) { previewing = shouldPlay; }
void VoxMorphProcessor::seekPreview (double seconds) { previewSeek = juce::jmax (0.0, seconds); }

void VoxMorphProcessor::setModelForSlot (int slot, const juce::File& file)
{
    if (! juce::isPositiveAndBelow (slot, kNumPresets))
        return;
    {
        const juce::ScopedLock sl (infoLock);
        modelPaths[slot] = file;
    }
    post ([this, slot] { if (slot == getPreset()) syncModel (slot); });
}

juce::File VoxMorphProcessor::getModelForSlot (int slot) const
{
    const juce::ScopedLock sl (infoLock);
    return juce::isPositiveAndBelow (slot, kNumPresets) ? modelPaths[slot] : juce::File();
}

void VoxMorphProcessor::probeHardware() { post ([this] { engine.probeHardware(); }); }

void VoxMorphProcessor::loadSelectedModel() { post ([this] { syncModel (getPreset()); }); }

juce::String VoxMorphProcessor::getMessage() const
{
    const juce::ScopedLock sl (infoLock);
    return message;
}

void VoxMorphProcessor::setMessage (const juce::String& text)
{
    const juce::ScopedLock sl (infoLock);
    message = text;
}

double VoxMorphProcessor::getLiveCapture (std::vector<Take::PeakPair>& peaks) const
{
    const juce::ScopedLock sl (liveLock);
    peaks = livePeaks;
    return liveSeconds;
}

//==============================================================================
// Worker thread
void VoxMorphProcessor::post (std::function<void()> job)
{
    {
        const juce::ScopedLock sl (jobLock);
        jobs.push_back (std::move (job));
    }
    notify();
}

void VoxMorphProcessor::run()
{
    while (! threadShouldExit())
    {
        std::function<void()> job;
        {
            const juce::ScopedLock sl (jobLock);
            if (! jobs.empty())
            {
                job = std::move (jobs.front());
                jobs.pop_front();
            }
        }
        if (job != nullptr)
        {
            job();
            saveRequestedTakes();
            continue;
        }
        if (getState() == State::Recording)
        {
            drainCapture();
            const auto limit = (size_t) (kMaxTakeSeconds * captureRate.load());
            if (captureEnded.load() || captured.size() >= limit)
                finishCapture();
            else
                wait (5); // polling: the audio thread must not signal, because that takes a lock
        }
        else
        {
            wait (-1);
        }
    }
}

void VoxMorphProcessor::beginCapture()
{
    if (getState() == State::Recording || getState() == State::Processing)
        return;
    // The state is not Recording and finishCapture() waited for the audio thread to leave capture(),
    // so nobody else touches the FIFO or the capture fields here.
    fifo.reset();
    captured.clear();
    captureRunning = false;
    captureEnded = false;
    captureOverrun = false;
    {
        const juce::ScopedLock sl (liveLock);
        livePeaks.clear();
        livePeakSource = 0;
        liveSeconds = 0.0;
    }
    setMessage ({});
    state = State::Recording;
}

void VoxMorphProcessor::drainCapture()
{
    const int ready = fifo.getNumReady();
    if (ready > 0)
    {
        const auto scope = fifo.read (ready);
        captured.insert (captured.end(), fifoData.begin() + scope.startIndex1, fifoData.begin() + scope.startIndex1 + scope.blockSize1);
        captured.insert (captured.end(), fifoData.begin() + scope.startIndex2, fifoData.begin() + scope.startIndex2 + scope.blockSize2);
    }
    constexpr size_t samplesPerPeak = 1024;
    const juce::ScopedLock sl (liveLock);
    for (; livePeakSource + samplesPerPeak <= captured.size(); livePeakSource += samplesPerPeak)
    {
        const auto r = juce::FloatVectorOperations::findMinAndMax (captured.data() + livePeakSource, samplesPerPeak);
        livePeaks.push_back ({ r.getStart(), r.getEnd() });
    }
    liveSeconds = (double) captured.size() / captureRate.load();
}

void VoxMorphProcessor::finishCapture()
{
    settle();
    while (audioInCapture.load()) // a block that saw Recording may still be writing
        sleep (1);
    drainCapture();

    const bool overrun = captureOverrun.load();
    if (captured.empty())
    {
        setMessage ("Nothing was captured");
        return;
    }
    auto take = std::make_shared<Take>();
    take->sampleRate = captureRate.load();
    take->startSample = captureStart.load();
    take->dry = std::exchange (captured, {});
    take->dryPeaks = Take::makePeaks (take->dry);
    publish (take);
    settle();
    if (overrun)
        setMessage ("Capture stopped early: the host rendered faster than it could be stored");
    else if (take->lengthSeconds() >= kMaxTakeSeconds)
        setMessage ("Capture stopped at the " + juce::String (kMaxTakeSeconds / 60) + " minute limit");
}

void VoxMorphProcessor::syncModel (int preset)
{
    const auto file = getModelForSlot (preset);
    if (file == juce::File())
        engine.unloadModel();
    else
        engine.loadModel (file);
}

void VoxMorphProcessor::processTake()
{
    const auto source = takes.get();
    if (source == nullptr)
    {
        settle();
        return;
    }
    state = State::Processing; // a capture finishing at the same moment may have reset it
    setMessage ({});
    const int preset = getPreset();
    syncModel (preset);

    std::vector<float> wet;
    juce::String backend;
    const auto outcome = engine.runInference (source->dry, source->sampleRate, preset, wet, backend, [this] (float p)
    {
        progress = p;
        return ! cancelRequested.load() && ! threadShouldExit();
    });

    if (outcome == InferenceEngine::Outcome::ok)
    {
        auto result = std::make_shared<Take> (*source);
        result->id = juce::Uuid().toDashedString();
        result->wet = std::move (wet);
        result->wetPeaks = Take::makePeaks (result->wet);
        result->wetPreset = preset;
        result->wetBackend = backend;
        publish (result);
        progress = 1.0f;
    }
    else
    {
        setMessage (outcome == InferenceEngine::Outcome::cancelled ? juce::String ("Processing cancelled") : engine.getStatus().error);
    }
    settle();
}

void VoxMorphProcessor::settle()
{
    const auto take = takes.get();
    state = take != nullptr && take->hasWet() ? State::Ready : State::Idle;
}

void VoxMorphProcessor::publish (Take::Ptr take)
{
    {
        const juce::ScopedLock sl (infoLock);
        savedRef = {};
        if (take != nullptr)
            savedRef = { take->id, take->wetBackend, take->startSample, take->wetPreset };
    }
    takes.publish (std::move (take));
}

void VoxMorphProcessor::saveRequestedTakes()
{
    std::vector<Take::Ptr> pending;
    {
        const juce::ScopedLock sl (infoLock);
        pending.swap (takesToSave);
    }
    for (const auto& take : pending)
        if (! take->save())
            setMessage ("Could not save the take to " + Take::directory().getFullPathName());
}

void VoxMorphProcessor::restoreTake (const juce::String& id, int64_t start, int preset, const juce::String& backend)
{
    if (getState() == State::Recording)
        finishCapture();
    if (id.isEmpty())
    {
        publish (nullptr);
    }
    else if (const auto current = takes.get(); current == nullptr || current->id != id)
    {
        if (auto take = Take::load (id, kMaxTakeSeconds * 400000))
        {
            take->startSample = start;
            take->wetPreset = preset;
            take->wetBackend = backend;
            publish (std::move (take));
        }
        else
        {
            takes.publish (nullptr); // savedRef stays, so saving again does not lose the reference
            setMessage ("The take saved with this project is missing: " + Take::fileFor (id).getFullPathName());
        }
    }
    settle();
}

//==============================================================================
// Project state
void VoxMorphProcessor::getStateInformation (juce::MemoryBlock& destination)
{
    auto tree = apvts.copyState();
    const auto take = takes.get();
    {
        const juce::ScopedLock sl (infoLock);
        juce::ValueTree session ("SESSION");
        for (int i = 0; i < kNumPresets; ++i)
            session.setProperty ("model" + juce::String (i), modelPaths[i].getFullPathName(), nullptr);
        session.setProperty ("take", savedRef.id, nullptr);
        session.setProperty ("start", (juce::int64) savedRef.start, nullptr);
        session.setProperty ("wetPreset", savedRef.preset, nullptr);
        session.setProperty ("wetBackend", savedRef.backend, nullptr);
        tree.removeChild (tree.getChildWithName ("SESSION"), nullptr);
        tree.appendChild (session, nullptr);
        if (take != nullptr && take->id == savedRef.id)
            takesToSave.push_back (take); // the worker writes the audio file
    }
    post ([] {});

    juce::MemoryOutputStream stream (destination, false);
    tree.writeToStream (stream);
}

void VoxMorphProcessor::setStateInformation (const void* data, int size)
{
    auto tree = juce::ValueTree::readFromData (data, (size_t) juce::jmax (0, size));
    if (! tree.hasType (apvts.state.getType()))
        return;

    const auto session = tree.getChildWithName ("SESSION").createCopy();
    tree.removeChild (tree.getChildWithName ("SESSION"), nullptr);
    apvts.replaceState (tree);

    const auto id = session["take"].toString(), backend = session["wetBackend"].toString();
    const auto start = (int64_t) (juce::int64) session["start"];
    const int preset = session.getProperty ("wetPreset", -1);
    {
        const juce::ScopedLock sl (infoLock);
        for (int i = 0; i < kNumPresets; ++i)
        {
            const auto path = session["model" + juce::String (i)].toString();
            modelPaths[i] = juce::File::isAbsolutePath (path) ? juce::File (path) : juce::File();
        }
        savedRef = { id, backend, start, preset };
    }
    cancelRequested = true;
    // Models load when an editor opens or on Process, so opening a large project stays quick.
    post ([this, id, start, preset, backend] { restoreTake (id, start, preset, backend); });
}

//==============================================================================
// Audio thread. No locks, allocations, file access or GPU calls below this line (prepareToPlay aside).
void VoxMorphProcessor::prepareToPlay (double sampleRate, int)
{
    if (sampleRate != hostRate.load() && getState() == State::Recording)
        stopCapture(); // the take would mix two rates
    hostRate = sampleRate;

    shifter.prepare (sampleRate);
    tilt.prepare (sampleRate);
    doublerFx.prepare (sampleRate);
    for (auto* s : { &mixSmooth, &gainSmooth, &lowSmooth, &highSmooth, &doublerSmooth })
        s->reset (sampleRate, 0.02);
    mixSmooth.setCurrentAndTargetValue (mixValue->load() * 0.01f);
    gainSmooth.setCurrentAndTargetValue (juce::Decibels::decibelsToGain (gainValue->load()));
    const float tiltDb = toneValue->load() * 0.09f;
    lowSmooth.setCurrentAndTargetValue (juce::Decibels::decibelsToGain (-tiltDb));
    highSmooth.setCurrentAndTargetValue (juce::Decibels::decibelsToGain (tiltDb));
    doublerSmooth.setCurrentAndTargetValue (doublerValue->load() > 0.5f ? 1.0f : 0.0f);
    regionStep = (float) (1.0 / (0.003 * sampleRate));
    regionGain = 0.0f;
    lastTake = nullptr;
}

bool VoxMorphProcessor::isBusesLayoutSupported (const BusesLayout& layout) const
{
    const auto in = layout.getMainInputChannelSet(), out = layout.getMainOutputChannelSet();
    const auto mono = juce::AudioChannelSet::mono(), stereo = juce::AudioChannelSet::stereo();
    return (in == mono && (out == mono || out == stereo)) || (in == stereo && out == stereo);
}

VoxMorphProcessor::Transport VoxMorphProcessor::readTransport() const noexcept
{
    Transport t;
    if (! hostDriven)
        return t;
    if (const auto* head = getPlayHead())
        if (const auto info = head->getPosition())
        {
            if (const auto samples = info->getTimeInSamples())
                t.time = (double) *samples;
            else if (const auto seconds = info->getTimeInSeconds())
                t.time = std::round (*seconds * hostRate.load());
            else
                return t;
            t.playing = info->getIsPlaying();
        }
    return t;
}

void VoxMorphProcessor::processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&)
{
    const juce::ScopedNoDenormals noDenormals;
    const int inputs = getMainBusNumInputChannels(), outputs = getMainBusNumOutputChannels(), n = buffer.getNumSamples();
    if (n == 0 || inputs == 0 || outputs == 0)
        return;

    const auto transport = readTransport();
    for (int ch = 0; ch < inputs; ++ch)
        inputMeter.push (buffer.getMagnitude (ch, 0, n));
    capture (buffer, inputs, transport);
    for (int ch = inputs; ch < outputs; ++ch) // mono in, stereo out
        buffer.copyFrom (ch, 0, buffer, 0, 0, n);
    render (buffer, inputs, outputs, transport);
    for (int ch = 0; ch < 2; ++ch)
        outputMeter[ch].push (buffer.getMagnitude (juce::jmin (ch, outputs - 1), 0, n));
}

void VoxMorphProcessor::capture (const juce::AudioBuffer<float>& buffer, int numInputs, const Transport& transport) noexcept
{
    audioInCapture = true; // seq_cst pair with `state`: finishCapture() waits for this to drop
    if (state.load() == State::Recording && ! captureEnded.load())
    {
        const int n = buffer.getNumSamples();
        const bool running = captureRunning.load();
        // Hosts: record while the transport rolls. A stop, loop wrap or jump ends the take, because a
        // take is one continuous stretch of the timeline.
        const bool continuous = ! hostDriven || (transport.playing && std::abs (transport.time - captureExpectedTime) < 2.0);

        if (running && ! continuous)
        {
            captureEnded = true;
        }
        else if (running || ! hostDriven || transport.playing)
        {
            if (! running)
            {
                captureStart = hostDriven ? (int64_t) transport.time : 0;
                captureRate = hostRate.load();
                captureExpectedTime = transport.time;
                captureRunning = true;
            }
            captureExpectedTime += n;

            if (fifo.getFreeSpace() < n)
            {
                captureOverrun = true;
                captureEnded = true;
            }
            else
            {
                const auto scope = fifo.write (n);
                const float* left = buffer.getReadPointer (0);
                const float* right = buffer.getReadPointer (numInputs > 1 ? 1 : 0);
                int source = 0;
                scope.forEach ([&] (int index) { fifoData[(size_t) index] = 0.5f * (left[source] + right[source]); ++source; });
            }
        }
    }
    audioInCapture = false;
}

void VoxMorphProcessor::render (juce::AudioBuffer<float>& buffer, int numInputs, int numOutputs, const Transport& transport) noexcept
{
    juce::ignoreUnused (numInputs);
    const TakeExchange::Reader reader (takes);
    const Take* take = reader.get();
    const auto currentState = state.load();
    const bool playable = take != nullptr && take->hasWet() && (currentState == State::Ready || currentState == State::Processing);
    const int length = take != nullptr ? (int) take->dry.size() : 0;

    if (take != lastTake)
    {
        lastTake = take;
        regionGain = 0.0f;
        previewPosition = 0.0;
    }

    // Where are we inside the take, in take samples?
    const double increment = take != nullptr ? take->sampleRate / hostRate.load() : 1.0;
    const double seek = previewSeek.exchange (-1.0);
    if (seek >= 0.0 && take != nullptr)
        previewPosition = seek * take->sampleRate;

    const bool preview = previewing.load() && ! transport.playing && playable;
    const bool moving = playable && (transport.playing || preview);
    if (moving)
    {
        const double target = transport.playing ? transport.time * increment - (double) take->startSample : previewPosition;
        if (std::abs (target - position) > 0.5 * increment || regionGain == 0.0f)
        {
            position = target; // start, locate or loop wrap: restart the voices and fade in
            regionGain = 0.0f;
            shifter.reset();
            tilt.reset();
            doublerFx.reset();
        }
        else
        {
            position = target; // absorbs rounding, so error never accumulates
        }
    }

    const double pitch = std::pow (2.0, (double) transposeValue->load() / 12.0);
    const float tiltDb = toneValue->load() * 0.09f;
    mixSmooth.setTargetValue (mixValue->load() * 0.01f);
    gainSmooth.setTargetValue (juce::Decibels::decibelsToGain (gainValue->load()));
    lowSmooth.setTargetValue (juce::Decibels::decibelsToGain (-tiltDb));
    highSmooth.setTargetValue (juce::Decibels::decibelsToGain (tiltDb));
    doublerSmooth.setTargetValue (doublerValue->load() > 0.5f && numOutputs > 1 ? 1.0f : 0.0f);

    float* left = buffer.getWritePointer (0);
    float* right = numOutputs > 1 ? buffer.getWritePointer (1) : nullptr;

    for (int i = 0; i < buffer.getNumSamples(); ++i)
    {
        const float mix = mixSmooth.getNextValue(), gain = gainSmooth.getNextValue();
        const float low = lowSmooth.getNextValue(), high = highSmooth.getNextValue(), width = doublerSmooth.getNextValue();

        // Outside the take the live input passes through; inside, the take replaces it (3 ms fade).
        const bool inside = moving && position >= 0.0 && position < (double) length;
        regionGain = juce::jlimit (0.0f, 1.0f, regionGain + (inside ? regionStep : -regionStep));

        if (regionGain > 0.0f && playable)
        {
            const float dry = readInterpolated (take->dry.data(), length, position);
            const float wet = tilt.process (shifter.next (take->wet.data(), length, position, increment, pitch), low, high);
            float wetL = wet, wetR = wet;
            doublerFx.process (wet, width, wetL, wetR);
            left[i] += regionGain * (dry + mix * (wetL - dry) - left[i]);
            if (right != nullptr)
                right[i] += regionGain * (dry + mix * (wetR - dry) - right[i]);
        }
        position += increment;
        left[i] *= gain;
        if (right != nullptr)
            right[i] *= gain;
    }

    if (preview)
    {
        previewPosition = position;
        if (position >= (double) length)
        {
            previewPosition = 0.0;
            previewing = false;
        }
    }
    const double shown = moving ? position : previewPosition;
    playheadSeconds = take != nullptr && shown >= 0.0 && shown < (double) length ? shown / take->sampleRate : -1.0;
}

juce::AudioProcessorEditor* VoxMorphProcessor::createEditor() { return new VoxMorphEditor (*this); }
} // namespace voxmorph

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter() { return new voxmorph::VoxMorphProcessor(); }
