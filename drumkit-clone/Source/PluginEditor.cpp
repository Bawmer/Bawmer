#include "PluginEditor.h"

using namespace dkc;

namespace
{
const juce::Colour kBackground (0xff14161a), kPanel (0xff1d2026), kPanelLight (0xff2a2e37),
                   kText (0xffe8eaee), kDim (0xff8a909c), kAccent (0xffffb347);

juce::Font uiFont (float size, bool bold = false)
{
    return juce::Font (juce::FontOptions (size, bold ? juce::Font::bold : juce::Font::plain));
}

const char* const kAudioWildcard = "*.wav;*.aif;*.aiff;*.flac;*.ogg;*.mp3;*.m4a;*.aac;*.wma";
}

//==============================================================================
struct DrumkitCloneEditor::Look : public juce::LookAndFeel_V4
{
    Look()
    {
        setColour (juce::ResizableWindow::backgroundColourId, kBackground);
        setColour (juce::TextButton::buttonColourId, kPanelLight);
        setColour (juce::TextButton::textColourOffId, kText);
        setColour (juce::Slider::thumbColourId, kAccent);
        setColour (juce::Slider::trackColourId, kAccent.withAlpha (0.7f));
        setColour (juce::Slider::backgroundColourId, kPanelLight);
        setColour (juce::Slider::rotarySliderFillColourId, kAccent);
        setColour (juce::Slider::rotarySliderOutlineColourId, kPanelLight);
        setColour (juce::Slider::textBoxTextColourId, kText);
        setColour (juce::Slider::textBoxOutlineColourId, juce::Colours::transparentBlack);
        setColour (juce::Label::textColourId, kDim);
        setColour (juce::ComboBox::backgroundColourId, kPanelLight);
        setColour (juce::ComboBox::textColourId, kText);
        setColour (juce::ComboBox::outlineColourId, juce::Colours::transparentBlack);
        setColour (juce::ComboBox::arrowColourId, kDim);
        setColour (juce::PopupMenu::backgroundColourId, kPanel);
        setColour (juce::PopupMenu::textColourId, kText);
        setColour (juce::PopupMenu::highlightedBackgroundColourId, kAccent.withAlpha (0.35f));
        setColour (juce::PopupMenu::highlightedTextColourId, kText);
        setColour (juce::TooltipWindow::backgroundColourId, kPanel);
        setColour (juce::TooltipWindow::textColourId, kText);
    }

    juce::Font getComboBoxFont (juce::ComboBox&) override              { return uiFont (12.5f); }
    juce::Font getPopupMenuFont() override                             { return uiFont (13.0f); }

    juce::Font getTextButtonFont (juce::TextButton&, int) override   { return uiFont (13.0f, true); }
    juce::Font getLabelFont (juce::Label& l) override                { return l.getFont(); }
};

//==============================================================================
class DrumkitCloneEditor::Overview : public juce::Component
{
public:
    explicit Overview (DrumkitCloneEditor& e) : editor (e) {}

    void paint (juce::Graphics& g) override
    {
        auto area = getLocalBounds().toFloat();
        g.setColour (kPanel);
        g.fillRoundedRectangle (area, 6.0f);

        const auto& p = editor.processor;
        const auto kit = editor.kit;
        auto inner = area.reduced (10.0f, 8.0f);

        if (p.isAnalysing())
        {
            g.setColour (kText);
            g.setFont (uiFont (15.0f, true));
            g.drawText (p.isIsolating() ? "Isolating the drums with AI..." : "Finding hits, grouping and isolating...",
                        inner.removeFromTop (inner.getHeight() * 0.55f), juce::Justification::centredBottom);
            auto bar = inner.removeFromTop (16.0f).withSizeKeepingCentre (juce::jmin (360.0f, inner.getWidth()), 6.0f);
            g.setColour (kPanelLight);
            g.fillRoundedRectangle (bar, 3.0f);
            g.setColour (kAccent);
            g.fillRoundedRectangle (bar.withWidth (bar.getWidth() * juce::jlimit (0.0f, 1.0f, p.getProgress())), 3.0f);
        }
        else if (kit == nullptr || kit->pads.empty())
        {
            g.setColour (editor.fileHover ? kAccent : kDim);
            const float dashes[] = { 6.0f, 5.0f };
            juce::Path outline, dashed;
            outline.addRoundedRectangle (area.reduced (8.0f), 6.0f);
            juce::PathStrokeType (1.5f).createDashedStroke (dashed, outline, dashes, 2);
            g.fillPath (dashed);

            g.setFont (uiFont (17.0f, true));
            g.setColour (editor.fileHover ? kAccent : kText);
            g.drawText ("Drop a loop, a one-shot or a whole song here", inner.removeFromTop (inner.getHeight() * 0.56f),
                        juce::Justification::centredBottom);
            g.setFont (uiFont (13.0f));
            g.setColour (kDim);
            const auto msg = p.getStatusMessage();
            g.drawText (msg.isNotEmpty() ? msg : juce::String ("WAV, AIFF, FLAC, OGG, MP3 - every hit becomes a pad. Or drop one-shots on the pads"),
                        inner, juce::Justification::centredTop);
        }
        else
        {
            const auto& ov = kit->overview;
            const float midY = inner.getCentreY(), half = inner.getHeight() * 0.5f - 6.0f;
            float peak = 1.0e-4f;
            for (auto v : ov) peak = juce::jmax (peak, v);

            juce::Path wave;
            for (size_t i = 0; i < ov.size(); ++i)
            {
                const float x = inner.getX() + inner.getWidth() * (float) i / (float) ov.size();
                const float h = juce::jmax (0.5f, half * ov[i] / peak);
                wave.addRectangle (x, midY - h, juce::jmax (1.0f, inner.getWidth() / (float) ov.size()), h * 2.0f);
            }
            g.setColour (kDim.withAlpha (0.55f));
            g.fillPath (wave);

            for (auto& h : kit->hits)
            {
                const float x = inner.getX() + inner.getWidth() * h.position;
                const bool selected = h.pad == editor.selectedPad;
                g.setColour (h.pad >= 0 ? padColour (h.pad).withAlpha (selected ? 1.0f : 0.6f) : kDim.withAlpha (0.25f));
                g.fillRect (x, inner.getY(), selected ? 2.0f : 1.0f, inner.getHeight());
                if (h.pad >= 0)
                    g.fillEllipse (x - 2.5f, inner.getY() - 2.5f, 6.0f, 6.0f);
            }

            if (editor.fileHover)
            {
                g.setColour (kAccent);
                g.drawRoundedRectangle (area.reduced (1.0f), 6.0f, 2.0f);
            }
        }
    }

    void mouseUp (const juce::MouseEvent& e) override
    {
        if (! e.mouseWasDraggedSinceMouseDown() && (editor.kit == nullptr || editor.kit->pads.empty()))
            editor.chooseFile();
    }

private:
    DrumkitCloneEditor& editor;
};

//==============================================================================
class DrumkitCloneEditor::PadButton : public juce::Component
{
public:
    PadButton (DrumkitCloneEditor& e, int i) : editor (e), index (i) {}

