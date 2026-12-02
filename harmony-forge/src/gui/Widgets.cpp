// HarmonyForge — custom-drawn VSTGUI controls.
#include "Widgets.h"

#include "Editor.h"

#include <cmath>
#include <cstdio>

using namespace VSTGUI;

namespace hf::gui {

SharedPointer<CFontDesc> Theme::font (double size, bool bold)
{
    return makeOwned<CFontDesc> ("Segoe UI", size, bold ? kBoldFace : kNormalFace);
}

namespace {
void drawText (CDrawContext* dc, const std::string& t, const CRect& r, double size, CColor c,
               CHoriTxtAlign align = kCenterText, bool bold = false)
{
    dc->setFont (Theme::font (size, bold));
    dc->setFontColor (c);
    dc->drawString (UTF8String (t), r, align, true);
}

void roundRect (CDrawContext* dc, const CRect& r, double radius, CColor fill, CColor stroke = kTransparentCColor)
{
    if (auto path = owned (dc->createRoundRectGraphicsPath (r, radius)))
    {
        dc->setFillColor (fill);
        dc->drawGraphicsPath (path, CDrawContext::kPathFilled);
        if (stroke.alpha > 0)
        {
            dc->setFrameColor (stroke);
            dc->setLineWidth (1.0);
            dc->drawGraphicsPath (path, CDrawContext::kPathStroked);
        }
    }
}
} // namespace

// ---- ParamControl -------------------------------------------------------------------------
ParamControl::ParamControl (const CRect& r, Editor* ed, uint32_t paramId, bool horiz)
: CControl (r, nullptr, int32_t (paramId)), editor (ed), pdef (findParam (paramId)), horizontal (horiz)
{
    setMin (0.0f);
    setMax (1.0f);
    if (pdef)
    {
        setDefaultValue (float (pdef->defaultNormalized ()));
        setValue (float (pdef->defaultNormalized ()));
        setTooltipText ((pdef->name + "  (drag, Shift = fine, double-click = type, right-click = menu)").c_str ());
    }
    setWantsFocus (true);
}

std::string ParamControl::valueText () const
{
    if (!pdef)
        return {};
    return pdef->format (pdef->toPlain (getValueNormalized ()), true);
}

void ParamControl::onMouseDownEvent (MouseDownEvent& e)
{
    if (e.buttonState.isRight ())
    {
        CPoint fp (e.mousePosition);
        editor->showParamMenu (uint32_t (getTag ()), localToFrame (fp));
        e.consumed = true;
        return;
    }
    if (!e.buttonState.isLeft ())
        return;
    if (e.clickCount == 2)
    {
        editor->openTextEntry (this);
        e.consumed = true;
        e.ignoreFollowUpMoveAndUpEvents (true);
        return;
    }
    if (e.modifiers.has (ModifierKey::Control) || e.modifiers.has (ModifierKey::Super))
    {
        editor->editParam (uint32_t (getTag ()), getDefaultValue ());
        setValueNormalized (getDefaultValue ());
        invalid ();
        e.consumed = true;
        e.ignoreFollowUpMoveAndUpEvents (true);
        return;
    }
    dragging = true;
    dragStart = e.mousePosition;
    valueStart = getValueNormalized ();
    editor->beginParam (uint32_t (getTag ()));
    getFrame ()->setFocusView (this);
    e.consumed = true;
}

void ParamControl::onMouseMoveEvent (MouseMoveEvent& e)
{
    if (!dragging)
        return;
    const double range = horizontal ? getViewSize ().getWidth () : 180.0;
    double delta = horizontal ? (e.mousePosition.x - dragStart.x) : (dragStart.y - e.mousePosition.y);
    if (e.modifiers.has (ModifierKey::Shift))
        delta *= 0.1;
    double v = std::clamp (double (valueStart) + delta / range, 0.0, 1.0);
    if (pdef && pdef->stepCount () > 0)
        v = std::round (v * pdef->stepCount ()) / pdef->stepCount ();
    setValueNormalized (float (v));
    editor->setParam (uint32_t (getTag ()), v);
    invalid ();
    e.consumed = true;
}

void ParamControl::onMouseUpEvent (MouseUpEvent& e)
{
    if (!dragging)
        return;
    dragging = false;
    editor->endParam (uint32_t (getTag ()));
    e.consumed = true;
}

void ParamControl::onMouseCancelEvent (MouseCancelEvent& e)
{
    if (dragging)
    {
        dragging = false;
        editor->endParam (uint32_t (getTag ()));
    }
    e.consumed = true;
}

void ParamControl::nudge (double steps)
{
    double step = (pdef && pdef->stepCount () > 0) ? 1.0 / pdef->stepCount () : 0.01;
    double v = std::clamp (double (getValueNormalized ()) + steps * step, 0.0, 1.0);
    setValueNormalized (float (v));
    editor->editParam (uint32_t (getTag ()), v);
    invalid ();
}

void ParamControl::onMouseWheelEvent (MouseWheelEvent& e)
{
    double d = e.deltaY != 0.0 ? e.deltaY : e.deltaX;
    if (d == 0.0)
        return;
    nudge ((d > 0 ? 1.0 : -1.0) * (e.modifiers.has (ModifierKey::Shift) ? 0.2 : 1.0));
    e.consumed = true;
}

void ParamControl::onKeyboardEvent (KeyboardEvent& e)
{
    if (e.type != EventType::KeyDown)
        return;
    const double fine = e.modifiers.has (ModifierKey::Shift) ? 0.2 : 1.0;
    switch (e.virt)
    {
        case VirtualKey::Up:
        case VirtualKey::Right: nudge (fine); break;
        case VirtualKey::Down:
        case VirtualKey::Left: nudge (-fine); break;
        case VirtualKey::Return:
        case VirtualKey::Enter: editor->openTextEntry (this); break;
        case VirtualKey::Back:
        case VirtualKey::Delete:
            editor->editParam (uint32_t (getTag ()), getDefaultValue ());
            setValueNormalized (getDefaultValue ());
            invalid ();
            break;
        default: return;
    }
    e.consumed = true;
}

// ---- Knob ---------------------------------------------------------------------------------
Knob::Knob (const CRect& r, Editor* ed, uint32_t paramId, const std::string& lbl) : ParamControl (r, ed, paramId, false)
{
    label = lbl;
}

void Knob::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    const double labelH = 13.0, valueH = 13.0;
    const double d = std::min (r.getWidth () - 8.0, r.getHeight () - labelH - valueH - 2.0);
    const CPoint c (r.getCenter ().x, r.top + labelH + d * 0.5 + 1.0);
    drawText (dc, label, CRect (r.left, r.top, r.right, r.top + labelH), 10.0, Theme::dim);

