#pragma once
#include "Processor.h"

class Look : public juce::LookAndFeel_V4
{
public:
    Look();
    juce::Font getTextButtonFont (juce::TextButton&, int) override;
    juce::Font getComboBoxFont (juce::ComboBox&) override;
    void drawButtonBackground (juce::Graphics&, juce::Button&, const juce::Colour&, bool, bool) override;
};

/** Hands files to the DAW (or Explorer) by dragging. Always a copy: the session stays intact. */
class DragHandle : public juce::Component, public juce::SettableTooltipClient
{
public:
    DragHandle (const juce::String& label, std::function<juce::StringArray()> filesToDrag);
    void paint (juce::Graphics&) override;
    void mouseDrag (const juce::MouseEvent&) override;
    void mouseEnter (const juce::MouseEvent&) override { repaint(); }
    void mouseExit (const juce::MouseEvent&) override { repaint(); }

    static bool dragging; // so the editor does not take its own files as a new song

private:
    juce::String text;
    std::function<juce::StringArray()> files;
};

class TrackRow : public juce::Component
{
public:
    TrackRow (const Session::Track&, double seconds, float waveZoom, std::function<void()> onMix, std::function<void (double)> onSeek);
    void paint (juce::Graphics&) override;
    void resized() override;
    void mouseDown (const juce::MouseEvent&) override;
    void mouseDrag (const juce::MouseEvent& e) override { mouseDown (e); }
    void setPlayhead (double seconds);
    void setHeard (bool);

    juce::TextButton solo { "S" }, mute { "M" };
    const Session::Track& track;

private:
    juce::Rectangle<int> wave() const;
    int playheadX() const;
    std::unique_ptr<DragHandle> audio, midi;
    std::function<void (double)> seek;
    juce::Path shape;
    float zoom;
    double length, playhead = 0.0;
    bool heard = true;
};

/** The song's chords on the same time axis as the tracks. Click a chord to jump to it. */
class ChordLane : public juce::Component
{
public:
    explicit ChordLane (std::function<void (double)> onSeek);
    void setSession (std::shared_ptr<const Session>);
    void setPlayhead (double seconds);
    void paint (juce::Graphics&) override;
    void resized() override;
    void mouseDown (const juce::MouseEvent&) override;

private:
    juce::Rectangle<int> lane() const;
    int at (double seconds) const;
    std::shared_ptr<const Session> session;
    std::function<void (double)> seek;
    DragHandle midi;
    int current = -1;
};

/** Choose any stems up to the limit. Family stems and their members exclude each other. */
class StemPicker : public juce::Component
{
public:
    StemPicker (const juce::var& info, juce::StringArray chosen, std::function<void (juce::StringArray)> onChange);
    void paint (juce::Graphics&) override;
    void resized() override;

private:
    void toggled (const juce::String& id);
    void refresh();
    struct Item { juce::String id, group; juce::Colour colour; std::unique_ptr<juce::ToggleButton> button; };
    juce::var members;
    int limit;
    std::vector<Item> items;
    juce::StringArray chosen;
    std::function<void (juce::StringArray)> changed;
    juce::Label count;
};

class StemStudioEditor : public juce::AudioProcessorEditor,
                         public juce::FileDragAndDropTarget,
                         private juce::ChangeListener,
                         private juce::Timer
{
public:
    explicit StemStudioEditor (StemStudioProcessor&);
    ~StemStudioEditor() override;
    void paint (juce::Graphics&) override;
    void paintOverChildren (juce::Graphics&) override;
    void resized() override;
    bool isInterestedInFileDrag (const juce::StringArray&) override;
    void fileDragEnter (const juce::StringArray&, int, int) override { dropHover = true; repaint(); }
    void fileDragExit (const juce::StringArray&) override { dropHover = false; repaint(); }
    void filesDropped (const juce::StringArray&, int, int) override;

private:
    void changeListenerCallback (juce::ChangeBroadcaster*) override { refresh(); }
    void timerCallback() override;
    void refresh();
    void refreshStemBox (const juce::var& info);
    void rebuildRows();
    void layoutRows();
    void applyMix();
    void chooseFile();
    void chooseSession();
    void openPicker();
    juce::StringArray allFiles (bool midi) const;

    StemStudioProcessor& processor;
    Look look;
    juce::TooltipWindow tooltips { this, 500 };
    juce::Label gpu, sourceName, sourceDetail, status, sessionTitle, sessionDetail, time;
    juce::TextButton sessions { "Sessions" }, folder { "Open folder" }, record { "Record" }, choose { "Choose file" },
        split { "Split" }, play { "Play" };
    juce::ComboBox stemBox, qualityBox, tempoBox;
    juce::ToggleButton midiToggle { "Write MIDI" };
    juce::Viewport viewport;
    juce::Component rowHolder;
    ChordLane chordLane;
    std::vector<std::unique_ptr<TrackRow>> rows;
    DragHandle dragAudio, dragMidi;
    std::unique_ptr<juce::FileChooser> chooser;
    std::shared_ptr<const Session> shown;
    juce::StringArray presetNames;
    juce::String stemBoxFor;
    double progress = -1.0;
    bool dropHover = false;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (StemStudioEditor)
};