    void paint (juce::Graphics& g) override
    {
        auto area = getLocalBounds().toFloat().reduced (3.0f);
        const auto kit = editor.kit;
        const bool filled = kit != nullptr && index < (int) kit->pads.size();
        const bool selected = filled && editor.selectedPad == index;
        const auto colour = padColour (index);

        g.setColour (filled ? kPanelLight.interpolatedWith (colour, 0.18f + 0.6f * flash) : kPanel);
        g.fillRoundedRectangle (area, 7.0f);
        g.setColour (selected ? colour : (filled ? colour.withAlpha (0.45f) : kPanelLight));
        g.drawRoundedRectangle (area, 7.0f, selected ? 2.2f : 1.0f);

        auto inner = area.reduced (8.0f, 6.0f);
        auto top = inner.removeFromTop (16.0f), bottom = inner.removeFromBottom (14.0f);

        g.setFont (uiFont (11.0f));
        g.setColour (filled ? kText.withAlpha (0.75f) : kDim);
        g.drawText (juce::MidiMessage::getMidiNoteName (DrumkitCloneProcessor::firstNote + index, true, true, 3),
                    bottom, juce::Justification::centredRight);

        if (! filled)
            return;

        const auto& pad = kit->pads[(size_t) index];
        g.setFont (uiFont (13.5f, true));
        g.setColour (kText);
        g.drawText (pad.name, top.withTrimmedRight (40.0f), juce::Justification::centredLeft);

        // drag handle for this drum's MIDI part
        const auto tag = midiTagBounds().toFloat();
        g.setColour (hoverTag ? kText : kBackground.withAlpha (0.35f));
        g.fillRoundedRectangle (tag, 4.0f);
        g.setColour (hoverTag ? kBackground : kText.withAlpha (0.9f));
        g.setFont (uiFont (10.0f, true));
        g.drawText ("MIDI", tag, juce::Justification::centred);
        g.setFont (uiFont (11.0f));
        g.setColour (kText.withAlpha (0.75f));
        g.drawText (juce::String (pad.hitCount) + (pad.hitCount == 1 ? " hit" : " hits"), bottom, juce::Justification::centredLeft);

        if (! pad.thumb.empty())
        {
            inner.reduce (0.0f, 3.0f);
            juce::Path wave;
            const float midY = inner.getCentreY(), half = inner.getHeight() * 0.5f, step = inner.getWidth() / (float) pad.thumb.size();
            for (size_t i = 0; i < pad.thumb.size(); ++i)
            {
                const float h = juce::jmax (0.6f, half * pad.thumb[i]);
                wave.addRoundedRectangle (inner.getX() + step * (float) i, midY - h, juce::jmax (1.0f, step - 1.0f), h * 2.0f, 0.5f);
            }
            g.setColour (colour.brighter (0.2f * flash));
            g.fillPath (wave);
        }
    }

    juce::Rectangle<int> midiTagBounds() const
    {
        return getLocalBounds().reduced (3).reduced (8, 6).removeFromTop (16).removeFromRight (36);
    }

    bool hasPad() const    { return editor.kit != nullptr && index < (int) editor.kit->pads.size(); }

    void mouseDown (const juce::MouseEvent& e) override
    {
        draggingTag = hasPad() && midiTagBounds().expanded (2).contains (e.getPosition());
        if (draggingTag)
            editor.selectPad (index);       // the tag selects but doesn't play
        else
            editor.padPressed (index);
    }

    void mouseDrag (const juce::MouseEvent& e) override
    {
        if (draggingTag)
        {
            if (e.getDistanceFromDragStart() > 6)
                editor.dragMidiOut (index);
        }
        else if (e.getDistanceFromDragStart() > 12 && ! getLocalBounds().contains (e.getPosition()))
        {
            editor.padDraggedOut (index);
        }
    }

    void mouseDoubleClick (const juce::MouseEvent& e) override
    {
        if (hasPad() && ! midiTagBounds().expanded (2).contains (e.getPosition()))
            editor.editPad (index);
    }

    void mouseMove (const juce::MouseEvent& e) override
    {
        const bool over = hasPad() && midiTagBounds().expanded (2).contains (e.getPosition());
        if (over != hoverTag) { hoverTag = over; repaint(); }
        setMouseCursor (over ? juce::MouseCursor::DraggingHandCursor : juce::MouseCursor::NormalCursor);
    }

    void mouseExit (const juce::MouseEvent&) override
    {
        if (hoverTag) { hoverTag = false; repaint(); }
    }

    void tick (int triggerCount)
    {
        const float before = flash;
        if (triggerCount != lastCount) { lastCount = triggerCount; flash = 1.0f; }
        else flash = flash > 0.02f ? flash * 0.8f : 0.0f;
        if (! juce::approximatelyEqual (before, flash))
            repaint();
    }

private:
    DrumkitCloneEditor& editor;
    const int index;
    int lastCount = 0;
    float flash = 0.0f;
    bool hoverTag = false, draggingTag = false;
};

//==============================================================================
/** Drag this onto the DAW's track area: one MIDI track per drum. */
class DrumkitCloneEditor::MidiDragHandle : public juce::Component, public juce::SettableTooltipClient
{
public:
    explicit MidiDragHandle (DrumkitCloneEditor& e) : editor (e)
    {
        setMouseCursor (juce::MouseCursor::DraggingHandCursor);
        setTooltip ("Drag onto your DAW's tracks: one MIDI track per drum (Kick, Snare, Hat...)");
    }

    void paint (juce::Graphics& g) override
    {
        auto area = getLocalBounds().toFloat().reduced (0.5f);
        const bool on = isEnabled();
        g.setColour (on ? (hover ? kAccent : kAccent.withAlpha (0.85f)) : kPanelLight);
        g.fillRoundedRectangle (area, 5.0f);

        auto content = area.reduced (10.0f, 0.0f);
        auto icon = content.removeFromLeft (16.0f).withSizeKeepingCentre (14.0f, 14.0f);
        g.setColour (on ? kBackground : kDim);
        for (int row = 0; row < 3; ++row)       // a tiny piano-roll
            g.fillRoundedRectangle (icon.getX() + (float) (row * 3), icon.getY() + (float) row * 5.0f, 8.0f, 3.0f, 1.0f);
        content.removeFromLeft (8.0f);
        g.setFont (uiFont (13.0f, true));
        g.drawText ("DRAG MIDI TO DAW", content, juce::Justification::centredLeft);
    }

    void mouseEnter (const juce::MouseEvent&) override  { hover = true; repaint(); }
    void mouseExit (const juce::MouseEvent&) override   { hover = false; repaint(); }

    void mouseDrag (const juce::MouseEvent& e) override
    {
        if (isEnabled() && e.getDistanceFromDragStart() > 6)
            editor.dragMidiOut (-1);
    }

    void mouseUp (const juce::MouseEvent& e) override
    {
        if (isEnabled() && ! e.mouseWasDraggedSinceMouseDown())
            editor.infoLabel.setText ("Hold and drag this onto your DAW's track area", juce::dontSendNotification);
    }

private:
    DrumkitCloneEditor& editor;
    bool hover = false;
};

