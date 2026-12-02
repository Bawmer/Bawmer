// HarmonyForge — custom-drawn VSTGUI controls (no bitmaps, scale cleanly at any zoom).
#pragma once

#include "../common/Params.h"
#include "../plugin/Controller.h"
#include "vstgui/vstgui.h"

#include <functional>
#include <string>

namespace hf::gui {

namespace Theme {
inline VSTGUI::CColor rgb (uint8_t r, uint8_t g, uint8_t b, uint8_t a = 255) { return VSTGUI::CColor (r, g, b, a); }
inline const VSTGUI::CColor bg = rgb (20, 22, 26);
inline const VSTGUI::CColor panel = rgb (30, 33, 39);
inline const VSTGUI::CColor panel2 = rgb (39, 43, 50);
inline const VSTGUI::CColor line = rgb (58, 63, 72);
inline const VSTGUI::CColor text = rgb (218, 222, 228);
inline const VSTGUI::CColor dim = rgb (136, 144, 156);
inline const VSTGUI::CColor accent = rgb (240, 166, 58);
inline const VSTGUI::CColor meterLo = rgb (96, 196, 120);
inline const VSTGUI::CColor meterHi = rgb (232, 84, 70);
inline VSTGUI::CColor voice (int v)
{
    static const VSTGUI::CColor c[] = {rgb (79, 195, 247), rgb (129, 199, 132), rgb (186, 104, 200), rgb (255, 138, 101)};
    return c[v & 3];
}
VSTGUI::SharedPointer<VSTGUI::CFontDesc> font (double size, bool bold = false);
} // namespace Theme

class Editor;

// Base for knobs and faders: vertical/horizontal drag (Shift = fine), wheel, arrow keys,
// double-click to type a value, Ctrl/Cmd-click or the context menu to reset.
class ParamControl : public VSTGUI::CControl
{
public:
    ParamControl (const VSTGUI::CRect& r, Editor* ed, uint32_t paramId, bool horizontal);

    void onMouseDownEvent (VSTGUI::MouseDownEvent& e) override;
    void onMouseMoveEvent (VSTGUI::MouseMoveEvent& e) override;
    void onMouseUpEvent (VSTGUI::MouseUpEvent& e) override;
    void onMouseCancelEvent (VSTGUI::MouseCancelEvent& e) override;
    void onMouseWheelEvent (VSTGUI::MouseWheelEvent& e) override;
    void onKeyboardEvent (VSTGUI::KeyboardEvent& e) override;
    bool getFocusPath (VSTGUI::CGraphicsPath&) override { return false; }

