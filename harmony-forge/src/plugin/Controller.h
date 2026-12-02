// HarmonyForge — VST3 edit controller: parameters, program list, display data from the
// processor, and the editor-side session model (undo/redo, A/B, presets, copy/paste).
#pragma once

#include "../dsp/HarmonyEngine.h"
#include "public.sdk/source/vst/utility/dataexchange.h"
#include "public.sdk/source/vst/vsteditcontroller.h"

#include <deque>
#include <functional>
#include <memory>
#include <string>
#include <vector>

namespace hf {

// GUI-facing view of what the processor reports (written and read on the UI thread).
struct DisplayModel
{
    static constexpr int kHistory = 1200; // ~6 s of pitch points at 5 ms
    std::vector<DisplayPoint> history = std::vector<DisplayPoint> (kHistory);
    int writeIndex = 0;
    uint64_t totalPoints = 0;
    DisplayData latest {};
    bool hasData = false;

    void push (const DisplayData& d)
    {
        for (uint32_t i = 0; i < d.numPoints && i < uint32_t (DisplayData::kMaxPoints); ++i)
        {
            history[size_t (writeIndex)] = d.points[i];
            writeIndex = (writeIndex + 1) % kHistory;
            ++totalPoints;
        }
        latest = d;
        hasData = true;
    }
    // k-th most recent point (0 = newest)
    const DisplayPoint& recent (int k) const
    {
        return history[size_t (((writeIndex - 1 - k) % kHistory + kHistory) % kHistory)];
    }
};

class Controller : public Steinberg::Vst::EditControllerEx1, public Steinberg::Vst::IDataExchangeReceiver
{
public:
    Controller ();
    ~Controller () override;

    static Steinberg::FUnknown* createInstance (void*)
    {
        return static_cast<Steinberg::Vst::IEditController*> (new Controller ());
    }

    // EditController
    Steinberg::tresult PLUGIN_API initialize (Steinberg::FUnknown* context) override;
    Steinberg::tresult PLUGIN_API terminate () override;
    Steinberg::tresult PLUGIN_API setComponentState (Steinberg::IBStream* state) override;
    Steinberg::tresult PLUGIN_API setState (Steinberg::IBStream* state) override;
    Steinberg::tresult PLUGIN_API getState (Steinberg::IBStream* state) override;
    Steinberg::tresult PLUGIN_API setParamNormalized (Steinberg::Vst::ParamID tag,
                                                      Steinberg::Vst::ParamValue value) override;
    Steinberg::IPlugView* PLUGIN_API createView (Steinberg::FIDString name) override;
    Steinberg::tresult PLUGIN_API notify (Steinberg::Vst::IMessage* message) override;
    Steinberg::tresult beginEdit (Steinberg::Vst::ParamID tag) override;
    Steinberg::tresult endEdit (Steinberg::Vst::ParamID tag) override;

    // IDataExchangeReceiver
    void PLUGIN_API queueOpened (Steinberg::Vst::DataExchangeUserContextID, Steinberg::uint32,
                                 Steinberg::TBool& dispatchOnBackgroundThread) override;
    void PLUGIN_API queueClosed (Steinberg::Vst::DataExchangeUserContextID) override;
    void PLUGIN_API onDataExchangeBlocksReceived (Steinberg::Vst::DataExchangeUserContextID, Steinberg::uint32 numBlocks,
                                                  Steinberg::Vst::DataExchangeBlock* blocks,
                                                  Steinberg::TBool onBackgroundThread) override;

    OBJ_METHODS (Controller, EditControllerEx1)
    DEFINE_INTERFACES
        DEF_INTERFACE (IDataExchangeReceiver)
    END_DEFINE_INTERFACES (EditControllerEx1)
    REFCOUNT_METHODS (EditControllerEx1)

    // ---- session model used by the editor --------------------------------------------
    double getPlain (uint32_t id) const;
    // a complete user edit (begin/perform/end) in plain units, recorded for undo
    void editPlain (uint32_t id, double plain);
    void editNormalized (uint32_t id, double norm);
    ParamSnapshot snapshot () const;
    // applies a snapshot as host-visible edits (one undo step)
    void applySnapshot (const ParamSnapshot& s, bool recordUndo = true);

    bool canUndo () const { return !undoStack.empty (); }
    bool canRedo () const { return !redoStack.empty (); }
    void undo ();
    void redo ();

    // A/B compare: two complete settings slots, the active one is live
    int activeSlot () const { return abActive; }
    void selectSlot (int slot);
    void copyActiveToOther ();

    // presets
    const std::string& presetName () const { return currentPresetName; }
    bool presetModified () const { return snapshot () != presetBaseline; }
    void loadFactoryPreset (int index);
    std::vector<std::string> userPresetNames () const;
    bool saveUserPreset (const std::string& name, std::string* error = nullptr);
    bool loadUserPreset (const std::string& name);
    bool deleteUserPreset (const std::string& name);
    bool loadPresetFile (const std::string& path);
    std::string userPresetDirectory () const;
    std::string settingsToText () const;
    bool settingsFromText (const std::string& text, const std::string& fallbackName);

    // editor size (persisted in the controller state)
    double uiScale = 1.0;

    DisplayModel display;
    uint32_t presetSeed = 0x48466F72u;

private:
    void pushUndo (const ParamSnapshot& before);
    void setPresetName (const std::string& n, const ParamSnapshot& baseline);
    void notifyQuality (int quality);

    std::unique_ptr<Steinberg::Vst::DataExchangeReceiverHandler> dataExchange;
    std::deque<ParamSnapshot> undoStack, redoStack;
    ParamSnapshot gestureStart;
    int gestureDepth = 0;
    bool applying = false;
    int abActive = 0;
    ParamSnapshot abSlots[2];
    bool abValid[2] {false, false};
    std::string currentPresetName = "Init - Thirds Above & Below";
    ParamSnapshot presetBaseline;
    int lastQuality = int (Quality::Balanced);
};

} // namespace hf
