// HarmonyForge — VST3 audio processor implementation.
#include "Processor.h"

#include "Ids.h"
#include "StateIO.h"

#include "pluginterfaces/base/ustring.h"
#include "pluginterfaces/vst/ivstevents.h"
#include "pluginterfaces/vst/ivstparameterchanges.h"
#include "pluginterfaces/vst/ivstprocesscontext.h"

#include <chrono>
#include <cstring>
#include <thread>

using namespace Steinberg;
using namespace Steinberg::Vst;

namespace hf {

Processor::Processor () : engine (std::make_unique<HarmonyEngine> ())
{
    setControllerClass (kControllerUID);
    // build the static tables now so nothing is lazily allocated on the audio thread
    (void) paramTable ();
    (void) findParam (0);
    (void) factoryPresets ();
    (void) factorySnapshot (0);
    publishAll (engine->getParams ());
    publishedSeed.store (engine->getSeed ());
    processSetup.sampleRate = 48000.0;
    processSetup.maxSamplesPerBlock = 1024;
    dataExchange = std::make_unique<DataExchangeHandler> (
        this, [] (DataExchangeHandler::Config& cfg, const ProcessSetup&) {
            cfg.blockSize = uint32 (sizeof (DisplayData));
            cfg.numBlocks = 8;
            cfg.alignment = 32;
            cfg.userContextID = 0;
            return true;
        });
}

Processor::~Processor () = default;

tresult PLUGIN_API Processor::initialize (FUnknown* context)
{
    tresult result = AudioEffect::initialize (context);
    if (result != kResultOk)
        return result;
    addAudioInput (STR16 ("Vocal In"), SpeakerArr::kStereo);
    addAudioOutput (STR16 ("Mix Out"), SpeakerArr::kStereo);
    addEventInput (STR16 ("MIDI In"), 16);
    return kResultOk;
}

tresult PLUGIN_API Processor::terminate () { return AudioEffect::terminate (); }

tresult PLUGIN_API Processor::setBusArrangements (SpeakerArrangement* inputs, int32 numIns,
                                                  SpeakerArrangement* outputs, int32 numOuts)
{
    if (numIns != 1 || numOuts != 1)
        return kResultFalse;
    auto ok = [] (SpeakerArrangement a) { return a == SpeakerArr::kMono || a == SpeakerArr::kStereo; };
    if (!ok (inputs[0]) || !ok (outputs[0]))
        return kResultFalse;
    return AudioEffect::setBusArrangements (inputs, numIns, outputs, numOuts);
}

tresult PLUGIN_API Processor::canProcessSampleSize (int32 symbolicSampleSize)
{
    return (symbolicSampleSize == kSample32 || symbolicSampleSize == kSample64) ? kResultTrue : kResultFalse;
}

tresult PLUGIN_API Processor::setupProcessing (ProcessSetup& setup)
{
    sampleRate = setup.sampleRate > 0 ? setup.sampleRate : 48000.0;
    // allocation happens here, never in process()
    engine->prepare (sampleRate, setup.maxSamplesPerBlock);
    prepared = true;
    return AudioEffect::setupProcessing (setup);
}

tresult PLUGIN_API Processor::setActive (TBool state)
{
    if (state)
    {
        if (!prepared)
        {
            engine->prepare (sampleRate, processSetup.maxSamplesPerBlock);
            prepared = true;
        }
        applyPendingState ();
        Quality q = Quality (pendingQuality.load ());
        engine->setParam (kQuality, double (int (q)));
        engine->applyQuality (q);
        engine->reset ();
        dataExchange->onActivate (processSetup);
        samplesSinceDisplay = 0;
        wasPlaying = false;
        active.store (true);
    }
    else
    {
        active.store (false);
        dataExchange->onDeactivate ();
    }
    return AudioEffect::setActive (state);
}

uint32 PLUGIN_API Processor::getLatencySamples ()
{
    return uint32 (latencyFor (Quality (pendingQuality.load ()), sampleRate));
}

uint32 PLUGIN_API Processor::getTailSamples ()
{
    // longest reverb decay + longest voice delay
    return uint32 (sampleRate * 4.3);
}

void Processor::handleParameterChanges (IParameterChanges* changes)
{
    if (!changes)
        return;
    const int32 count = changes->getParameterCount ();
    for (int32 i = 0; i < count; ++i)
    {
        IParamValueQueue* q = changes->getParameterData (i);
        if (!q || q->getPointCount () <= 0)
            continue;
        int32 offset = 0;
        ParamValue value = 0.0;
        if (q->getPoint (q->getPointCount () - 1, offset, value) != kResultOk)
            continue;
        const ParamID id = q->getParameterId ();
        const ParamDef* def = findParam (id);
        if (!def)
            continue;
        const double plain = def->toPlain (value);
        if (id == kProgram)
        {
            // only a real program change loads a preset (hosts may re-send the current value)
            const int program = int (plain);
            if (program == lastProgram)
                continue;
            lastProgram = program;
            ParamSnapshot s = factorySnapshot (size_t (program), &engine->getParams ());
            engine->setAll (s);
            publishAll (s);
            continue;
        }
        engine->setParam (id, plain);
        publish (id, engine->getParams ().get (id));
        if (id == kQuality)
            pendingQuality.store (int (plain));
    }
}

void Processor::handleEvents (IEventList* events)
{
    if (!events)
        return;
    const int32 count = events->getEventCount ();
    for (int32 i = 0; i < count; ++i)
    {
        Event e {};
        if (events->getEvent (i, e) != kResultOk)
            continue;
        switch (e.type)
        {
            case Event::kNoteOnEvent:
                if (e.noteOn.velocity > 0.0f)
                    engine->noteOn (e.noteOn.channel, e.noteOn.pitch, int (e.noteOn.velocity * 127.0f + 0.5f));
                else
                    engine->noteOff (e.noteOn.channel, e.noteOn.pitch);
                break;
            case Event::kNoteOffEvent: engine->noteOff (e.noteOff.channel, e.noteOff.pitch); break;
            default: break;
        }
    }
}

void Processor::publishAll (const ParamSnapshot& s)
{
    for (const auto& d : paramTable ())
        publish (d.id, s.get (d.id));
}

void Processor::applyPendingState ()
{
    int expected = 1;
    if (!stateFlag.compare_exchange_strong (expected, 2, std::memory_order_acq_rel))
        return;
    const ParamSnapshot s = stateIn; // fixed-size copy, no allocation
    const uint32_t seed = stateInSeed;
    stateFlag.store (0, std::memory_order_release);
    engine->setSeed (seed);
    engine->setAll (s);
}

tresult PLUGIN_API Processor::process (ProcessData& data)
{
    applyPendingState ();
    handleParameterChanges (data.inputParameterChanges);
    handleEvents (data.inputEvents);

    if (data.processContext)
    {
        const bool playing = (data.processContext->state & ProcessContext::kPlaying) != 0;
        if (playing && !wasPlaying)
            engine->transportStarted ();
        wasPlaying = playing;
    }

    if (data.numSamples <= 0 || data.numInputs == 0 || data.numOutputs == 0)
        return kResultOk;

    AudioBusBuffers& in = data.inputs[0];
    AudioBusBuffers& out = data.outputs[0];
    const auto t0 = std::chrono::steady_clock::now ();

    if (data.symbolicSampleSize == kSample64)
        engine->process<double> (in.channelBuffers64, in.numChannels, out.channelBuffers64, out.numChannels,
                                 data.numSamples);
    else
        engine->process<float> (in.channelBuffers32, in.numChannels, out.channelBuffers32, out.numChannels,
                                data.numSamples);
    out.silenceFlags = 0;

    const double elapsed = std::chrono::duration<double> (std::chrono::steady_clock::now () - t0).count ();
    const double budget = double (data.numSamples) / sampleRate;
    cpuLoad += 0.1f * (float (elapsed / budget) - cpuLoad);

    sendDisplay (data.numSamples);
    return kResultOk;
}

void Processor::sendDisplay (int numSamples)
{
    samplesSinceDisplay += numSamples;
    if (samplesSinceDisplay < int (sampleRate * 0.03))
        return;
    samplesSinceDisplay = 0;
    auto block = dataExchange->getCurrentOrNewBlock ();
    if (block.blockID == InvalidDataExchangeBlockID || block.size < sizeof (DisplayData))
        return;
    DisplayData d;
    engine->takeDisplay (d);
    d.cpuLoad = cpuLoad;
    std::memcpy (block.data, &d, sizeof (DisplayData));
    dataExchange->sendCurrentBlock ();
}

tresult PLUGIN_API Processor::setState (IBStream* state)
{
    // runs on the UI thread: parse first, then hand over without touching the engine
    ParamSnapshot s;
    for (const auto& d : paramTable ())
        s.values[d.id] = published[d.id].load (std::memory_order_relaxed);
    uint32_t seed = publishedSeed.load ();
    if (!readState (state, s, seed))
        return kResultFalse;
    for (;;)
    {
        int expected = 0;
        if (stateFlag.compare_exchange_weak (expected, 3, std::memory_order_acq_rel))
            break;
        expected = 1; // replace a state the audio thread has not picked up yet
        if (stateFlag.compare_exchange_weak (expected, 3, std::memory_order_acq_rel))
            break;
        std::this_thread::yield (); // audio thread is copying (a few hundred ns)
    }
    stateIn = s;
    stateInSeed = seed;
    stateFlag.store (1, std::memory_order_release);
    publishAll (s);
    publishedSeed.store (seed);
    pendingQuality.store (int (s.get (kQuality)));
    if (!active.load ())
        applyPendingState (); // not processing: safe to apply right away
    return kResultOk;
}

tresult PLUGIN_API Processor::getState (IBStream* state)
{
    ParamSnapshot s;
    for (const auto& d : paramTable ())
        s.values[d.id] = published[d.id].load (std::memory_order_relaxed);
    return writeState (state, s, publishedSeed.load ()) ? kResultOk : kResultFalse;
}

tresult PLUGIN_API Processor::connect (IConnectionPoint* other)
{
    tresult r = AudioEffect::connect (other);
    if (r == kResultTrue)
        dataExchange->onConnect (other, getHostContext ());
    return r;
}

tresult PLUGIN_API Processor::disconnect (IConnectionPoint* other)
{
    dataExchange->onDisconnect (other);
    return AudioEffect::disconnect (other);
}

tresult PLUGIN_API Processor::notify (IMessage* message)
{
    if (!message)
        return kInvalidArgument;
    if (FIDStringsEqual (message->getMessageID (), kMsgQuality))
    {
        int64 v = 0;
        if (message->getAttributes () && message->getAttributes ()->getInt ("value", v) == kResultOk)
            pendingQuality.store (int (std::clamp<int64> (v, 0, 2)));
        return kResultOk;
    }
    return AudioEffect::notify (message);
}

} // namespace hf
