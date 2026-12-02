#include "GrooveView.h"

using namespace dkc;

namespace
{
const juce::Colour kBackground (0xff14161a), kPanel (0xff1d2026), kPanelLight (0xff2a2e37),
                   kText (0xffe8eaee), kDim (0xff8a909c), kAccent (0xffffb347);

juce::Font font (float size, bool bold = false)
{
    return juce::Font (juce::FontOptions (size, bold ? juce::Font::bold : juce::Font::plain));
}

constexpr int nameWidth = 92;
}

//==============================================================================
class GrooveView::DragHandle : public juce::Component, public juce::SettableTooltipClient
{
public:
    explicit DragHandle (GrooveView& v) : view (v)
    {
        setMouseCursor (juce::MouseCursor::DraggingHandCursor);
        setTooltip ("Drag onto your DAW's tracks: the groove as MIDI, one track per drum (swing and rolls included)");
    }

    void paint (juce::Graphics& g) override
    {
        const bool on = isEnabled();
        g.setColour (on ? (isMouseOver() ? kAccent : kAccent.withAlpha (0.85f)) : kPanelLight);
        g.fillRoundedRectangle (getLocalBounds().toFloat().reduced (0.5f), 5.0f);
        g.setColour (on ? kBackground : kDim);
        g.setFont (font (12.5f, true));
        g.drawText ("DRAG GROOVE MIDI", getLocalBounds(), juce::Justification::centred);
    }

    void mouseEnter (const juce::MouseEvent&) override   { repaint(); }
    void mouseExit (const juce::MouseEvent&) override    { repaint(); }

    void mouseDrag (const juce::MouseEvent& e) override
    {
        if (! isEnabled() || busy || e.getDistanceFromDragStart() < 6)
            return;
        const auto files = view.processor.writeGrooveMidiForDrag();
        if (files.isEmpty())
            return;
        busy = true;
        juce::Component::SafePointer<DragHandle> safe (this);
        if (! juce::DragAndDropContainer::performExternalDragDropOfFiles (files, false, this, [safe] { if (safe != nullptr) safe->busy = false; }))
            busy = false;
    }

private:
    GrooveView& view;
    bool busy = false;
};

//==============================================================================
GrooveView::GrooveView (DrumkitCloneProcessor& p, std::function<juce::Colour (int)> colours)
    : processor (p), padColour (std::move (colours))
{
    for (auto* b : { &previewButton, &syncButton, &rollButton, &originalButton, &clearButton })
        addAndMakeVisible (*b);

    for (auto* b : { &previewButton, &syncButton })
    {
        b->setClickingTogglesState (true);
        b->setColour (juce::TextButton::buttonOnColourId, kAccent);
        b->setColour (juce::TextButton::textColourOnId, kBackground);
    }
    rollButton.setColour (juce::TextButton::buttonColourId, kAccent.withAlpha (0.25f));

    previewButton.setTooltip ("Play the groove on its own (at the BPM above, or the DAW's tempo)");
    syncButton.setTooltip ("Play the groove whenever the DAW plays, locked to its bars");
    rollButton.setTooltip ("Make a new groove from this kit, based on the one found in the loop");
    originalButton.setTooltip ("Back to the groove found in the loop");
    previewButton.onClick = [this] { processor.setGroovePreview (previewButton.getToggleState()); };
    syncButton.onClick = [this] { processor.grooveSync.store (syncButton.getToggleState()); };
    rollButton.onClick = [this] { processor.rollNewGroove(); refresh(); };
    originalButton.onClick = [this] { processor.restoreOriginalGroove(); refresh(); };
    clearButton.onClick = [this]
    {
        Groove empty;
        empty.length = groove.length;
        groove = empty;
        push();
    };

    auto setupLabel = [this] (juce::Label& l, const juce::String& text)
    {
        l.setText (text, juce::dontSendNotification);
        l.setFont (font (11.0f, true));
        l.setColour (juce::Label::textColourId, kDim);
        l.setInterceptsMouseClicks (false, false);
        addAndMakeVisible (l);
    };
    setupLabel (swingLabel, "SWING");
    setupLabel (variationLabel, "VARIATION");
    setupLabel (rollsLabel, "ROLLS");
    setupLabel (lengthLabel, "LENGTH");

    for (auto* s : { &swing, &variation, &rolls })
    {
        s->setSliderStyle (juce::Slider::LinearHorizontal);
        s->setTextBoxStyle (juce::Slider::TextBoxRight, false, 52, 18);
        addAndMakeVisible (*s);
    }
    swingAttachment = std::make_unique<juce::AudioProcessorValueTreeState::SliderAttachment> (processor.apvts, "swing", swing);
    swing.setTextValueSuffix (" %");
    swing.setTooltip ("50 % is straight; 58 % a light shuffle; 66 % triplet swing; 75 % hard");
    swing.onValueChange = [this] { repaint (grid); };

    for (auto* s : { &variation, &rolls })
    {
        s->setRange (0.0, 100.0, 1.0);
        s->setTextValueSuffix (" %");
    }
    variation.setTooltip ("How far a new groove moves away from the one in the loop");
    rolls.setTooltip ("How many drum rolls a new groove gets: snare/tom rolls into the next bar, hi-hat ratchets");
    variation.onValueChange = [this] { processor.grooveVariation.store ((float) variation.getValue() / 100.0f); };
    rolls.onValueChange = [this] { processor.grooveRolls.store ((float) rolls.getValue() / 100.0f); };

    lengthBox.addItemList ({ "1 bar", "2 bars" }, 1);
    lengthBox.onChange = [this] { processor.setGrooveLength (lengthBox.getSelectedItemIndex() == 1 ? 32 : 16); refresh(); };
    addAndMakeVisible (lengthBox);

    dragHandle = std::make_unique<DragHandle> (*this);
    addAndMakeVisible (*dragHandle);

    refresh();
}

