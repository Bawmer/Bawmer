#pragma once

#include "PluginProcessor.h"
#include "GrooveView.h"

class DrumkitCloneEditor : public juce::AudioProcessorEditor,
                           public juce::FileDragAndDropTarget,
                           public juce::DragAndDropContainer,
                           private juce::ChangeListener,
                           private juce::Timer
{
public:
    explicit DrumkitCloneEditor (DrumkitCloneProcessor&);
    ~DrumkitCloneEditor() override;

    void paint (juce::Graphics&) override;
    void resized() override;

    bool isInterestedInFileDrag (const juce::StringArray&) override;
    void fileDragEnter (const juce::StringArray&, int, int) override;
    void fileDragExit (const juce::StringArray&) override;
    void filesDropped (const juce::StringArray&, int, int) override;

    void selectPad (int pad);
    void padPressed (int pad);
    void padDraggedOut (int pad);
    /** Drags MIDI out to the DAW: every drum (pad = -1) or one pad. */
    void dragMidiOut (int pad);
    /** Opens the sample editor over the pads (pad < 0 closes it). */
    void editPad (int pad);
    void replacePadFromChooser (int pad);
    /** Switches the pad area between the pads and the groove sequencer. */
    void showGroove (bool);

    static juce::Colour padColour (int pad);

private:
    class Overview;
    class PadButton;
    class MidiDragHandle;
    class SamplePanel;
    struct Look;

    void changeListenerCallback (juce::ChangeBroadcaster*) override;
    void timerCallback() override;
    void refresh();
    void chooseFile();
    void exportKit();

    DrumkitCloneProcessor& processor;
    std::unique_ptr<Look> look;
    dkc::Kit::Ptr kit;

    std::unique_ptr<Overview> overview;
    juce::OwnedArray<PadButton> pads;

    std::unique_ptr<MidiDragHandle> midiHandle;
    std::unique_ptr<SamplePanel> samplePanel;
    std::unique_ptr<GrooveView> grooveView;
    juce::TextButton padsTab { "PADS" }, grooveTab { "GROOVE" };
    juce::TextButton editButton { "Edit sample" };
    juce::Rectangle<int> padArea;

    juce::TextButton loadButton { "Load audio..." }, exportButton { "Export kit..." }, reanalyseButton { "Re-analyze" };
    juce::Slider bpm;
    juce::ComboBox quantizeBox, noteMapBox, layoutBox, aiBox;
    juce::Label aiLabel;
    juce::Label bpmLabel, quantizeLabel, noteMapLabel, layoutLabel;
    juce::Slider sensitivity, separation, gain, tune, pan, master;
    juce::Label sensitivityLabel, separationLabel, gainLabel, tuneLabel, panLabel, masterLabel, selectedLabel, infoLabel;
    std::unique_ptr<juce::AudioProcessorValueTreeState::SliderAttachment> gainAttachment, tuneAttachment, panAttachment, masterAttachment;
    std::unique_ptr<juce::FileChooser> chooser;

    int selectedPad = 0;
    bool fileHover = false, draggingOut = false, wasAnalysing = false;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (DrumkitCloneEditor)
};