    std::string valueText () const;
    const ParamDef* def () const { return pdef; }
    void setAccent (VSTGUI::CColor c) { accentColor = c, invalid (); }
    void setLabel (const std::string& l) { label = l, invalid (); }

protected:
    void nudge (double steps);
    Editor* editor;
    const ParamDef* pdef;
    bool horizontal;
    bool dragging = false;
    VSTGUI::CPoint dragStart;
    float valueStart = 0.0f;
    VSTGUI::CColor accentColor = Theme::accent;
    std::string label;
};

class Knob : public ParamControl
{
public:
    Knob (const VSTGUI::CRect& r, Editor* ed, uint32_t paramId, const std::string& label);
    void draw (VSTGUI::CDrawContext* dc) override;
    CLASS_METHODS (Knob, CControl)
};

// Horizontal level fader with an embedded meter.
class Fader : public ParamControl
{
public:
    Fader (const VSTGUI::CRect& r, Editor* ed, uint32_t paramId, const std::string& label);
    void draw (VSTGUI::CDrawContext* dc) override;
    void setMeter (float peakLinear);
    CLASS_METHODS (Fader, CControl)
private:
    float meter = 0.0f;
};

// On/off text button bound to a boolean parameter.
class Toggle : public VSTGUI::CControl
{
public:
    Toggle (const VSTGUI::CRect& r, Editor* ed, uint32_t paramId, const std::string& title,
            VSTGUI::CColor onColor = Theme::accent);
    void draw (VSTGUI::CDrawContext* dc) override;
    void onMouseDownEvent (VSTGUI::MouseDownEvent& e) override;
    void setTitle (const std::string& t) { title = t, invalid (); }
    CLASS_METHODS (Toggle, CControl)
private:
    Editor* editor;
    std::string title;
    VSTGUI::CColor onColor;
};

// Drop-down bound to a list parameter (shows the current item, pops up all items).
class Choice : public VSTGUI::CControl
{
public:
    Choice (const VSTGUI::CRect& r, Editor* ed, uint32_t paramId, const std::string& prefix = "");
    void draw (VSTGUI::CDrawContext* dc) override;
    void onMouseDownEvent (VSTGUI::MouseDownEvent& e) override;
    void onMouseWheelEvent (VSTGUI::MouseWheelEvent& e) override;
    CLASS_METHODS (Choice, CControl)
private:
    Editor* editor;
    const ParamDef* pdef;
    std::string prefix;
};

// Push button for editor actions (undo, A/B, presets ...).
class ActionButton : public VSTGUI::CView
{
public:
    ActionButton (const VSTGUI::CRect& r, const std::string& title, std::function<void ()> onClick);
    void draw (VSTGUI::CDrawContext* dc) override;
    void onMouseDownEvent (VSTGUI::MouseDownEvent& e) override;
    void onMouseUpEvent (VSTGUI::MouseUpEvent& e) override;
    void onMouseCancelEvent (VSTGUI::MouseCancelEvent& e) override;
    void setTitle (const std::string& t) { title = t, invalid (); }
    void setHighlighted (bool h)
    {
        if (h != highlighted)
            highlighted = h, invalid ();
    }
    void setEnabled (bool en)
    {
        if (en != enabled)
            enabled = en, invalid ();
    }
    std::function<void ()> onClick;
private:
    std::string title;
    bool pressed = false, highlighted = false, enabled = true;
};

// Plain text label (no parameter).
class Label : public VSTGUI::CView
{
public:
    Label (const VSTGUI::CRect& r, const std::string& t, double size = 11.0, bool bold = false,
           VSTGUI::CHoriTxtAlign align = VSTGUI::kLeftText, VSTGUI::CColor color = Theme::dim);
    void draw (VSTGUI::CDrawContext* dc) override;
    void setText (const std::string& t)
    {
        if (t != text)
            text = t, invalid ();
    }
    void setColor (VSTGUI::CColor c) { color = c, invalid (); }
private:
    std::string text;
    double size;
    bool bold;
    VSTGUI::CHoriTxtAlign align;
    VSTGUI::CColor color;
};

// Rounded background panel with an optional title.
class Panel : public VSTGUI::CView
{
public:
    Panel (const VSTGUI::CRect& r, const std::string& title = "", VSTGUI::CColor stripe = Theme::line)
    : CView (r), title (title), stripe (stripe)
    {
        setMouseEnabled (false);
    }
    void draw (VSTGUI::CDrawContext* dc) override;
private:
    std::string title;
    VSTGUI::CColor stripe;
};

// Scrolling pitch contour: lead (white) and each harmony voice (voice colour) on a note grid.
class PitchDisplay : public VSTGUI::CView
{
public:
    PitchDisplay (const VSTGUI::CRect& r, Controller* c) : CView (r), controller (c) { setMouseEnabled (false); }
    void draw (VSTGUI::CDrawContext* dc) override;
private:
    Controller* controller;
    float centre = 60.0f; // MIDI note at vertical centre (follows the singer slowly)
};

// Drop target accepting .hfp / .txt preset files dragged onto the editor.
class PresetDropTarget : public VSTGUI::DropTargetAdapter, public VSTGUI::NonAtomicReferenceCounted
{
public:
    explicit PresetDropTarget (Editor* ed) : editor (ed) {}
    VSTGUI::DragOperation onDragEnter (VSTGUI::DragEventData data) override;
    VSTGUI::DragOperation onDragMove (VSTGUI::DragEventData data) override;
    bool onDrop (VSTGUI::DragEventData data) override;
private:
    Editor* editor;
    bool acceptable = false;
};

} // namespace hf::gui