    const double start = 135.0, sweep = 270.0;
    const double v = getValueNormalized ();
    const CRect arcR (c.x - d * 0.5 + 2, c.y - d * 0.5 + 2, c.x + d * 0.5 - 2, c.y + d * 0.5 - 2);
    dc->setLineWidth (3.0);
    dc->setLineStyle (kLineSolid);
    if (auto track = owned (dc->createGraphicsPath ()))
    {
        track->addArc (arcR, start, start + sweep, true);
        dc->setFrameColor (Theme::line);
        dc->drawGraphicsPath (track, CDrawContext::kPathStroked);
    }
    // bipolar parameters fill from the centre
    const bool bipolar = pdef && pdef->minValue < 0.0 && pdef->maxValue > 0.0;
    const double from = bipolar ? 0.5 : 0.0;
    if (std::abs (v - from) > 1e-4)
        if (auto val = owned (dc->createGraphicsPath ()))
        {
            const double a0 = start + sweep * std::min (from, v), a1 = start + sweep * std::max (from, v);
            val->addArc (arcR, a0, a1, true);
            dc->setFrameColor (accentColor);
            dc->drawGraphicsPath (val, CDrawContext::kPathStroked);
        }
    // cap + pointer
    const CRect cap (c.x - d * 0.30, c.y - d * 0.30, c.x + d * 0.30, c.y + d * 0.30);
    dc->setFillColor (Theme::panel2);
    dc->drawEllipse (cap, kDrawFilled);
    const double ang = (start + sweep * v) * kPi / 180.0;
    dc->setLineWidth (2.0);
    dc->setFrameColor (Theme::text);
    dc->drawLine (CPoint (c.x + std::cos (ang) * d * 0.10, c.y + std::sin (ang) * d * 0.10),
                  CPoint (c.x + std::cos (ang) * d * 0.28, c.y + std::sin (ang) * d * 0.28));
    if (getFrame () && getFrame ()->getFocusView () == this)
    {
        dc->setFrameColor (accentColor);
        dc->setLineWidth (1.0);
        dc->drawEllipse (CRect (cap).extend (3, 3), kDrawStroked);
    }
    drawText (dc, valueText (), CRect (r.left - 4, r.bottom - valueH, r.right + 4, r.bottom), 10.0, Theme::text);
    setDirty (false);
}