GrooveView::~GrooveView() = default;

void GrooveView::refresh()
{
    kit = processor.getKit();
    groove = processor.getGroove();
    const bool hasKit = kit != nullptr && ! kit->pads.empty();

    previewButton.setToggleState (processor.isGroovePreviewing(), juce::dontSendNotification);
    syncButton.setToggleState (processor.grooveSync.load(), juce::dontSendNotification);
    variation.setValue (processor.grooveVariation.load() * 100.0, juce::dontSendNotification);
    rolls.setValue (processor.grooveRolls.load() * 100.0, juce::dontSendNotification);
    lengthBox.setSelectedItemIndex (groove.length == 32 ? 1 : 0, juce::dontSendNotification);
    for (auto* c : std::initializer_list<juce::Component*> { &rollButton, &originalButton, &clearButton, dragHandle.get(), &previewButton })
        c->setEnabled (hasKit);
    originalButton.setEnabled (hasKit && ! (groove == processor.getOriginalGroove()));
    dragHandle->setEnabled (hasKit && ! groove.isEmpty());
    repaint();
}

void GrooveView::tick()
{
    const int step = processor.getGrooveStep();
    if (step != shownStep)
    {
        shownStep = step;
        repaint (grid);
    }
    if (previewButton.getToggleState() != processor.isGroovePreviewing())
        previewButton.setToggleState (processor.isGroovePreviewing(), juce::dontSendNotification);
}

void GrooveView::push()
{
    processor.setGroove (groove);
    originalButton.setEnabled (! (groove == processor.getOriginalGroove()));
    dragHandle->setEnabled (kit != nullptr && ! groove.isEmpty());
    repaint (grid);
}