//==============================================================================
/** Trim, fade and reverse one pad's sample. Shown over the pad grid. */
class DrumkitCloneEditor::SamplePanel : public juce::Component
{
public:
    explicit SamplePanel (DrumkitCloneEditor& e) : editor (e)
    {
        for (auto* b : { &playButton, &reverseButton, &replaceButton, &resetButton, &doneButton })
            addAndMakeVisible (*b);
        reverseButton.setClickingTogglesState (true);
        reverseButton.setColour (juce::TextButton::buttonOnColourId, kAccent);
        reverseButton.setColour (juce::TextButton::textColourOnId, kBackground);

        playButton.onClick = [this] { editor.processor.triggerPad (pad); };
        reverseButton.onClick = [this] { edit.reverse = reverseButton.getToggleState(); commit (true); };
        resetButton.onClick = [this] { edit = {}; commit (true); };
        doneButton.onClick = [this] { editor.editPad (-1); };
        replaceButton.onClick = [this] { editor.replacePadFromChooser (pad); };
        replaceButton.setTooltip ("Put your own one-shot on this pad (its hits and MIDI stay)");
        resetButton.setTooltip ("Back to the sample as it was found");

        auto setup = [this] (juce::Slider& s, juce::Label& l, const juce::String& text)
        {
            s.setSliderStyle (juce::Slider::LinearHorizontal);
            s.setTextBoxStyle (juce::Slider::TextBoxRight, false, 64, 18);
            s.setTextValueSuffix (" ms");
            s.setNumDecimalPlacesToDisplay (1);
            s.onValueChange = [this, &s] { sliderMoved (s); };
            s.onDragEnd = [this] { commit (true); };
            l.setText (text, juce::dontSendNotification);
            l.setFont (uiFont (11.0f, true));
            l.setInterceptsMouseClicks (false, false);
            addAndMakeVisible (s);
            addAndMakeVisible (l);
        };
        setup (startSlider, startLabel, "START");
        setup (endSlider, endLabel, "END");
        setup (fadeInSlider, fadeInLabel, "FADE IN");
        setup (fadeOutSlider, fadeOutLabel, "FADE OUT");
        setup (pitchSlider, pitchLabel, "PITCH");
        setup (stretchSlider, stretchLabel, "STRETCH");
        pitchSlider.setRange (-24.0, 24.0, 0.01);
        pitchSlider.setTextValueSuffix (" st");
        pitchSlider.setNumDecimalPlacesToDisplay (2);
        pitchSlider.setDoubleClickReturnValue (true, 0.0);
        pitchSlider.setTooltip ("Pitch shift that keeps the length (Tune below repitches like a classic sampler)");
        stretchSlider.setRange (25.0, 400.0, 0.1);
        stretchSlider.setSkewFactorFromMidPoint (100.0);
        stretchSlider.setTextValueSuffix (" %");
        stretchSlider.setNumDecimalPlacesToDisplay (1);
        stretchSlider.setDoubleClickReturnValue (true, 100.0);
        stretchSlider.setTooltip ("Time stretch that keeps the pitch; the attack stays tight");
    }

    int getPad() const     { return pad; }

    /** (Re)loads the pad from the kit; returns false if it no longer exists. */
    bool load (int newPad)
    {
        const auto kit = editor.kit;
        if (kit == nullptr || ! juce::isPositiveAndBelow (newPad, (int) kit->pads.size()))
            return false;

        const auto& p = kit->pads[(size_t) newPad];
        if (dragging != none && newPad == pad)
            return true;        // keep what is being dragged

        pad = newPad;
        edit = p.edit;
        sampleRate = p.sampleRate;
        lengthSeconds = p.original.getNumSamples() / p.sampleRate;

        // min/max envelope of the original, for drawing
        constexpr int points = 900;
        envMin.assign (points, 0.0f);
        envMax.assign (points, 0.0f);
        const int n = p.original.getNumSamples();
        for (int ch = 0; ch < p.original.getNumChannels(); ++ch)
        {
            const float* x = p.original.getReadPointer (ch);
            for (int i = 0; i < points; ++i)
            {
                const int a = (int) ((juce::int64) i * n / points), b = juce::jmax (a + 1, (int) ((juce::int64) (i + 1) * n / points));
                for (int k = a; k < juce::jmin (b, n); ++k)
                {
                    envMin[(size_t) i] = juce::jmin (envMin[(size_t) i], x[k]);
                    envMax[(size_t) i] = juce::jmax (envMax[(size_t) i], x[k]);
                }
            }
        }
        name = p.name;
        updateControls();
        repaint();
        return true;
    }

    void paint (juce::Graphics& g) override
    {
        const auto colour = padColour (pad);
        g.setColour (kPanel);
        g.fillRoundedRectangle (getLocalBounds().toFloat(), 8.0f);
        g.setColour (colour.withAlpha (0.6f));
        g.drawRoundedRectangle (getLocalBounds().toFloat().reduced (0.5f), 8.0f, 1.5f);

        g.setColour (colour);
        g.setFont (uiFont (15.0f, true));
        g.drawText ("PAD " + juce::String (pad + 1) + "  -  " + name.toUpperCase(), titleArea, juce::Justification::centredLeft);

        // waveform: drawn in playback order, so with Reverse on it is mirrored
        const auto w = waveArea.toFloat();
        g.setColour (kBackground);
        g.fillRoundedRectangle (w, 5.0f);

        const float x0 = xFor (dispStart()), x1 = xFor (dispEnd());
        const float midY = w.getCentreY(), half = w.getHeight() * 0.5f - 4.0f;
        const int points = (int) envMax.size();
        for (int px = 0; px < (int) w.getWidth(); ++px)
        {
            const float u = (float) px / w.getWidth();
            const int i = juce::jlimit (0, points - 1, (int) ((edit.reverse ? 1.0f - u : u) * (float) points));
            const float x = w.getX() + (float) px;
            const bool inside = x >= x0 && x <= x1;
            const float gainHere = inside ? fadeGainAt (x) : 1.0f;
            g.setColour (inside ? colour.withAlpha (0.35f + 0.65f * gainHere) : kDim.withAlpha (0.25f));
            const float top = midY - envMax[(size_t) i] * half * (inside ? gainHere : 1.0f);
            const float bottom = midY - envMin[(size_t) i] * half * (inside ? gainHere : 1.0f);
            g.fillRect (x, top, 1.0f, juce::jmax (1.0f, bottom - top));
        }

        // trimmed-off parts
        g.setColour (juce::Colours::black.withAlpha (0.45f));
        g.fillRect (juce::Rectangle<float> (w.getX(), w.getY(), x0 - w.getX(), w.getHeight()));
        g.fillRect (juce::Rectangle<float> (x1, w.getY(), w.getRight() - x1, w.getHeight()));

        // fade curves
        const float fi = xFor (dispStart() + edit.fadeIn / outScale());
        const float fo = xFor (dispEnd() - edit.fadeOut / outScale());
        juce::Path fades;
        fades.startNewSubPath (x0, w.getBottom() - 2.0f);
        for (int k = 1; k <= 24; ++k)
            fades.lineTo (x0 + (fi - x0) * (float) k / 24.0f, w.getBottom() - 2.0f - (w.getHeight() - 4.0f) * std::sin (juce::MathConstants<float>::halfPi * (float) k / 24.0f));
        fades.lineTo (fo, w.getY() + 2.0f);
        for (int k = 1; k <= 24; ++k)
            fades.lineTo (fo + (x1 - fo) * (float) k / 24.0f, w.getY() + 2.0f + (w.getHeight() - 4.0f) * (1.0f - std::cos (juce::MathConstants<float>::halfPi * (float) k / 24.0f)));
        g.setColour (kText.withAlpha (0.7f));
        g.strokePath (fades, juce::PathStrokeType (1.2f));

        // handles
        auto drawLine = [&] (float x, Handle h)
        {
            g.setColour (dragging == h || hover == h ? kText : kAccent);
            g.fillRect (x - 1.0f, w.getY(), 2.0f, w.getHeight());
            g.fillRoundedRectangle (x - 5.0f, w.getBottom() - 14.0f, 10.0f, 14.0f, 2.0f);
        };
        drawLine (x0, startHandle);
        drawLine (x1, endHandle);
        auto drawSquare = [&] (float x, Handle h)
        {
            g.setColour (dragging == h || hover == h ? kText : kAccent);
            g.fillRect (x - 5.0f, w.getY() + 1.0f, 10.0f, 10.0f);
        };
        drawSquare (fi, fadeInHandle);
        drawSquare (fo, fadeOutHandle);

        g.setFont (uiFont (11.0f));
        g.setColour (kDim);
        const double playedMs = juce::jmax (0.0f, edit.end - edit.start) * outScale() * 1000.0;
        g.drawText ("Plays " + juce::String (playedMs, 1) + " ms of " + juce::String (lengthSeconds * 1000.0, 1)
                        + " ms   -   drag the bars to trim, the squares to fade, click the waveform to play",
                    hintArea, juce::Justification::centredLeft);
    }