// ---- Fader --------------------------------------------------------------------------------
Fader::Fader (const CRect& r, Editor* ed, uint32_t paramId, const std::string& lbl) : ParamControl (r, ed, paramId, true)
{
    label = lbl;
}

void Fader::setMeter (float peak)
{
    if (std::abs (peak - meter) > 1e-4f)
    {
        meter = peak;
        invalid ();
    }
}

void Fader::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    roundRect (dc, r, 4.0, Theme::panel2, Theme::line);
    // meter (bottom strip): -60..+6 dBFS
    auto meterPos = [] (float lin) {
        float db = gainToDb (lin);
        return std::clamp ((db + 60.0f) / 66.0f, 0.0f, 1.0f);
    };
    const double mw = (r.getWidth () - 4.0) * meterPos (meter);
    if (mw > 0.5)
    {
        CRect m (r.left + 2, r.bottom - 5, r.left + 2 + mw, r.bottom - 2);
        dc->setFillColor (meter > 0.89f ? Theme::meterHi : Theme::meterLo);
        dc->drawRect (m, kDrawFilled);
    }
    // value fill
    const double v = getValueNormalized ();
    CRect fill (r.left + 2, r.top + 2, r.left + 2 + (r.getWidth () - 4) * v, r.bottom - 7);
    dc->setFillColor (CColor (accentColor.red, accentColor.green, accentColor.blue, 70));
    dc->drawRect (fill, kDrawFilled);
    dc->setFillColor (accentColor);
    dc->drawRect (CRect (fill.right - 2, r.top + 2, fill.right, r.bottom - 7), kDrawFilled);
    drawText (dc, label, CRect (r.left + 6, r.top, r.right, r.bottom - 4), 10.5, Theme::text, kLeftText, true);
    drawText (dc, valueText (), CRect (r.left, r.top, r.right - 6, r.bottom - 4), 10.5, Theme::text, kRightText);
    setDirty (false);
}

// ---- Toggle -------------------------------------------------------------------------------
Toggle::Toggle (const CRect& r, Editor* ed, uint32_t paramId, const std::string& t, CColor on)
: CControl (r, nullptr, int32_t (paramId)), editor (ed), title (t), onColor (on)
{
    if (auto* d = findParam (paramId))
    {
        setValue (float (d->defValue));
        setTooltipText (d->name.c_str ());
    }
}

void Toggle::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    const bool on = getValueNormalized () >= 0.5f;
    roundRect (dc, r, 4.0, on ? onColor : Theme::panel2, on ? onColor : Theme::line);
    drawText (dc, title, r, 10.5, on ? Theme::bg : Theme::text, kCenterText, true);
    setDirty (false);
}

void Toggle::onMouseDownEvent (MouseDownEvent& e)
{
    if (!e.buttonState.isLeft ())
        return;
    const double v = getValueNormalized () >= 0.5f ? 0.0 : 1.0;
    setValueNormalized (float (v));
    editor->editParam (uint32_t (getTag ()), v);
    invalid ();
    e.consumed = true;
    e.ignoreFollowUpMoveAndUpEvents (true);
}