//==============================================================================
void GrooveView::resized()
{
    auto r = getLocalBounds().reduced (10, 8);

    auto row1 = r.removeFromTop (26);
    previewButton.setBounds (row1.removeFromLeft (84).reduced (0, 1));
    row1.removeFromLeft (6);
    syncButton.setBounds (row1.removeFromLeft (108).reduced (0, 1));
    row1.removeFromLeft (14);
    dragHandle->setBounds (row1.removeFromRight (156).reduced (0, 1));
    row1.removeFromRight (14);
    lengthBox.setBounds (row1.removeFromRight (82).reduced (0, 2));
    lengthLabel.setBounds (row1.removeFromRight (52));
    row1.removeFromRight (10);
    swingLabel.setBounds (row1.removeFromLeft (48));
    swing.setBounds (row1);

    r.removeFromTop (6);
    auto row2 = r.removeFromTop (26);
    rollButton.setBounds (row2.removeFromLeft (136).reduced (0, 1));
    row2.removeFromLeft (14);
    clearButton.setBounds (row2.removeFromRight (58).reduced (0, 1));
    row2.removeFromRight (6);
    originalButton.setBounds (row2.removeFromRight (76).reduced (0, 1));
    row2.removeFromRight (14);
    const int half = row2.getWidth() / 2;
    auto v = row2.removeFromLeft (half);
    variationLabel.setBounds (v.removeFromLeft (70));
    variation.setBounds (v.withTrimmedRight (10));
    rollsLabel.setBounds (row2.removeFromLeft (44));
    rolls.setBounds (row2);

    r.removeFromTop (8);
    grid = r;
}

juce::Rectangle<int> GrooveView::nameBounds (int row) const
{
    const int rows = kit != nullptr ? juce::jmax (1, (int) kit->pads.size()) : 1;
    const int rowH = juce::jmin (44, (grid.getHeight() - 18) / rows);
    return { grid.getX(), grid.getY() + row * rowH, nameWidth, rowH };
}

juce::Rectangle<int> GrooveView::cellBounds (int row, int step) const
{
    const auto name = nameBounds (row);
    const float cellW = (float) (grid.getWidth() - nameWidth) / (float) groove.length;
    const int x0 = grid.getX() + nameWidth + (int) std::round (cellW * (float) step);
    const int x1 = grid.getX() + nameWidth + (int) std::round (cellW * (float) (step + 1));
    return { x0, name.getY(), x1 - x0, name.getHeight() };
}

bool GrooveView::cellAt (juce::Point<int> p, int& row, int& step) const
{
    if (kit == nullptr || kit->pads.empty() || ! grid.contains (p) || p.x < grid.getX() + nameWidth)
        return false;
    const int rowH = nameBounds (0).getHeight();
    row = (p.y - grid.getY()) / juce::jmax (1, rowH);
    step = (int) ((float) (p.x - grid.getX() - nameWidth) / ((float) (grid.getWidth() - nameWidth) / (float) groove.length));
    return juce::isPositiveAndBelow (row, (int) kit->pads.size()) && juce::isPositiveAndBelow (step, groove.length);
}