    void resized() override
    {
        auto r = getLocalBounds().reduced (12, 10);
        auto top = r.removeFromTop (28);
        doneButton.setBounds (top.removeFromRight (70).reduced (0, 2));
        top.removeFromRight (6);
        resetButton.setBounds (top.removeFromRight (70).reduced (0, 2));
        top.removeFromRight (6);
        replaceButton.setBounds (top.removeFromRight (92).reduced (0, 2));
        top.removeFromRight (6);
        reverseButton.setBounds (top.removeFromRight (84).reduced (0, 2));
        top.removeFromRight (6);
        playButton.setBounds (top.removeFromRight (64).reduced (0, 2));
        titleArea = top;

        auto controls = r.removeFromBottom (80);
        hintArea = r.removeFromBottom (20);
        r.removeFromTop (6);
        waveArea = r.reduced (6, 0);

        auto row1 = controls.removeFromTop (24);
        controls.removeFromTop (4);
        auto row2 = controls.removeFromTop (24);
        auto row3 = controls.withTrimmedTop (4);
        auto place = [] (juce::Rectangle<int> area, juce::Label& l, juce::Slider& s)
        {
            l.setBounds (area.removeFromLeft (70));
            s.setBounds (area.withTrimmedRight (12));
        };
        place (row1.removeFromLeft (row1.getWidth() / 2), startLabel, startSlider);
        place (row1, endLabel, endSlider);
        place (row2.removeFromLeft (row2.getWidth() / 2), fadeInLabel, fadeInSlider);
        place (row2, fadeOutLabel, fadeOutSlider);
        place (row3.removeFromLeft (row3.getWidth() / 2), pitchLabel, pitchSlider);
        place (row3, stretchLabel, stretchSlider);
    }

    void mouseMove (const juce::MouseEvent& e) override
    {
        const auto h = handleAt (e.position);
        if (h != hover) { hover = h; repaint(); }
        setMouseCursor (h == none ? (waveArea.contains (e.getPosition()) ? juce::MouseCursor::PointingHandCursor : juce::MouseCursor::NormalCursor)
                                  : juce::MouseCursor::LeftRightResizeCursor);
    }

    void mouseExit (const juce::MouseEvent&) override   { if (hover != none) { hover = none; repaint(); } }

    void mouseDown (const juce::MouseEvent& e) override
    {
        dragging = handleAt (e.position);
        if (dragging == none && waveArea.contains (e.getPosition()))
            editor.processor.triggerPad (pad);
    }

    void mouseDrag (const juce::MouseEvent& e) override
    {
        if (dragging == none)
            return;
        const float u = juce::jlimit (0.0f, 1.0f, (e.position.x - (float) waveArea.getX()) / (float) waveArea.getWidth());
        const float minSpan = (float) juce::jmin (1.0, 0.005 / lengthSeconds);
        const float len = outScale();
        float ds = dispStart(), de = dispEnd();
        switch (dragging)
        {
            case startHandle:   ds = juce::jlimit (0.0f, de - minSpan, u); break;
            case endHandle:     de = juce::jlimit (ds + minSpan, 1.0f, u); break;
            case fadeInHandle:  edit.fadeIn = juce::jlimit (0.0f, (de - ds) * len - edit.fadeOut, (u - ds) * len); break;
            case fadeOutHandle: edit.fadeOut = juce::jlimit (0.0f, (de - ds) * len - edit.fadeIn, (de - u) * len); break;
            case none: break;
        }
        setDisplayRange (ds, de);
        clampFades();
        updateControls();
        repaint();
    }

    void mouseUp (const juce::MouseEvent&) override
    {
        if (dragging != none)
        {
            dragging = none;
            commit (true);
        }
    }

private:
    enum Handle { none, startHandle, endHandle, fadeInHandle, fadeOutHandle };

    // display range: the trimmed region in playback order
    float dispStart() const  { return edit.reverse ? 1.0f - edit.end : edit.start; }
    float dispEnd() const    { return edit.reverse ? 1.0f - edit.start : edit.end; }
    void setDisplayRange (float ds, float de)
    {
        if (edit.reverse) { edit.start = 1.0f - de; edit.end = 1.0f - ds; }
        else              { edit.start = ds; edit.end = de; }
    }

    float xFor (float u) const   { return (float) waveArea.getX() + juce::jlimit (0.0f, 1.0f, u) * (float) waveArea.getWidth(); }

    float fadeGainAt (float x) const
    {
        const float t = (x - (float) waveArea.getX()) / (float) waveArea.getWidth();
        const float intoFade = (t - dispStart()) * outScale(), outOfFade = (dispEnd() - t) * outScale();
        float gain = 1.0f;
        if (edit.fadeIn > 0.0f && intoFade < edit.fadeIn)
            gain *= std::sin (juce::MathConstants<float>::halfPi * juce::jlimit (0.0f, 1.0f, intoFade / edit.fadeIn));
        if (edit.fadeOut > 0.0f && outOfFade < edit.fadeOut)
            gain *= std::sin (juce::MathConstants<float>::halfPi * juce::jlimit (0.0f, 1.0f, outOfFade / edit.fadeOut));
        return gain;
    }

