// HarmonyForge — plug-in editor (VSTGUI, built in code, resizable with a fixed aspect ratio).
#pragma once

#include "../plugin/Controller.h"
#include "Widgets.h"

#include "pluginterfaces/gui/iplugviewcontentscalesupport.h"
#include "public.sdk/source/vst/vstguieditor.h"

#include <map>
#include <vector>

namespace hf::gui {

class Editor : public Steinberg::Vst::VSTGUIEditor, public Steinberg::IPlugViewContentScaleSupport
{
public:
    static constexpr int kW = 1080, kH = 720;
    static constexpr double kMinZoom = 0.667, kMaxZoom = 1.5;

    explicit Editor (Controller* c);
    ~Editor () override;

    bool PLUGIN_API open (void* parent, const VSTGUI::PlatformType& platformType) override;
    void PLUGIN_API close () override;
    Steinberg::tresult PLUGIN_API canResize () override { return Steinberg::kResultTrue; }
    Steinberg::tresult PLUGIN_API onSize (Steinberg::ViewRect* newSize) override;
    Steinberg::tresult PLUGIN_API checkSizeConstraint (Steinberg::ViewRect* rect) override;
    Steinberg::tresult PLUGIN_API setContentScaleFactor (ScaleFactor factor) override;
    VSTGUI::CMessageResult notify (VSTGUI::CBaseObject* sender, const char* message) override;

    DEFINE_INTERFACES
        DEF_INTERFACE (Steinberg::IPlugViewContentScaleSupport)
    END_DEFINE_INTERFACES (VSTGUIEditor)
    REFCOUNT_METHODS (VSTGUIEditor)

    // ---- used by the widgets
    Controller* ctl () const { return controller; }
    void beginParam (uint32_t id);
    void setParam (uint32_t id, double norm);
    void endParam (uint32_t id);
    void editParam (uint32_t id, double norm); // begin + set + end
    void openTextEntry (ParamControl* c);
    void showParamMenu (uint32_t id, VSTGUI::CPoint framePos);
    bool loadPresetFile (const std::string& path);

    // developer tool support: builds the UI into a frame that is not attached to a window
    VSTGUI::CFrame* createDetachedFrame ();
    void refreshNow () { refresh (); }

private:
    void buildUI ();
    void buildTopBar ();
    void buildCentre ();
    void buildVoiceStrip (int v, VSTGUI::CRect area);
    void buildGlobalSection (VSTGUI::CRect area);
    void refresh ();
    void applyZoom ();
    void requestResize (double userZoom);
    void showPresetMenu ();
    void startPresetSave ();
    void stepPreset (int dir);
    void copySettings ();
    void pasteSettings ();
    void importPreset ();
    void exportPreset ();
    void setStatus (const std::string& s);
    template <typename T>
    T* add (T* view, uint32_t paramId = 0xFFFFFFFFu);

    Controller* controller;
    double contentScale = 1.0;
    double userZoom = 1.0;
    uint32_t editingParam = 0xFFFFFFFFu;

    std::multimap<uint32_t, VSTGUI::CControl*> paramViews;
    PitchDisplay* pitchView = nullptr;
    Label* presetLabel = nullptr;
    Label* keyLabel = nullptr;
    Label* usingLabel = nullptr;
    Label* statusLabel = nullptr;
    Label* perfLabel = nullptr;
    ActionButton* undoBtn = nullptr;
    ActionButton* redoBtn = nullptr;
    ActionButton* aBtn = nullptr;
    ActionButton* bBtn = nullptr;
    struct VoiceViews
    {
        Choice* semis = nullptr;
        Choice* degree = nullptr;
        Label* chordLabel = nullptr;
        Fader* level = nullptr;
        Label* voicedDot = nullptr;
    };
    VoiceViews voiceViews[kNumVoices];
    Fader* dryFader = nullptr;
    Fader* wetFader = nullptr;
    Fader* masterFader = nullptr;
    VSTGUI::CTextEdit* textEntry = nullptr;
    uint32_t textEntryParam = 0;
    VSTGUI::SharedPointer<PresetDropTarget> dropTarget;
    int statusTicks = 0;
};

} // namespace hf::gui

namespace hf {
using Editor = gui::Editor;
}