// ---- Choice -------------------------------------------------------------------------------
Choice::Choice (const CRect& r, Editor* ed, uint32_t paramId, const std::string& pre)
: CControl (r, nullptr, int32_t (paramId)), editor (ed), pdef (findParam (paramId)), prefix (pre)
{
    if (pdef)
    {
        setValue (float (pdef->defaultNormalized ()));
        setTooltipText (pdef->name.c_str ());
    }
}

void Choice::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    roundRect (dc, r, 4.0, Theme::panel2, Theme::line);
    std::string t = pdef ? pdef->format (pdef->toPlain (getValueNormalized ())) : "";
    drawText (dc, prefix + t, CRect (r).inset (7, 0), 10.5, Theme::text, kLeftText);
    // caret
    const double cx = r.right - 9, cy = r.getCenter ().y;
    if (auto p = owned (dc->createGraphicsPath ()))
    {
        p->beginSubpath (CPoint (cx - 3.5, cy - 1.5));
        p->addLine (CPoint (cx + 3.5, cy - 1.5));
        p->addLine (CPoint (cx, cy + 2.5));
        p->closeSubpath ();
        dc->setFillColor (Theme::dim);
        dc->drawGraphicsPath (p, CDrawContext::kPathFilled);
    }
    setDirty (false);
}

void Choice::onMouseDownEvent (MouseDownEvent& e)
{
    if (!pdef)
        return;
    if (e.buttonState.isRight ())
    {
        CPoint fp (e.mousePosition);
        editor->showParamMenu (uint32_t (getTag ()), localToFrame (fp));
        e.consumed = true;
        return;
    }
    if (!e.buttonState.isLeft ())
        return;
    auto menu = makeOwned<COptionMenu> ();
    const int cur = int (std::lround (pdef->toPlain (getValueNormalized ()) - pdef->minValue));
    for (size_t i = 0; i < pdef->items.size (); ++i)
    {
        auto* item = menu->addEntry (UTF8String (pdef->items[i]));
        if (int (i) == cur)
            item->setChecked (true);
    }
    const uint32_t id = uint32_t (getTag ());
    const int n = int (pdef->items.size ());
    Editor* ed = editor;
    CPoint where (getViewSize ().left, getViewSize ().bottom);
    if (getParentView ())
        getParentView ()->asViewContainer ()->localToFrame (where);
    SharedPointer<Choice> self (this);
    menu->popup (getFrame (), where, [ed, id, n, self] (COptionMenu* m) {
        const int idx = int (m->getLastResult ());
        if (idx < 0 || n < 2)
            return;
        const double norm = double (idx) / double (n - 1);
        self->setValueNormalized (float (norm));
        self->invalid ();
        ed->editParam (id, norm);
    });
    e.consumed = true;
    e.ignoreFollowUpMoveAndUpEvents (true);
}

void Choice::onMouseWheelEvent (MouseWheelEvent& e)
{
    if (!pdef || pdef->items.size () < 2)
        return;
    const double d = e.deltaY != 0.0 ? e.deltaY : e.deltaX;
    if (d == 0.0)
        return;
    const int n = int (pdef->items.size ());
    int idx = int (std::lround (getValueNormalized () * (n - 1))) + (d > 0 ? -1 : 1);
    idx = std::clamp (idx, 0, n - 1);
    const double norm = double (idx) / double (n - 1);
    setValueNormalized (float (norm));
    editor->editParam (uint32_t (getTag ()), norm);
    invalid ();
    e.consumed = true;
}

// ---- ActionButton -------------------------------------------------------------------------
ActionButton::ActionButton (const CRect& r, const std::string& t, std::function<void ()> cb)
: CView (r), onClick (std::move (cb)), title (t)
{
}

void ActionButton::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    CColor fill = pressed ? Theme::line : (highlighted ? Theme::accent : Theme::panel2);
    roundRect (dc, r, 4.0, fill, highlighted ? Theme::accent : Theme::line);
    CColor tc = !enabled ? Theme::line : (highlighted ? Theme::bg : Theme::text);
    drawText (dc, title, r, 10.5, tc, kCenterText, highlighted);
    setDirty (false);
}