    Handle handleAt (juce::Point<float> p) const
    {
        const auto w = waveArea.toFloat().expanded (0.0f, 4.0f);
        if (! w.contains (p))
            return none;
        const float fi = xFor (dispStart() + edit.fadeIn / outScale());
        const float fo = xFor (dispEnd() - edit.fadeOut / outScale());
        if (p.y < w.getY() + 18.0f)
        {
            if (std::abs (p.x - fo) < 7.0f) return fadeOutHandle;
            if (std::abs (p.x - fi) < 7.0f) return fadeInHandle;
        }
        if (std::abs (p.x - xFor (dispEnd())) < 7.0f) return endHandle;
        if (std::abs (p.x - xFor (dispStart())) < 7.0f) return startHandle;
        return none;
    }

    /** seconds of played audio per unit of the waveform's width (the stretch changes it) */
    float outScale() const   { return (float) lengthSeconds * edit.stretch; }

    void clampFades()
    {
        const float span = juce::jmax (0.0f, edit.end - edit.start) * outScale();
        edit.fadeIn = juce::jlimit (0.0f, span, edit.fadeIn);
        edit.fadeOut = juce::jlimit (0.0f, span - edit.fadeIn, edit.fadeOut);
    }

    void updateControls()
    {
        const double ms = lengthSeconds * 1000.0;
        const float span = juce::jmax (0.0f, edit.end - edit.start) * outScale() * 1000.0f;
        startSlider.setRange (0.0, juce::jmax (1.0, ms), 0.1);
        endSlider.setRange (0.0, juce::jmax (1.0, ms), 0.1);
        fadeInSlider.setRange (0.0, juce::jmax (1.0, ms * edit.stretch), 0.1);
        fadeOutSlider.setRange (0.0, juce::jmax (1.0, ms * edit.stretch), 0.1);
        pitchSlider.setValue (edit.pitch, juce::dontSendNotification);
        stretchSlider.setValue (edit.stretch * 100.0, juce::dontSendNotification);
        // the sliders show the played region in playback order
        startSlider.setValue (dispStart() * ms, juce::dontSendNotification);
        endSlider.setValue (dispEnd() * ms, juce::dontSendNotification);
        fadeInSlider.setValue (juce::jmin (span, edit.fadeIn * 1000.0f), juce::dontSendNotification);
        fadeOutSlider.setValue (juce::jmin (span, edit.fadeOut * 1000.0f), juce::dontSendNotification);
        reverseButton.setToggleState (edit.reverse, juce::dontSendNotification);
        resetButton.setEnabled (! edit.isDefault());
    }

    void sliderMoved (juce::Slider& s)
    {
        const float ms = (float) (lengthSeconds * 1000.0);
        const float minSpan = juce::jmin (1.0f, 5.0f / ms);
        float ds = dispStart(), de = dispEnd();
        if (&s == &startSlider)        ds = juce::jlimit (0.0f, de - minSpan, (float) s.getValue() / ms);
        else if (&s == &endSlider)     de = juce::jlimit (ds + minSpan, 1.0f, (float) s.getValue() / ms);
        else if (&s == &fadeInSlider)  edit.fadeIn = (float) s.getValue() / 1000.0f;
        else if (&s == &fadeOutSlider) edit.fadeOut = (float) s.getValue() / 1000.0f;
        else if (&s == &pitchSlider)   edit.pitch = (float) s.getValue();
        else if (&s == &stretchSlider)
        {
            // fades keep their place on the waveform when the length changes
            const float ratio = (float) s.getValue() / 100.0f / edit.stretch;
            edit.stretch = (float) s.getValue() / 100.0f;
            edit.fadeIn *= ratio;
            edit.fadeOut *= ratio;
        }
        setDisplayRange (ds, de);
        clampFades();
        repaint();
        if (! s.isMouseButtonDown())
            commit (false);     // typed values apply straight away; drags apply on release
    }

    void commit (bool play)
    {
        updateControls();
        editor.processor.applyPadEdit (pad, edit);
        if (play)
            editor.processor.triggerPad (pad);
        repaint();
    }

    DrumkitCloneEditor& editor;
    int pad = 0;
    juce::String name;
    dkc::SampleEdit edit;
    double sampleRate = 44100.0, lengthSeconds = 1.0;
    std::vector<float> envMin, envMax;
    Handle dragging = none, hover = none;
    juce::Rectangle<int> titleArea, waveArea, hintArea;

    juce::TextButton playButton { "Play" }, reverseButton { "Reverse" }, replaceButton { "Replace..." },
                     resetButton { "Reset" }, doneButton { "Done" };
    juce::Slider startSlider, endSlider, fadeInSlider, fadeOutSlider, pitchSlider, stretchSlider;
    juce::Label startLabel, endLabel, fadeInLabel, fadeOutLabel, pitchLabel, stretchLabel;
};


//==============================================================================
juce::Colour DrumkitCloneEditor::padColour (int pad)
{
    static const juce::uint32 palette[] = { 0xffff6b5e, 0xffffb347, 0xffffe066, 0xff8fe07a, 0xff4fd6c4, 0xff5ab8ff, 0xff8c8cff, 0xffd08cff,
                                            0xffff8fc7, 0xffff8a5c, 0xffc9e265, 0xff5fe0a0, 0xff62c7e8, 0xff7da2ff, 0xffb399ff, 0xfff09ae0 };
    return juce::Colour (palette[(size_t) juce::jlimit (0, 15, pad)]);
}