void GrooveView::paint (juce::Graphics& g)
{
    g.setColour (kPanel);
    g.fillRoundedRectangle (getLocalBounds().toFloat(), 8.0f);

    if (kit == nullptr || kit->pads.empty())
    {
        g.setColour (kDim);
        g.setFont (font (14.0f));
        g.drawText ("Load a loop or a song first - its groove shows up here", grid, juce::Justification::centred);
        return;
    }

    const float sw = (float) swing.getValue() / 100.0f;
    for (int row = 0; row < (int) kit->pads.size(); ++row)
    {
        const auto colour = padColour (row);
        auto name = nameBounds (row);
        g.setColour (colour);
        g.setFont (font (12.5f, true));
        g.drawText (kit->pads[(size_t) row].name, name.reduced (4, 0), juce::Justification::centredLeft);

        for (int s = 0; s < groove.length; ++s)
        {
            auto cell = cellBounds (row, s).toFloat().reduced (1.5f, 2.0f);
            // swing nudges odd steps right, so you can see the shuffle
            if (s & 1)
                cell = cell.translated ((float) cellBounds (row, s).getWidth() * (sw - 0.5f) * 2.0f * 0.5f, 0.0f);
            const bool beatGroup = (s / 4) % 2 == 0;
            g.setColour (beatGroup ? kPanelLight : kPanelLight.darker (0.25f));
            g.fillRoundedRectangle (cell, 3.0f);

            const int v = groove.velocity[(size_t) row][(size_t) s];
            if (v > 0)
            {
                const float level = (float) v / 127.0f;
                g.setColour (colour.withAlpha (0.35f));
                g.fillRoundedRectangle (cell, 3.0f);
                g.setColour (colour.withAlpha (0.55f + 0.45f * level));
                g.fillRoundedRectangle (cell.withTop (cell.getBottom() - cell.getHeight() * (0.25f + 0.75f * level)), 3.0f);

                const int n = groove.repeats (row, s);
                if (n > 1)
                {
                    // a roll: the step is split into n strokes, with the count on it
                    g.setColour (kBackground);
                    const float w = cell.getWidth() / (float) n;
                    for (int k = 1; k < n; ++k)
                        g.fillRect (cell.getX() + w * (float) k - 1.0f, cell.getY(), 2.0f, cell.getHeight());
                    if (cell.getWidth() >= 15.0f && cell.getHeight() >= 16.0f)
                    {
                        g.setFont (font (10.5f, true));
                        g.drawText ("x" + juce::String (n), cell.withHeight (14.0f), juce::Justification::centred);
                    }
                }
            }
        }
    }

    // bar line between the two bars
    if (groove.length == 32)
    {
        const auto c = cellBounds (0, 16);
        g.setColour (kDim.withAlpha (0.5f));
        g.fillRect (c.getX() - 1, grid.getY(), 1, nameBounds ((int) kit->pads.size() - 1).getBottom() - grid.getY());
    }

    if (juce::isPositiveAndBelow (shownStep, groove.length))
    {
        const auto top = cellBounds (0, shownStep);
        const int bottom = nameBounds ((int) kit->pads.size() - 1).getBottom();
        g.setColour (kText.withAlpha (0.12f));
        g.fillRect (top.getX(), grid.getY(), top.getWidth(), bottom - grid.getY());
        g.setColour (kAccent);
        g.fillRect (top.getX() + 2, grid.getY() - 4, top.getWidth() - 4, 3);
    }

    g.setColour (kDim);
    g.setFont (font (11.0f));
    const int bottom = nameBounds ((int) kit->pads.size() - 1).getBottom();
    if (bottom + 18 <= getHeight())
        g.drawText ("Click a step to add or remove it - drag up/down for velocity - right-click (or shift-click) for a roll x2/x3/x4",
                    grid.withTop (bottom + 2).withHeight (16), juce::Justification::centredLeft);
}

//==============================================================================
void GrooveView::mouseDown (const juce::MouseEvent& e)
{
    dragRow = -1;
    if (kit == nullptr)
        return;

    for (int row = 0; row < (int) kit->pads.size(); ++row)
        if (nameBounds (row).contains (e.getPosition()))
        {
            processor.triggerPad (row);     // audition
            return;
        }

    int row, step;
    if (! cellAt (e.getPosition(), row, step))
        return;

    auto& v = groove.velocity[(size_t) row][(size_t) step];
    auto& r = groove.roll[(size_t) row][(size_t) step];
    if (e.mods.isPopupMenu() || e.mods.isShiftDown())
    {
        // cycle the roll: single -> x2 -> x3 -> x4 -> single
        if (v == 0) { v = 100; r = 2; }
        else r = (uint8_t) (groove.repeats (row, step) >= 4 ? 1 : groove.repeats (row, step) + 1);
        push();
        return;
    }

    dragRow = row;
    dragStep = step;
    dragWasOn = v > 0;
    dragged = false;
    if (! dragWasOn)
    {
        v = (uint8_t) (step % 4 == 0 ? 112 : step % 2 == 0 ? 92 : 76);
        r = 1;
        push();
        processor.triggerPad (row);
    }
    dragStartVelocity = v;
}

void GrooveView::mouseDrag (const juce::MouseEvent& e)
{
    if (dragRow < 0 || std::abs (e.getDistanceFromDragStartY()) < 3)
        return;
    dragged = true;
    groove.velocity[(size_t) dragRow][(size_t) dragStep]
        = (uint8_t) juce::jlimit (1, 127, dragStartVelocity - (int) std::round (e.getDistanceFromDragStartY() * 1.5f));
    push();
}

void GrooveView::mouseUp (const juce::MouseEvent&)
{
    if (dragRow >= 0 && dragWasOn && ! dragged)
    {
        groove.velocity[(size_t) dragRow][(size_t) dragStep] = 0;     // a plain click on a lit step removes it
        push();
    }
    dragRow = -1;
}