void ActionButton::onMouseDownEvent (MouseDownEvent& e)
{
    if (!e.buttonState.isLeft () || !enabled)
        return;
    pressed = true;
    invalid ();
    e.consumed = true;
}

void ActionButton::onMouseUpEvent (MouseUpEvent& e)
{
    if (!pressed)
        return;
    pressed = false;
    invalid ();
    if (getViewSize ().pointInside (e.mousePosition) && onClick)
    {
        // run after event processing: the action may rebuild or remove views
        auto cb = onClick;
        if (!getFrame () || !getFrame ()->doAfterEventProcessing ([cb] () { cb (); }))
            cb ();
    }
    e.consumed = true;
}

void ActionButton::onMouseCancelEvent (MouseCancelEvent& e)
{
    pressed = false;
    invalid ();
    e.consumed = true;
}

// ---- Label / Panel ------------------------------------------------------------------------
Label::Label (const CRect& r, const std::string& t, double sz, bool b, CHoriTxtAlign a, CColor c)
: CView (r), text (t), size (sz), bold (b), align (a), color (c)
{
    setMouseEnabled (false);
}

void Label::draw (CDrawContext* dc)
{
    drawText (dc, text, getViewSize (), size, color, align, bold);
    setDirty (false);
}

void Panel::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    roundRect (dc, r, 6.0, Theme::panel, Theme::line);
    if (!title.empty ())
    {
        dc->setFillColor (stripe);
        dc->drawRect (CRect (r.left + 10, r.top + 9, r.left + 13, r.top + 21), kDrawFilled);
        drawText (dc, title, CRect (r.left + 19, r.top + 4, r.right - 8, r.top + 26), 11.5, Theme::text, kLeftText, true);
    }
    setDirty (false);
}