DrumkitCloneEditor::DrumkitCloneEditor (DrumkitCloneProcessor& p)
    : AudioProcessorEditor (p), processor (p), look (std::make_unique<Look>())
{
    setLookAndFeel (look.get());

    overview = std::make_unique<Overview> (*this);
    addAndMakeVisible (*overview);

    for (int i = 0; i < kMaxPads; ++i)
        addAndMakeVisible (pads.add (new PadButton (*this, i)));

    midiHandle = std::make_unique<MidiDragHandle> (*this);
    addAndMakeVisible (*midiHandle);

    samplePanel = std::make_unique<SamplePanel> (*this);
    addChildComponent (*samplePanel);

    grooveView = std::make_unique<GrooveView> (processor, [] (int pad) { return padColour (pad); });
    addChildComponent (*grooveView);
    for (auto* t : { &padsTab, &grooveTab })
    {
        addAndMakeVisible (*t);
        t->setRadioGroupId (1001);
        t->setClickingTogglesState (true);
        t->setColour (juce::TextButton::buttonOnColourId, kAccent);
        t->setColour (juce::TextButton::textColourOnId, kBackground);
    }
    padsTab.setToggleState (true, juce::dontSendNotification);
    padsTab.setConnectedEdges (juce::Button::ConnectedOnRight);
    grooveTab.setConnectedEdges (juce::Button::ConnectedOnLeft);
    padsTab.onClick = [this] { showGroove (false); };
    grooveTab.onClick = [this] { showGroove (true); };
    grooveTab.setTooltip ("Step sequencer: the loop's groove, swing, rolls, and new grooves at the roll of a dice");
    addAndMakeVisible (editButton);
    editButton.onClick = [this] { editPad (samplePanel->isVisible() ? -1 : selectedPad); };
    editButton.setTooltip ("Trim, fade, reverse or replace this pad's sample (or double-click the pad)");

    for (auto* b : { &loadButton, &exportButton, &reanalyseButton })
        addAndMakeVisible (*b);
    exportButton.setTooltip ("Save every pad as a WAV, plus the MIDI pattern (one file per drum and a multi-track file)");
    loadButton.onClick = [this] { chooseFile(); };
    exportButton.onClick = [this] { exportKit(); };
    reanalyseButton.onClick = [this] { processor.reanalyse(); };
    reanalyseButton.setTooltip ("Analyze the same file again with the current Sensitivity and Separation");

    auto setupLabel = [this] (juce::Label& l, const juce::String& text)
    {
        l.setText (text, juce::dontSendNotification);
        l.setFont (uiFont (11.0f, true));
        l.setJustificationType (juce::Justification::centredLeft);
        l.setInterceptsMouseClicks (false, false);
        addAndMakeVisible (l);
    };
    auto setupSlider = [this] (juce::Slider& s)
    {
        s.setSliderStyle (juce::Slider::LinearHorizontal);
        s.setTextBoxStyle (juce::Slider::TextBoxRight, false, 62, 18);
        addAndMakeVisible (s);
    };

    setupLabel (sensitivityLabel, "SENSITIVITY");
    setupLabel (separationLabel, "SEPARATION");
    setupLabel (gainLabel, "GAIN");
    setupLabel (tuneLabel, "TUNE");
    setupLabel (panLabel, "PAN");
    setupLabel (masterLabel, "MASTER");
    setupLabel (bpmLabel, "BPM");
    setupLabel (aiLabel, "AI ISOLATION");
    aiBox.addItemList ({ "Auto", "On", "Off" }, 1);
    aiBox.setSelectedItemIndex (processor.aiIsolation.load(), juce::dontSendNotification);
    aiBox.onChange = [this] { processor.aiIsolation.store (aiBox.getSelectedItemIndex()); };
    aiBox.setTooltip ("AI drum isolation pulls the drums out of a full mix before the kit is made.\n"
                      "Auto: on for songs, skipped for material that is already just drums. Takes effect on the next analysis.");
    addAndMakeVisible (aiBox);
    setupLabel (quantizeLabel, "QUANTIZE");
    setupLabel (noteMapLabel, "NOTES");
    setupLabel (layoutLabel, "FILES");

    bpm.setSliderStyle (juce::Slider::IncDecButtons);
    bpm.setTextBoxStyle (juce::Slider::TextBoxLeft, false, 52, 22);
    bpm.setRange (40.0, 300.0, 0.01);
    bpm.setNumDecimalPlacesToDisplay (1);
    bpm.setIncDecButtonsMode (juce::Slider::incDecButtonsDraggable_Vertical);
    bpm.onValueChange = [this] { processor.setMidiTempo (bpm.getValue()); if (grooveView != nullptr) grooveView->refresh(); };
    addAndMakeVisible (bpm);

    quantizeBox.addItemList ({ "Off", "1/8", "1/16", "1/32" }, 1);
    quantizeBox.onChange = [this]
    {
        static const int steps[] = { 0, 2, 4, 8 };
        processor.midiQuantize.store (steps[juce::jlimit (0, 3, quantizeBox.getSelectedItemIndex())]);
    };
    quantizeBox.setTooltip ("Snap the MIDI notes to a grid (Off keeps the original groove)");
    noteMapBox.addItemList ({ "Pads (C1 up)", "GM drums" }, 1);
    noteMapBox.onChange = [this] { processor.midiNoteMap.store (noteMapBox.getSelectedItemIndex()); };
    noteMapBox.setTooltip ("Pads: plays Drumkit Clone. GM drums: Kick 36, Snare 38, Hat 42... for any drum plugin");
    layoutBox.addItemList ({ "One per drum", "Multi-track" }, 1);
    layoutBox.onChange = [this] { processor.midiLayout.store (layoutBox.getSelectedItemIndex()); };
    layoutBox.setTooltip ("One per drum: a .mid per drum, each lands on its own track. Multi-track: one Type 1 .mid file");
    for (auto* c : { &quantizeBox, &noteMapBox, &layoutBox })
        addAndMakeVisible (*c);
    setupLabel (selectedLabel, {});
    setupLabel (infoLabel, {});
    selectedLabel.setFont (uiFont (14.0f, true));
    infoLabel.setFont (uiFont (12.5f));
    infoLabel.setJustificationType (juce::Justification::centredRight);

    for (auto* s : { &sensitivity, &separation, &gain, &tune, &pan, &master })
        setupSlider (*s);

    for (auto* s : { &sensitivity, &separation })
    {
        s->setRange (0.0, 100.0, 1.0);
        s->setTextValueSuffix (" %");
        s->setDoubleClickReturnValue (true, 50.0);
    }
    sensitivity.setValue (processor.sensitivity.load() * 100.0, juce::dontSendNotification);
    separation.setValue (processor.separation.load() * 100.0, juce::dontSendNotification);
    sensitivity.onValueChange = [this] { processor.sensitivity.store ((float) sensitivity.getValue() / 100.0f); };
    separation.onValueChange = [this] { processor.separation.store ((float) separation.getValue() / 100.0f); };
    sensitivity.setTooltip ("Higher finds quieter hits");
    separation.setTooltip ("Higher splits similar sounds onto more pads");

    masterAttachment = std::make_unique<juce::AudioProcessorValueTreeState::SliderAttachment> (processor.apvts, "master", master);

    processor.addChangeListener (this);
    setResizable (true, true);
    setResizeLimits (700, 620, 1400, 1150);
    setSize (840, 740);

    refresh();
    selectPad (0);
    startTimerHz (30);
}

DrumkitCloneEditor::~DrumkitCloneEditor()
{
    processor.removeChangeListener (this);
    setLookAndFeel (nullptr);
}

//==============================================================================
void DrumkitCloneEditor::paint (juce::Graphics& g)
{
    g.fillAll (kBackground);
    g.setColour (kText);
    g.setFont (uiFont (19.0f, true));
    g.drawText ("DRUMKIT", 16, 12, 90, 28, juce::Justification::centredLeft);
    g.setColour (kAccent);
    g.drawText ("CLONE", 104, 12, 80, 28, juce::Justification::centredLeft);
}

