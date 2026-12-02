#pragma once

#include "PluginProcessor.h"

/** Step sequencer over the kit's pads: edit the groove found in the loop, roll new
    ones, set swing, add rolls, play it in sync with the DAW and drag it out as MIDI. */
class GrooveView : public juce::Component
{
public:
    GrooveView (DrumkitCloneProcessor&, std::function<juce::Colour (int)> padColour);
    ~GrooveView() override;

    /** Re-reads the kit, groove and settings from the processor. */
    void refresh();
    /** Called from the editor's timer: moves the playhead. */
    void tick();

    void paint (juce::Graphics&) override;
    void resized() override;
    void mouseDown (const juce::MouseEvent&) override;
    void mouseDrag (const juce::MouseEvent&) override;
    void mouseUp (const juce::MouseEvent&) override;

private:
    class DragHandle;

    juce::Rectangle<int> cellBounds (int row, int step) const;
    bool cellAt (juce::Point<int>, int& row, int& step) const;
    juce::Rectangle<int> nameBounds (int row) const;
    void push();     // sends the edited groove to the processor

    DrumkitCloneProcessor& processor;
    std::function<juce::Colour (int)> padColour;
    dkc::Kit::Ptr kit;
    dkc::Groove groove;
    juce::Rectangle<int> grid;
    int shownStep = -2;

    // dragging a step's velocity
    int dragRow = -1, dragStep = -1, dragStartVelocity = 0;
    bool dragWasOn = false, dragged = false;

    juce::TextButton previewButton { "Preview" }, syncButton { "Sync to DAW" }, rollButton { "Roll new groove" },
                     originalButton { "Original" }, clearButton { "Clear" };
    juce::Slider swing, variation, rolls;
    juce::ComboBox lengthBox;
    juce::Label swingLabel, variationLabel, rollsLabel, lengthLabel;
    std::unique_ptr<DragHandle> dragHandle;
    std::unique_ptr<juce::AudioProcessorValueTreeState::SliderAttachment> swingAttachment;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (GrooveView)
};
