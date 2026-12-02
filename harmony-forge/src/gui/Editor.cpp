// HarmonyForge — plug-in editor implementation.
#include "Editor.h"

#include "../plugin/Version.h"
#include "LinuxRunLoop.h"

#include "vstgui/lib/cdropsource.h"
#include "vstgui/lib/cfileselector.h"

#include <cstdio>

using namespace VSTGUI;
using namespace Steinberg;

namespace hf::gui {

namespace {
ViewRect rectFor (double zoom)
{
    return ViewRect (0, 0, int32 (std::lround (Editor::kW * zoom)), int32 (std::lround (Editor::kH * zoom)));
}
} // namespace

Editor::Editor (Controller* c) : VSTGUIEditor (c), controller (c)
{
    userZoom = std::clamp (c->uiScale, kMinZoom, kMaxZoom);
    ViewRect r = rectFor (userZoom);
    setRect (r);
    setIdleRate (33);
}

Editor::~Editor () = default;

template <typename T>
T* Editor::add (T* view, uint32_t paramId)
{
    frame->addView (view);
    if (paramId != 0xFFFFFFFFu)
        if (auto* ctl = dynamic_cast<CControl*> (static_cast<CView*> (view)))
            paramViews.emplace (paramId, ctl);
    return view;
}

bool PLUGIN_API Editor::open (void* parent, const PlatformType& platformType)
{
    if (frame)
        return false;
    frame = new CFrame (CRect (0, 0, kW, kH), this);
    frame->setBackgroundColor (Theme::bg);
    frame->enableTooltips (true, 700);
    buildUI ();
    dropTarget = makeOwned<PresetDropTarget> (this);
    frame->setDropTarget (dropTarget);
    bool opened = false;
#if defined(__linux__)
    {
        // VSTGUI on X11 runs on the host's run loop (IRunLoop is provided by the plug frame)
        VSTGUI::X11::FrameConfig config;
        config.runLoop = makeOwned<HostRunLoop> (plugFrame);
        opened = frame->open (parent, platformType, &config);
    }
#else
    opened = frame->open (parent, platformType);
#endif
    if (!opened)
    {
        frame->forget ();
        frame = nullptr;
        return false;
    }
    applyZoom ();
    refresh ();
    return true;
}

CFrame* Editor::createDetachedFrame ()
{
    if (frame)
        return frame;
    frame = new CFrame (CRect (0, 0, kW, kH), this);
    frame->setBackgroundColor (Theme::bg);
    buildUI ();
    refresh ();
    return frame;
}

void PLUGIN_API Editor::close ()
{
    paramViews.clear ();
    pitchView = nullptr;
    textEntry = nullptr;
    if (frame)
    {
        frame->setDropTarget (nullptr);
        frame->forget ();
        frame = nullptr;
    }
    dropTarget = nullptr;
}

// ---- sizing -------------------------------------------------------------------------------
void Editor::applyZoom ()
{
    if (frame)
        frame->setZoom (contentScale * userZoom);
}

tresult PLUGIN_API Editor::onSize (ViewRect* newSize)
{
    if (!newSize)
        return kInvalidArgument;
    const double w = double (newSize->getWidth ());
    userZoom = std::clamp (w / (kW * contentScale), kMinZoom, kMaxZoom);
    controller->uiScale = userZoom;
    applyZoom ();
    return EditorView::onSize (newSize);
}

tresult PLUGIN_API Editor::checkSizeConstraint (ViewRect* rect)
{
    if (!rect)
        return kInvalidArgument;
    const double minW = kW * kMinZoom * contentScale, maxW = kW * kMaxZoom * contentScale;
    double w = std::clamp (double (rect->getWidth ()), minW, maxW);
    // keep the aspect ratio; use whichever edge the user dragged further
    const double wFromH = double (rect->getHeight ()) * kW / kH;
    if (std::abs (wFromH - getRect ().getWidth ()) > std::abs (w - getRect ().getWidth ()))
        w = std::clamp (wFromH, minW, maxW);
    rect->right = rect->left + int32 (std::lround (w));
    rect->bottom = rect->top + int32 (std::lround (w * kH / kW));
    return kResultTrue;
}

tresult PLUGIN_API Editor::setContentScaleFactor (ScaleFactor factor)
{
    if (factor <= 0.0f || std::abs (factor - contentScale) < 1e-6)
        return kResultTrue;
    contentScale = factor;
    applyZoom ();
    requestResize (userZoom);
    return kResultTrue;
}

void Editor::requestResize (double z)
{
    userZoom = std::clamp (z, kMinZoom, kMaxZoom);
    controller->uiScale = userZoom;
    ViewRect r = rectFor (userZoom * contentScale);
    if (plugFrame)
        plugFrame->resizeView (this, &r);
    else
    {
        setRect (r);
        applyZoom ();
    }
}

// ---- parameter edits from widgets -----------------------------------------------------------
void Editor::beginParam (uint32_t id)
{
    editingParam = id;
    controller->beginEdit (id);
}

void Editor::setParam (uint32_t id, double norm)
{
    controller->setParamNormalized (id, norm);
    controller->performEdit (id, controller->getParamNormalized (id));
}

void Editor::endParam (uint32_t id)
{
    controller->endEdit (id);
    editingParam = 0xFFFFFFFFu;
}

void Editor::editParam (uint32_t id, double norm) { controller->editNormalized (id, norm); }

void Editor::openTextEntry (ParamControl* c)
{
    if (!frame || !c || !c->def ())
        return;
    if (textEntry)
    {
        frame->removeView (textEntry);
        textEntry = nullptr;
    }
    CRect r = c->getViewSize ();
    CRect er (r.left - 6, r.getCenter ().y - 11, r.right + 6, r.getCenter ().y + 11);
    if (er.getWidth () < 80)
        er.inset ((er.getWidth () - 80) / 2, 0);
    const uint32_t id = uint32_t (c->getTag ());
    const ParamDef* def = c->def ();
    auto* te = new CTextEdit (er, nullptr, -1, def->format (def->toPlain (controller->getParamNormalized (id))).c_str ());
    te->setFont (Theme::font (11.0));
    te->setFontColor (Theme::text);
    te->setBackColor (Theme::panel2);
    te->setFrameColor (Theme::accent);
    te->setHoriAlign (kCenterText);
    textEntry = te;
    textEntryParam = id;
    // commit on Enter / focus loss through a tiny listener
    struct Listener : public IControlListener
    {
        Editor* ed;
        void valueChanged (CControl* control) override
        {
            auto* edit = dynamic_cast<CTextEdit*> (control);
            if (!edit)
                return;
            const ParamDef* d = findParam (ed->textEntryParam);
            double plain = 0.0;
            if (d && d->parse (edit->getText ().getString (), plain))
                ed->editParam (ed->textEntryParam, d->toNormalized (plain));
            Editor* e = ed;
            CView* view = edit;
            if (e->frame)
                e->frame->doAfterEventProcessing ([e, view] () {
                    if (e->frame && e->textEntry == view)
                    {
                        e->frame->removeView (view);
                        e->textEntry = nullptr;
                    }
                });
        }
    };
    static Listener listener;
    listener.ed = this;
    te->setListener (&listener);
    frame->addView (te);
    te->takeFocus ();
}

void Editor::showParamMenu (uint32_t id, CPoint framePos)
{
    const ParamDef* d = findParam (id);
    if (!d || !frame)
        return;
    auto menu = makeOwned<COptionMenu> ();
    menu->addEntry (UTF8String ("Reset \"" + d->name + "\" to " + d->format (d->defValue, true)));
    menu->addEntry ("Enter Value...");
    menu->addSeparator ();
    menu->addEntry (UTF8String (d->name + ": " + d->format (controller->getPlain (id), true)), -1, CMenuItem::kDisabled);
    menu->popup (frame, framePos, [this, id, d] (COptionMenu* m) {
        const int idx = int (m->getLastResult ());
        if (idx == 0)
            editParam (id, d->defaultNormalized ());
        else if (idx == 1)
        {
            auto range = paramViews.equal_range (id);
            for (auto it = range.first; it != range.second; ++it)
                if (auto* pc = dynamic_cast<ParamControl*> (it->second))
                {
                    openTextEntry (pc);
                    break;
                }
        }
        refresh ();
    });
}

// ---- layout -------------------------------------------------------------------------------
void Editor::buildUI ()
{
    buildTopBar ();
    buildCentre ();
    for (int v = 0; v < kNumVoices; ++v)
        buildVoiceStrip (v, CRect (12 + v * 172, 312, 12 + v * 172 + 164, 708));
    buildGlobalSection (CRect (700, 312, 1068, 708));
}

void Editor::buildTopBar ()
{
    add (new Panel (CRect (0, 0, kW, 48)));
    add (new Label (CRect (16, 8, 170, 30), "HarmonyForge", 17.0, true, kLeftText, Theme::text));
    add (new Label (CRect (16, 28, 170, 44), std::string ("Vocal Harmonizer  v") + HF_VERSION_STR, 9.5, false, kLeftText,
                    Theme::dim));

    add (new ActionButton (CRect (176, 12, 200, 36), "<", [this] { stepPreset (-1); }));
    auto* presetBtn = add (new ActionButton (CRect (204, 12, 444, 36), "", [this] { showPresetMenu (); }));
    presetBtn->setTooltipText ("Presets: factory, user, save, import/export");
    presetLabel = add (new Label (CRect (212, 12, 440, 36), "", 11.5, true, kLeftText, Theme::text));
    add (new ActionButton (CRect (448, 12, 472, 36), ">", [this] { stepPreset (1); }));
    add (new ActionButton (CRect (478, 12, 526, 36), "Save", [this] { startPresetSave (); }))
        ->setTooltipText ("Save the current settings as a user preset");

    aBtn = add (new ActionButton (CRect (540, 12, 564, 36), "A", [this] { controller->selectSlot (0); refresh (); }));
    bBtn = add (new ActionButton (CRect (566, 12, 590, 36), "B", [this] { controller->selectSlot (1); refresh (); }));
    add (new ActionButton (CRect (592, 12, 636, 36), "Copy", [this] {
            controller->copyActiveToOther ();
            setStatus (controller->activeSlot () == 0 ? "A copied to B" : "B copied to A");
        }))->setTooltipText ("Copy the active A/B slot to the other slot");
    aBtn->setTooltipText ("A/B compare: slot A");
    bBtn->setTooltipText ("A/B compare: slot B");

    undoBtn = add (new ActionButton (CRect (648, 12, 692, 36), "Undo", [this] { controller->undo (); refresh (); }));
    redoBtn = add (new ActionButton (CRect (694, 12, 738, 36), "Redo", [this] { controller->redo (); refresh (); }));
    add (new ActionButton (CRect (750, 12, 794, 36), "Copy", [this] { copySettings (); }))
        ->setTooltipText ("Copy all settings to the clipboard (paste into another instance)");
    add (new ActionButton (CRect (796, 12, 840, 36), "Paste", [this] { pasteSettings (); }))
        ->setTooltipText ("Paste settings copied from another instance");

    add (new Choice (CRect (852, 12, 952, 36), this, kQuality, "Q: "), kQuality);
    add (new Toggle (CRect (958, 12, 1022, 36), this, kBypass, "Bypass", Theme::meterHi), kBypass);
    add (new ActionButton (CRect (1028, 12, 1068, 36), "Size", [this] {
            auto menu = makeOwned<COptionMenu> ();
            const double zooms[] = {0.75, 1.0, 1.25, 1.5};
            for (double z : zooms)
            {
                char buf[16];
                std::snprintf (buf, sizeof buf, "%d%%", int (z * 100));
                auto* item = menu->addEntry (buf);
                if (std::abs (z - userZoom) < 0.02)
                    item->setChecked (true);
            }
            menu->popup (frame, CPoint (1028, 36), [this] (COptionMenu* m) {
                const double zs[] = {0.75, 1.0, 1.25, 1.5};
                const int i = int (m->getLastResult ());
                if (i >= 0 && i < 4)
                    requestResize (zs[i]);
            });
        }))->setTooltipText ("Editor size (you can also drag the window edge)");
}

void Editor::buildCentre ()
{
    pitchView = add (new PitchDisplay (CRect (12, 56, 688, 304), controller));

    add (new Panel (CRect (700, 56, 1068, 304), "KEY  /  HARMONY", Theme::accent));
    const double x = 712;
    add (new Toggle (CRect (x, 86, x + 78, 108), this, kAutoKey, "Auto Key"), kAutoKey);
    add (new Choice (CRect (x + 84, 86, x + 148, 108), this, kKeyRoot), kKeyRoot);
    add (new Choice (CRect (x + 154, 86, x + 344, 108), this, kScale), kScale);
    keyLabel = add (new Label (CRect (x, 112, x + 344, 128), "Detected: listening...", 10.5, false, kLeftText, Theme::dim));
    usingLabel = add (new Label (CRect (x, 128, x + 344, 144), "", 10.5, true, kLeftText, Theme::accent));

    add (new Label (CRect (x, 150, x + 60, 170), "Chord", 10.5, false, kLeftText, Theme::dim));
    add (new Choice (CRect (x + 46, 150, x + 200, 172), this, kChordPreset), kChordPreset);
    add (new Choice (CRect (x + 206, 150, x + 344, 172), this, kRouting), kRouting);
    add (new Label (CRect (x, 178, x + 60, 198), "MIDI", 10.5, false, kLeftText, Theme::dim));
    add (new Choice (CRect (x + 46, 178, x + 200, 200), this, kMidiMode), kMidiMode);
    add (new Choice (CRect (x + 206, 178, x + 344, 200), this, kMidiChannel, "Ch: "), kMidiChannel);

    const double ky = 206, kw = 58, kh = 62;
    add (new Knob (CRect (x, ky, x + kw, ky + kh), this, kTrackSmooth, "Smooth"), kTrackSmooth);
    add (new Knob (CRect (x + kw, ky, x + 2 * kw, ky + kh), this, kHumanizeAll, "Humanize"), kHumanizeAll);
    add (new Knob (CRect (x + 2 * kw, ky, x + 3 * kw, ky + kh), this, kEnsemble, "Ensemble"), kEnsemble);
    add (new Knob (CRect (x + 3 * kw, ky, x + 4 * kw, ky + kh), this, kVelSens, "Velocity"), kVelSens);
    add (new Toggle (CRect (x + 4 * kw + 8, ky + 6, x + 344, ky + 28), this, kTight, "Tight"), kTight);
    add (new Toggle (CRect (x + 4 * kw + 8, ky + 34, x + 344, ky + 56), this, kFormantPreserve, "Formant Lock"),
         kFormantPreserve);
    perfLabel = add (new Label (CRect (x, 278, x + 344, 296), "", 9.5, false, kLeftText, Theme::dim));
}

void Editor::buildVoiceStrip (int v, CRect a)
{
    const CColor col = Theme::voice (v);
    add (new Panel (a, "", col));
    auto id = [v] (uint32_t off) { return voiceParam (v, off); };
    const double x = a.left + 8, w = a.getWidth () - 16;
    add (new Toggle (CRect (x, a.top + 8, x + 58, a.top + 30), this, id (kVEnable), "V" + std::to_string (v + 1), col),
         id (kVEnable));
    add (new Toggle (CRect (x + w - 54, a.top + 8, x + w - 28, a.top + 30), this, id (kVMute), "M", Theme::meterHi),
         id (kVMute));
    add (new Toggle (CRect (x + w - 26, a.top + 8, x + w, a.top + 30), this, id (kVSolo), "S", Theme::accent), id (kVSolo));
    voiceViews[v].voicedDot = add (new Label (CRect (x + 62, a.top + 8, x + w - 58, a.top + 30), "", 10.0, false, kCenterText, col));

    add (new Choice (CRect (x, a.top + 36, x + w, a.top + 58), this, id (kVMode)), id (kVMode));
    const CRect intR (x, a.top + 62, x + w, a.top + 84);
    voiceViews[v].semis = add (new Choice (intR, this, id (kVSemis)), id (kVSemis));
    voiceViews[v].degree = add (new Choice (intR, this, id (kVDegree)), id (kVDegree));
    voiceViews[v].chordLabel = add (new Label (intR, "", 10.5, true, kCenterText, Theme::text));
    add (new Choice (CRect (x, a.top + 88, x + w, a.top + 110), this, id (kVOctave), "Octave "), id (kVOctave));

    const double kw = w / 3.0, kh = 64, ky = a.top + 116;
    struct K
    {
        uint32_t off;
        const char* label;
    };
    const K knobs[] = {{kVDetune, "Detune"},   {kVFormant, "Formant"},     {kVPan, "Pan"},
                       {kVVibRate, "Vib Rate"}, {kVVibDepth, "Vib Depth"}, {kVVibFollow, "Follow"},
                       {kVDelay, "Delay"},      {kVHumanize, "Humanize"}};
    for (int i = 0; i < 8; ++i)
    {
        const int row = i / 3, c = i % 3;
        CRect kr (x + c * kw, ky + row * kh, x + (c + 1) * kw, ky + (row + 1) * kh - 2);
        auto* k = add (new Knob (kr, this, id (knobs[i].off), knobs[i].label), id (knobs[i].off));
        k->setAccent (col);
    }
    voiceViews[v].level = add (new Fader (CRect (x, a.bottom - 40, x + w, a.bottom - 12), this, id (kVLevel), "Level"),
                               id (kVLevel));
    voiceViews[v].level->setAccent (col);
}

void Editor::buildGlobalSection (CRect a)
{
    add (new Panel (a, "WET BUS  /  MIX", Theme::accent));
    const double x = a.left + 8, w = a.getWidth () - 16;
    const double kw = w / 4.0, kh = 66;
    struct K
    {
        uint32_t id;
        const char* label;
    };
    const K knobs[] = {{kDryHpf, "Dry HPF"},    {kWetLowCut, "Low Cut"},     {kWetHighCut, "High Cut"}, {kWidth, "Width"},
                       {kDeEssFreq, "De-ess"},  {kDeEssThresh, "Threshold"}, {kRevAmount, "Reverb"},    {kRevDecay, "Decay"},
                       {kRevPredelay, "Pre-delay"}, {kRevTone, "Tone"},      {kMix, "Dry/Wet"}};
    for (int i = 0; i < 11; ++i)
    {
        const int row = i / 4, c = i % 4;
        CRect kr (x + c * kw, a.top + 32 + row * kh, x + (c + 1) * kw, a.top + 32 + (row + 1) * kh - 4);
        add (new Knob (kr, this, knobs[i].id, knobs[i].label), knobs[i].id);
    }
    statusLabel = add (new Label (CRect (x + 3 * kw, a.top + 32 + 2 * kh + 20, x + w, a.top + 32 + 2 * kh + 40), "", 10.0,
                                  false, kCenterText, Theme::accent));
    const double fy = a.bottom - 104;
    dryFader = add (new Fader (CRect (x, fy, x + w, fy + 28), this, kDryLevel, "Dry (lead)"), kDryLevel);
    wetFader = add (new Fader (CRect (x, fy + 32, x + w, fy + 60), this, kWetLevel, "Wet (harmonies)"), kWetLevel);
    masterFader = add (new Fader (CRect (x, fy + 64, x + w, fy + 92), this, kMasterTrim, "Master"), kMasterTrim);
}

// ---- periodic refresh -----------------------------------------------------------------------
CMessageResult Editor::notify (CBaseObject* sender, const char* message)
{
    if (message == CVSTGUITimer::kMsgTimer)
        refresh ();
    return VSTGUIEditor::notify (sender, message);
}

void Editor::refresh ()
{
    if (!frame)
        return;
    for (auto& [id, view] : paramViews)
    {
        if (id == editingParam)
            continue;
        const float norm = float (controller->getParamNormalized (id));
        if (std::abs (view->getValueNormalized () - norm) > 1e-6f)
        {
            view->setValueNormalized (norm);
            view->invalid ();
        }
    }

    // interval control depends on the voice's mode (and on MIDI mode)
    const MidiMode midi = MidiMode (int (controller->getPlain (kMidiMode)));
    for (int v = 0; v < kNumVoices; ++v)
    {
        const IntervalMode mode = IntervalMode (int (controller->getPlain (voiceParam (v, kVMode))));
        VoiceViews& vv = voiceViews[v];
        vv.semis->setVisible (midi == MidiMode::Off && mode == IntervalMode::Semitone);
        vv.degree->setVisible (midi == MidiMode::Off && mode == IntervalMode::Diatonic);
        vv.chordLabel->setVisible (midi != MidiMode::Off || mode == IntervalMode::Chord);
        if (midi == MidiMode::ChordFollow)
            vv.chordLabel->setText ("MIDI: chord tone");
        else if (midi == MidiMode::FixedNotes)
            vv.chordLabel->setText ("MIDI: held note " + std::to_string (v + 1));
        else
        {
            const int preset = int (controller->getPlain (kChordPreset));
            const VoiceInterval& vi = chordVoicing (preset)[size_t (v)];
            char buf[64];
            if (vi.diatonic)
                std::snprintf (buf, sizeof buf, "%s: %+d steps", chordPresetNames ()[size_t (preset)].c_str (), vi.value);
            else
                std::snprintf (buf, sizeof buf, "%s: %+d st", chordPresetNames ()[size_t (preset)].c_str (), vi.value);
            vv.chordLabel->setText (buf);
        }
    }

    const DisplayModel& m = controller->display;
    if (m.hasData)
    {
        const DisplayData& d = m.latest;
        for (int v = 0; v < kNumVoices; ++v)
        {
            voiceViews[v].level->setMeter (d.voicePeak[v]);
            voiceViews[v].voicedDot->setText (d.voicePeak[v] > 0.002f ? "active" : "");
        }
        dryFader->setMeter (d.dryPeak);
        wetFader->setMeter (d.wetPeak);
        masterFader->setMeter (std::max (d.outPeakL, d.outPeakR));
        if (d.detectedRoot >= 0)
        {
            char buf[96];
            std::snprintf (buf, sizeof buf, "Detected: %s %s  (confidence %d%%)", noteNames ()[size_t (d.detectedRoot % 12)].c_str (),
                           d.detectedMinor ? "Minor" : "Major", int (d.keyConfidence * 100.0f + 0.5f));
            keyLabel->setText (buf);
        }
        else
            keyLabel->setText ("Detected: listening...");
        const bool autoOn = controller->getPlain (kAutoKey) >= 0.5;
        const bool usingDetected = autoOn && d.detectedRoot >= 0 && d.keyConfidence >= 0.12f;
        usingLabel->setText (std::string ("Harmonies use: ") + noteNames ()[size_t (d.effectiveRoot % 12)] + " " +
                             scaleNames ()[size_t (std::clamp (d.effectiveScale, 0, 6))] +
                             (usingDetected ? "  (auto)" : "  (manual)"));
        char perf[128];
        static const char* qn[] = {"Fast", "Balanced", "High"};
        std::snprintf (perf, sizeof perf, "CPU %.1f%%   Latency %.1f ms (%s)   %.1f kHz", d.cpuLoad * 100.0f,
                       d.sampleRate > 0 ? 1000.0f * float (d.latencySamples) / d.sampleRate : 0.0f, qn[std::clamp (d.quality, 0, 2)],
                       d.sampleRate / 1000.0f);
        perfLabel->setText (perf);
    }
    else
    {
        usingLabel->setText (std::string ("Harmonies use: ") + noteNames ()[size_t (int (controller->getPlain (kKeyRoot)))] + " " +
                             scaleNames ()[size_t (int (controller->getPlain (kScale)))]);
        perfLabel->setText ("Waiting for audio from the host...");
    }

    std::string name = controller->presetName ();
    if (controller->presetModified ())
        name += " *";
    presetLabel->setText (name);
    undoBtn->setEnabled (controller->canUndo ());
    redoBtn->setEnabled (controller->canRedo ());
    aBtn->setHighlighted (controller->activeSlot () == 0);
    bBtn->setHighlighted (controller->activeSlot () == 1);
    if (statusTicks > 0 && --statusTicks == 0)
        statusLabel->setText ("");
    if (pitchView)
        pitchView->invalid ();
}

void Editor::setStatus (const std::string& s)
{
    if (statusLabel)
        statusLabel->setText (s);
    statusTicks = 90;
}

// ---- presets ------------------------------------------------------------------------------
void Editor::stepPreset (int dir)
{
    const int n = int (factoryPresets ().size ());
    int cur = -1;
    for (int i = 0; i < n; ++i)
        if (factoryPresets ()[size_t (i)].name == controller->presetName ())
            cur = i;
    int next = cur < 0 ? 0 : (cur + dir + n) % n;
    controller->loadFactoryPreset (next);
    refresh ();
}

void Editor::showPresetMenu ()
{
    auto menu = makeOwned<COptionMenu> ();
    auto factory = makeOwned<COptionMenu> ();
    for (const auto& p : factoryPresets ())
    {
        auto* item = factory->addEntry (UTF8String (p.name));
        if (p.name == controller->presetName ())
            item->setChecked (true);
    }
    menu->addEntry (factory, "Factory Presets");
    const auto users = controller->userPresetNames ();
    auto user = makeOwned<COptionMenu> ();
    if (users.empty ())
        user->addEntry ("(no user presets yet)", -1, CMenuItem::kDisabled);
    for (const auto& u : users)
        user->addEntry (UTF8String (u));
    menu->addEntry (user, "User Presets");
    menu->addSeparator ();
    menu->addEntry ("Save As...");                 // index 3 (0/1 = submenus, 2 = separator)
    menu->addEntry ("Delete Current User Preset"); // 4
    menu->addSeparator ();
    menu->addEntry ("Import Preset File...");      // 6
    menu->addEntry ("Export Preset File...");      // 7

    const size_t nf = factoryPresets ().size ();
    menu->popup (frame, CPoint (204, 36), [this, users, nf] (COptionMenu* m) {
        // a pick inside a submenu is reported through getLastItemMenu
        const int32_t idx = m->getLastResult ();
        int32_t subIdx = -1;
        COptionMenu* sub = m->getLastItemMenu (subIdx);
        if (sub && sub != m)
        {
            if (sub == m->getSubMenu (0) && subIdx >= 0 && size_t (subIdx) < nf)
                controller->loadFactoryPreset (subIdx);
            else if (sub == m->getSubMenu (1) && subIdx >= 0 && size_t (subIdx) < users.size ())
            {
                if (!controller->loadUserPreset (users[size_t (subIdx)]))
                    setStatus ("Could not load preset");
            }
        }
        else if (idx == 3)
            startPresetSave ();
        else if (idx == 4)
        {
            if (controller->deleteUserPreset (controller->presetName ()))
                setStatus ("Preset deleted");
            else
                setStatus ("Not a user preset");
        }
        else if (idx == 6)
            importPreset ();
        else if (idx == 7)
            exportPreset ();
        refresh ();
    });
}

void Editor::startPresetSave ()
{
    if (!frame || textEntry)
        return;
    auto* te = new CTextEdit (CRect (204, 12, 444, 36), nullptr, -1, controller->presetName ().c_str ());
    te->setFont (Theme::font (11.5, true));
    te->setFontColor (Theme::text);
    te->setBackColor (Theme::panel2);
    te->setFrameColor (Theme::accent);
    te->setPlaceholderString ("Preset name, Enter to save");
    struct Listener : public IControlListener
    {
        Editor* ed;
        void valueChanged (CControl* control) override
        {
            auto* edit = dynamic_cast<CTextEdit*> (control);
            if (!edit)
                return;
            std::string name = edit->getText ().getString ();
            std::string err;
            if (!name.empty ())
                ed->setStatus (ed->controller->saveUserPreset (name, &err) ? "Preset saved" : err);
            Editor* e = ed;
            CView* view = edit;
            e->frame->doAfterEventProcessing ([e, view] () {
                if (e->frame && e->textEntry == view)
                {
                    e->frame->removeView (view);
                    e->textEntry = nullptr;
                }
            });
        }
    };
    static Listener listener;
    listener.ed = this;
    te->setListener (&listener);
    textEntry = te;
    frame->addView (te);
    te->takeFocus ();
}

bool Editor::loadPresetFile (const std::string& path)
{
    const bool ok = controller->loadPresetFile (path);
    setStatus (ok ? "Preset loaded" : "Not a HarmonyForge preset");
    refresh ();
    return ok;
}

void Editor::importPreset ()
{
    auto* sel = CNewFileSelector::create (frame, CNewFileSelector::kSelectFile);
    if (!sel)
        return;
    sel->setTitle ("Import HarmonyForge Preset");
    sel->addFileExtension (CFileExtension ("HarmonyForge Preset", "hfp"));
    sel->run ([this] (CNewFileSelector* s) {
        if (s->getNumSelectedFiles () > 0)
            loadPresetFile (s->getSelectedFile (0));
    });
    sel->forget ();
}

void Editor::exportPreset ()
{
    auto* sel = CNewFileSelector::create (frame, CNewFileSelector::kSelectSaveFile);
    if (!sel)
        return;
    sel->setTitle ("Export HarmonyForge Preset");
    sel->setDefaultSaveName (UTF8String (controller->presetName () + ".hfp"));
    sel->addFileExtension (CFileExtension ("HarmonyForge Preset", "hfp"));
    sel->run ([this] (CNewFileSelector* s) {
        if (s->getNumSelectedFiles () == 0)
            return;
        std::string path = s->getSelectedFile (0);
        if (path.size () < 4 || path.substr (path.size () - 4) != ".hfp")
            path += ".hfp";
        if (FILE* f = std::fopen (path.c_str (), "wb"))
        {
            const std::string text = controller->settingsToText ();
            std::fwrite (text.data (), 1, text.size (), f);
            std::fclose (f);
            setStatus ("Preset exported");
        }
        else
            setStatus ("Export failed");
    });
    sel->forget ();
}

void Editor::copySettings ()
{
    const std::string text = controller->settingsToText ();
    frame->setClipboard (CDropSource::create (text.data (), uint32_t (text.size ()), IDataPackage::kText));
    setStatus ("Settings copied");
}

void Editor::pasteSettings ()
{
    auto pkg = frame->getClipboard ();
    if (!pkg || pkg->getCount () == 0)
    {
        setStatus ("Clipboard is empty");
        return;
    }
    const void* buf = nullptr;
    IDataPackage::Type type;
    const uint32_t size = pkg->getData (0, buf, type);
    if (type != IDataPackage::kText || !buf || size == 0)
    {
        setStatus ("No settings on the clipboard");
        return;
    }
    std::string text (static_cast<const char*> (buf), size);
    setStatus (controller->settingsFromText (text, "Pasted Settings") ? "Settings pasted" : "No settings on the clipboard");
    refresh ();
}

} // namespace hf::gui