void DrumkitCloneEditor::resized()
{
    auto area = getLocalBounds().reduced (14, 10);

    auto header = area.removeFromTop (32);
    header.removeFromLeft (180);
    exportButton.setBounds (header.removeFromRight (118).reduced (0, 2));
    header.removeFromRight (8);
    loadButton.setBounds (header.removeFromRight (118).reduced (0, 2));
    header.removeFromRight (12);
    infoLabel.setBounds (header);

    area.removeFromTop (8);
    overview->setBounds (area.removeFromTop (juce::jmax (90, area.getHeight() / 5)));
    area.removeFromTop (8);

    auto row = [] (juce::Rectangle<int> r, juce::Label& label, juce::Slider& slider)
    {
        label.setBounds (r.removeFromLeft (84));
        slider.setBounds (r);
    };

    auto analysisRow = area.removeFromTop (26);
    reanalyseButton.setBounds (analysisRow.removeFromRight (100).reduced (0, 1));
    analysisRow.removeFromRight (10);
    aiBox.setBounds (analysisRow.removeFromRight (78).reduced (0, 2));
    aiLabel.setBounds (analysisRow.removeFromRight (96));
    analysisRow.removeFromRight (10);
    row (analysisRow.removeFromLeft (analysisRow.getWidth() / 2).withTrimmedRight (10), sensitivityLabel, sensitivity);
    row (analysisRow, separationLabel, separation);
    area.removeFromTop (8);

    auto midiRow = area.removeFromTop (28);
    midiHandle->setBounds (midiRow.removeFromLeft (176));
    midiRow.removeFromLeft (16);
    const int unit = midiRow.getWidth() / 4;
    auto option = [unit, &midiRow] (juce::Label& label, juce::Component& c, int labelWidth)
    {
        auto r = midiRow.removeFromLeft (unit);
        label.setBounds (r.removeFromLeft (labelWidth));
        c.setBounds (r.withTrimmedRight (10).reduced (0, 2));
    };
    option (bpmLabel, bpm, 34);
    option (quantizeLabel, quantizeBox, 68);
    option (noteMapLabel, noteMapBox, 48);
    option (layoutLabel, layoutBox, 42);
    area.removeFromTop (8);

    auto tabs = area.removeFromTop (24);
    padsTab.setBounds (tabs.removeFromLeft (84));
    grooveTab.setBounds (tabs.removeFromLeft (84));
    area.removeFromTop (6);

    auto padRow = area.removeFromBottom (58);
    auto labelRow = padRow.removeFromTop (24);
    editButton.setBounds (labelRow.removeFromRight (110).reduced (0, 1));
    selectedLabel.setBounds (labelRow);
    padRow.removeFromTop (4);
    const int w = padRow.getWidth() / 4;
    auto cell = [] (juce::Rectangle<int> r, juce::Label& label, juce::Slider& slider)
    {
        label.setBounds (r.removeFromLeft (52));
        slider.setBounds (r.withTrimmedRight (10));
    };
    cell (padRow.removeFromLeft (w), gainLabel, gain);
    cell (padRow.removeFromLeft (w), tuneLabel, tune);
    cell (padRow.removeFromLeft (w), panLabel, pan);
    cell (padRow, masterLabel, master);
    area.removeFromBottom (6);

    // 4x4 grid, pad 1 bottom-left like a drum machine
    const int cw = area.getWidth() / 4, ch = area.getHeight() / 4;
    for (int i = 0; i < kMaxPads; ++i)
        pads[i]->setBounds (area.getX() + (i % 4) * cw, area.getY() + (3 - i / 4) * ch, cw, ch);
    padArea = area;
    samplePanel->setBounds (area.reduced (3));
    grooveView->setBounds (area.reduced (3));
}

//==============================================================================
void DrumkitCloneEditor::refresh()
{
    kit = processor.getKit();
    const bool hasKit = kit != nullptr && ! kit->pads.empty();

    if (hasKit)
        infoLabel.setText (kit->sourceName + "  -  " + juce::String (kit->totalHits) + " hits  -  "
                           + juce::String ((int) kit->pads.size()) + " pads", juce::dontSendNotification);
    else
        infoLabel.setText ({}, juce::dontSendNotification);

    exportButton.setEnabled (hasKit);
    if (grooveView != nullptr)
        grooveView->refresh();
    aiBox.setSelectedItemIndex (processor.aiIsolation.load(), juce::dontSendNotification);
    if (hasKit && kit->isolation == dkc::Isolation::isolated)
        infoLabel.setText (infoLabel.getText() + "  -  AI-isolated", juce::dontSendNotification);
    else if (hasKit && kit->isolation == dkc::Isolation::unavailable)
        infoLabel.setText (infoLabel.getText() + "  -  AI model missing", juce::dontSendNotification);
    if (samplePanel->isVisible() && ! samplePanel->load (samplePanel->getPad()))
        editPad (-1);
    midiHandle->setEnabled (hasKit);
    for (auto* c : std::initializer_list<juce::Component*> { &bpm, &quantizeBox, &noteMapBox, &layoutBox })
        c->setEnabled (hasKit);
    bpm.setValue (processor.getMidiBpm(), juce::dontSendNotification);
    bpm.setTooltip (hasKit ? "Tempo the MIDI is written at. Detected: " + juce::String (kit->bpm, 1) + " BPM" : juce::String());
    {
        const int q = processor.midiQuantize.load();
        quantizeBox.setSelectedItemIndex (q == 2 ? 1 : q == 4 ? 2 : q == 8 ? 3 : 0, juce::dontSendNotification);
        noteMapBox.setSelectedItemIndex (processor.midiNoteMap.load(), juce::dontSendNotification);
        layoutBox.setSelectedItemIndex (processor.midiLayout.load(), juce::dontSendNotification);
    }
    reanalyseButton.setEnabled (processor.canReanalyse() && ! processor.isAnalysing());
    sensitivity.setValue (processor.sensitivity.load() * 100.0, juce::dontSendNotification);
    separation.setValue (processor.separation.load() * 100.0, juce::dontSendNotification);

    selectPad (hasKit ? juce::jlimit (0, (int) kit->pads.size() - 1, selectedPad) : 0);
    repaint();
}

void DrumkitCloneEditor::selectPad (int pad)
{
    selectedPad = juce::jlimit (0, kMaxPads - 1, pad);
    const bool filled = kit != nullptr && selectedPad < (int) kit->pads.size();

    gainAttachment.reset();
    tuneAttachment.reset();
    panAttachment.reset();
    using Attachment = juce::AudioProcessorValueTreeState::SliderAttachment;
    gainAttachment = std::make_unique<Attachment> (processor.apvts, DrumkitCloneProcessor::gainId (selectedPad), gain);
    tuneAttachment = std::make_unique<Attachment> (processor.apvts, DrumkitCloneProcessor::tuneId (selectedPad), tune);
    panAttachment = std::make_unique<Attachment> (processor.apvts, DrumkitCloneProcessor::panId (selectedPad), pan);

    for (auto* s : { &gain, &tune, &pan })
        s->setEnabled (filled);
    editButton.setEnabled (filled || samplePanel->isVisible());

    const auto note = juce::MidiMessage::getMidiNoteName (DrumkitCloneProcessor::firstNote + selectedPad, true, true, 3);
    selectedLabel.setText (filled ? "PAD " + juce::String (selectedPad + 1) + "  -  " + kit->pads[(size_t) selectedPad].name.toUpperCase()
                                        + "  -  " + note + "   (double-click to edit, drag for WAV, MIDI tag for notes)"
                                  : juce::String ("PAD " + juce::String (selectedPad + 1) + "  -  empty"),
                           juce::dontSendNotification);
    selectedLabel.setColour (juce::Label::textColourId, filled ? padColour (selectedPad) : kDim);
    repaint();
}

