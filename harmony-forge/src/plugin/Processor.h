// HarmonyForge — VST3 audio processor.
#pragma once

#include "../dsp/HarmonyEngine.h"
#include "public.sdk/source/vst/utility/dataexchange.h"
#include "public.sdk/source/vst/vstaudioeffect.h"

#include <array>
#include <atomic>
#include <memory>

namespace hf {

class Processor : public Steinberg::Vst::AudioEffect
{
public:
    Processor ();
    ~Processor () override;

    static Steinberg::FUnknown* createInstance (void*)
    {
        return static_cast<Steinberg::Vst::IAudioProcessor*> (new Processor ());
    }

    Steinberg::tresult PLUGIN_API initialize (Steinberg::FUnknown* context) override;
    Steinberg::tresult PLUGIN_API terminate () override;
    Steinberg::tresult PLUGIN_API setBusArrangements (Steinberg::Vst::SpeakerArrangement* inputs,
                                                      Steinberg::int32 numIns,
                                                      Steinberg::Vst::SpeakerArrangement* outputs,
                                                      Steinberg::int32 numOuts) override;
    Steinberg::tresult PLUGIN_API canProcessSampleSize (Steinberg::int32 symbolicSampleSize) override;
    Steinberg::tresult PLUGIN_API setupProcessing (Steinberg::Vst::ProcessSetup& setup) override;
    Steinberg::tresult PLUGIN_API setActive (Steinberg::TBool state) override;
    Steinberg::tresult PLUGIN_API process (Steinberg::Vst::ProcessData& data) override;
    Steinberg::uint32 PLUGIN_API getLatencySamples () override;
    Steinberg::uint32 PLUGIN_API getTailSamples () override;
    Steinberg::tresult PLUGIN_API setState (Steinberg::IBStream* state) override;
    Steinberg::tresult PLUGIN_API getState (Steinberg::IBStream* state) override;
    Steinberg::tresult PLUGIN_API connect (Steinberg::Vst::IConnectionPoint* other) override;
    Steinberg::tresult PLUGIN_API disconnect (Steinberg::Vst::IConnectionPoint* other) override;
    Steinberg::tresult PLUGIN_API notify (Steinberg::Vst::IMessage* message) override;

    // test access
    HarmonyEngine& getEngine () { return *engine; }

private:
    void handleParameterChanges (Steinberg::Vst::IParameterChanges* changes);
    void applyPendingState (); // audio thread (or while inactive)
    void publish (uint32_t id, double plain) { published[id].store (plain, std::memory_order_relaxed); }
    void publishAll (const ParamSnapshot& s);
    void handleEvents (Steinberg::Vst::IEventList* events);
    void sendDisplay (int numSamples);

    std::unique_ptr<HarmonyEngine> engine;
    std::unique_ptr<Steinberg::Vst::DataExchangeHandler> dataExchange;
    std::atomic<int> pendingQuality {int (Quality::Balanced)};
    bool wasPlaying = false;
    double sampleRate = 48000.0;
    float cpuLoad = 0.0f;
    int samplesSinceDisplay = 0;
    bool prepared = false;

    // ---- thread-safe state exchange (setState/getState run on the UI thread) ---------------
    // getState reads `published`, which the audio thread updates whenever it applies a change.
    std::array<std::atomic<double>, ParamSnapshot::kSize> published {};
    std::atomic<uint32_t> publishedSeed {0};
    // setState hands a parsed snapshot to the audio thread: 0 = empty, 1 = ready,
    // 2 = audio thread copying, 3 = UI thread writing. The audio side never waits.
    ParamSnapshot stateIn;
    uint32_t stateInSeed = 0;
    std::atomic<int> stateFlag {0};
    std::atomic<bool> active {false};
    int lastProgram = 0;
};

} // namespace hf