// ---- PitchDisplay -------------------------------------------------------------------------
void PitchDisplay::draw (CDrawContext* dc)
{
    const CRect r = getViewSize ();
    dc->setDrawMode (kAntiAliasing);
    roundRect (dc, r, 6.0, CColor (14, 15, 18), Theme::line);
    const DisplayModel& m = controller->display;
    const CRect plot = CRect (r).inset (34, 10);

    // follow the singer: centre on the median of recent voiced lead points
    if (m.hasData)
    {
        float sum = 0.0f;
        int cnt = 0;
        for (int k = 0; k < 400; ++k)
        {
            float p = m.recent (k).lead;
            if (p > 0.0f)
                sum += p, ++cnt;
        }
        if (cnt > 20)
            centre += 0.05f * (sum / cnt - centre);
    }
    const float span = 30.0f; // semitones shown
    const float lo = centre - span * 0.5f;
    auto yOf = [&] (float midi) { return plot.bottom - (midi - lo) / span * plot.getHeight (); };

    // note grid (C and the scale's root emphasised)
    const int root = m.hasData ? m.latest.effectiveRoot : int (controller->getPlain (kKeyRoot));
    dc->setLineWidth (1.0);
    for (int n = int (std::floor (lo)); n <= int (std::ceil (lo + span)); ++n)
    {
        const double y = yOf (float (n));
        if (y < plot.top - 1 || y > plot.bottom + 1)
            continue;
        const bool isRoot = ((n % 12) + 12) % 12 == root;
        dc->setFrameColor (isRoot ? CColor (70, 60, 40) : CColor (32, 35, 41));
        dc->drawLine (CPoint (plot.left, y), CPoint (plot.right, y));
        if (isRoot || n % 12 == 0)
        {
            char buf[16];
            std::snprintf (buf, sizeof buf, "%s%d", noteNames ()[size_t (((n % 12) + 12) % 12)].c_str (), n / 12 - 1);
            drawText (dc, buf, CRect (r.left + 2, y - 7, plot.left - 4, y + 7), 9.0, Theme::dim, kRightText);
        }
    }

    // contours, newest at the right edge
    const int points = std::min<int> (DisplayModel::kHistory, int (m.totalPoints));
    const double dx = plot.getWidth () / double (DisplayModel::kHistory - 1);
    auto drawSeries = [&] (auto getter, CColor col, double width) {
        dc->setFrameColor (col);
        dc->setLineWidth (width);
        bool penDown = false;
        CPoint prev;
        for (int k = points - 1; k >= 0; --k)
        {
            const float p = getter (m.recent (k));
            const double x = plot.right - dx * k;
            if (p <= 0.0f || p < lo - 2 || p > lo + span + 2)
            {
                penDown = false;
                continue;
            }
            CPoint pt (x, std::clamp (yOf (p), plot.top, plot.bottom));
            if (penDown && std::abs (pt.y - prev.y) < plot.getHeight () * 0.3)
                dc->drawLine (prev, pt);
            prev = pt;
            penDown = true;
        }
    };
    for (int v = kNumVoices - 1; v >= 0; --v)
        drawSeries ([v] (const DisplayPoint& p) { return p.voice[size_t (v)]; }, Theme::voice (v), 2.0);
    drawSeries ([] (const DisplayPoint& p) { return p.lead; }, Theme::text, 2.5);

    // overlay text
    std::string status;
    if (!m.hasData)
        status = "Waiting for audio...";
    else if (m.latest.voiced)
    {
        const float lead = m.latest.leadMidi;
        const int nn = int (std::lround (lead));
        char buf[64];
        std::snprintf (buf, sizeof buf, "%s%d  %+.0f ct", noteNames ()[size_t ((nn % 12 + 12) % 12)].c_str (), nn / 12 - 1,
                       (lead - nn) * 100.0f);
        status = buf;
    }
    else
        status = "unvoiced";
    drawText (dc, status, CRect (plot.right - 160, r.top + 6, plot.right, r.top + 22), 11.0,
              m.hasData && m.latest.voiced ? Theme::accent : Theme::dim, kRightText, true);
    drawText (dc, "LEAD", CRect (plot.left + 4, r.top + 6, plot.left + 60, r.top + 22), 10.0, Theme::text, kLeftText, true);
    for (int v = 0; v < kNumVoices; ++v)
        drawText (dc, "V" + std::to_string (v + 1), CRect (plot.left + 44 + v * 28, r.top + 6, plot.left + 70 + v * 28, r.top + 22),
                  10.0, Theme::voice (v), kLeftText, true);
    setDirty (false);
}

// ---- drop target --------------------------------------------------------------------------
static bool isPresetPath (const std::string& p)
{
    auto ends = [&] (const char* ext) {
        std::string e (ext);
        return p.size () >= e.size () && std::equal (e.rbegin (), e.rend (), p.rbegin (), [] (char a, char b) {
                   return std::tolower (static_cast<unsigned char> (a)) == std::tolower (static_cast<unsigned char> (b));
               });
    };
    return ends (".hfp") || ends (".txt");
}

DragOperation PresetDropTarget::onDragEnter (DragEventData data)
{
    acceptable = false;
    if (data.drag && data.drag->getCount () > 0)
    {
        const void* buf = nullptr;
        IDataPackage::Type type;
        uint32_t size = data.drag->getData (0, buf, type);
        if (type == IDataPackage::kFilePath && buf && size > 0)
            acceptable = isPresetPath (std::string (static_cast<const char*> (buf)));
    }
    return acceptable ? DragOperation::Copy : DragOperation::None;
}

DragOperation PresetDropTarget::onDragMove (DragEventData) { return acceptable ? DragOperation::Copy : DragOperation::None; }

bool PresetDropTarget::onDrop (DragEventData data)
{
    if (!acceptable || !data.drag)
        return false;
    const void* buf = nullptr;
    IDataPackage::Type type;
    if (data.drag->getData (0, buf, type) > 0 && type == IDataPackage::kFilePath && buf)
        return editor->loadPresetFile (std::string (static_cast<const char*> (buf)));
    return false;
}

} // namespace hf::gui