void DrumkitCloneEditor::padPressed (int pad)
{
    selectPad (pad);
    processor.triggerPad (pad);
}

void DrumkitCloneEditor::padDraggedOut (int pad)
{
    if (draggingOut || kit == nullptr || pad >= (int) kit->pads.size())
        return;

    const auto& sample = kit->pads[(size_t) pad];
    auto folder = juce::File::getSpecialLocation (juce::File::tempDirectory).getChildFile ("Drumkit Clone");
    folder.createDirectory();
    const auto file = folder.getChildFile (juce::File::createLegalFileName (kit->sourceName + " - " + sample.name + ".wav"));
    if (! DrumkitCloneProcessor::writeWav (sample, file))
        return;

    draggingOut = true;
    juce::Component::SafePointer<DrumkitCloneEditor> safe (this);
    if (! performExternalDragDropOfFiles ({ file.getFullPathName() }, false, this,
                                          [safe] { if (safe != nullptr) safe->draggingOut = false; }))
        draggingOut = false;
}

void DrumkitCloneEditor::dragMidiOut (int pad)
{
    if (draggingOut || kit == nullptr || kit->pads.empty())
        return;

    const auto files = processor.writeMidiForDrag (pad);
    if (files.isEmpty())
    {
        infoLabel.setText ("Couldn't write the MIDI files", juce::dontSendNotification);
        return;
    }

    draggingOut = true;
    juce::Component::SafePointer<DrumkitCloneEditor> safe (this);
    if (! performExternalDragDropOfFiles (files, false, this, [safe] { if (safe != nullptr) safe->draggingOut = false; }))
        draggingOut = false;
}

void DrumkitCloneEditor::chooseFile()
{
    chooser = std::make_unique<juce::FileChooser> ("Choose a loop, one-shot or song", juce::File(), kAudioWildcard);
    chooser->launchAsync (juce::FileBrowserComponent::openMode | juce::FileBrowserComponent::canSelectFiles,
                          [this] (const juce::FileChooser& fc)
                          {
                              if (fc.getResult().existsAsFile())
                                  processor.loadFile (fc.getResult());
                          });
}

void DrumkitCloneEditor::exportKit()
{
    if (kit == nullptr || kit->pads.empty())
        return;

    chooser = std::make_unique<juce::FileChooser> ("Choose where to save the kit folder",
                                                   juce::File::getSpecialLocation (juce::File::userMusicDirectory));
    chooser->launchAsync (juce::FileBrowserComponent::openMode | juce::FileBrowserComponent::canSelectDirectories,
                          [this] (const juce::FileChooser& fc)
                          {
                              const auto dir = fc.getResult();
                              if (dir == juce::File() || kit == nullptr)
                                  return;
                              const auto folder = dir.getChildFile (juce::File::createLegalFileName (kit->sourceName + " Kit"));
                              juce::String error;
                              const bool ok = processor.exportKit (folder, error);
                              infoLabel.setText (ok ? "Saved to " + folder.getFullPathName() : error, juce::dontSendNotification);
                          });
}

//==============================================================================
bool DrumkitCloneEditor::isInterestedInFileDrag (const juce::StringArray& files)
{
    if (draggingOut)
        return false;
    for (auto& f : files)
        if (juce::File (f).hasFileExtension ("wav;aif;aiff;flac;ogg;mp3;m4a;aac;wma;bwf"))
            return true;
    return false;
}

void DrumkitCloneEditor::fileDragEnter (const juce::StringArray&, int, int)    { fileHover = true; repaint(); }
void DrumkitCloneEditor::fileDragExit (const juce::StringArray&)               { fileHover = false; repaint(); }

void DrumkitCloneEditor::filesDropped (const juce::StringArray& files, int x, int y)
{
    fileHover = false;
    juce::File file;
    for (auto& f : files)
        if (juce::File (f).existsAsFile()) { file = juce::File (f); break; }

    if (file.existsAsFile())
    {
        // dropped on a pad: that pad's sound is replaced, the rest of the kit stays
        int target = -1;
        if (! samplePanel->isVisible())
            for (int i = 0; i < pads.size(); ++i)
                if (pads[i]->getBounds().contains (x, y))
                    target = i;

        if (target >= 0)
        {
            juce::String error;
            if (processor.replacePadSample (target, file, error))
            {
                const auto k = processor.getKit();
                selectPad (k != nullptr ? juce::jmin (target, (int) k->pads.size() - 1) : 0);
            }
            else
            {
                infoLabel.setText (error, juce::dontSendNotification);
            }
        }
        else
        {
            processor.loadFile (file);
        }
    }
    repaint();
}

void DrumkitCloneEditor::showGroove (bool show)
{
    if (show)
        editPad (-1);
    padsTab.setToggleState (! show, juce::dontSendNotification);
    grooveTab.setToggleState (show, juce::dontSendNotification);
    grooveView->setVisible (show);
    for (auto* pad : pads)
        pad->setVisible (! show);
    if (show)
    {
        grooveView->refresh();
        grooveView->toFront (false);
    }
}

void DrumkitCloneEditor::editPad (int pad)
{
    if (pad >= 0 && grooveView->isVisible())
        showGroove (false);
    if (pad >= 0 && samplePanel->load (pad))
    {
        selectPad (pad);
        samplePanel->setVisible (true);
        samplePanel->toFront (false);
        editButton.setButtonText ("Close editor");
    }
    else
    {
        samplePanel->setVisible (false);
        editButton.setButtonText ("Edit sample");
    }
}

void DrumkitCloneEditor::replacePadFromChooser (int pad)
{
    chooser = std::make_unique<juce::FileChooser> ("Choose a one-shot for pad " + juce::String (pad + 1), juce::File(), kAudioWildcard);
    chooser->launchAsync (juce::FileBrowserComponent::openMode | juce::FileBrowserComponent::canSelectFiles,
                          [this, pad] (const juce::FileChooser& fc)
                          {
                              if (! fc.getResult().existsAsFile())
                                  return;
                              juce::String error;
                              if (! processor.replacePadSample (pad, fc.getResult(), error))
                                  infoLabel.setText (error, juce::dontSendNotification);
                          });
}

void DrumkitCloneEditor::changeListenerCallback (juce::ChangeBroadcaster*)     { refresh(); }

void DrumkitCloneEditor::timerCallback()
{
    if (grooveView->isVisible())
        grooveView->tick();
    for (int i = 0; i < pads.size(); ++i)
        pads[i]->tick (processor.getPadTriggerCount (i));

    const bool analysing = processor.isAnalysing();
    if (analysing)
        overview->repaint();
    if (analysing != wasAnalysing)
    {
        wasAnalysing = analysing;
        refresh();
    }
}
