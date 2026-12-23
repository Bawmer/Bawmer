#pragma once
#include "PluginProcessor.h"

namespace voxmorph
{
class StudioLookAndFeel final : public juce::LookAndFeel_V4
{
public:
    StudioLookAndFeel();
    void drawRotarySlider (juce::Graphics&, int x, int y, int w, int h, float position, float startAngle, float endAngle, juce::Slider&) override;
    void drawButtonBackground (juce::Graphics&, juce::Button&, const juce::Colour&, bool over, bool down) override;
    juce::Font getTextButtonFont (juce::TextButton&, int) override;
};

/** Dry on top, processed below, sharing one time axis. Click to move the preview position. */
class WaveformView final : public juce::Component, public juce::SettableTooltipClient
{
public:
    explicit WaveformView (VoxMorphProcessor&);
    void refresh();
    void paint (juce::Graphics&) override;
    void resized() override { cacheDirty = true; }
    void mouseDown (const juce::MouseEvent&) override;
    void mouseDrag (const juce::MouseEvent& e) override { mouseDown (e); }

private:
    void paintWaves (juce::Graphics&);
    static void drawLane (juce::Graphics&, juce::Rectangle<float>, const std::vector<Take::PeakPair>&, juce::Colour);
    juce::Rectangle<int> plotArea() const { return getLocalBounds().reduced (12, 8); }

    VoxMorphProcessor& processor;
    Take::Ptr take;
    std::vector<Take::PeakPair> live;
    double liveSeconds = 0.0, playhead = -1.0;
    State state = State::Idle;
    juce::Image cache;
    bool cacheDirty = true;
};

class LevelMeter final : public juce::Component
{
public:
    LevelMeter (juce::String title, int channels) : name (std::move (title)), numChannels (channels) {}
    void push (int channel, float peak);
    void paint (juce::Graphics&) override;

private:
    juce::String name;
    int numChannels;
    float levelDb[2] { -60.0f, -60.0f };
};

struct Knob final : public juce::Component
{
    Knob (juce::AudioProcessorValueTreeState&, const char* id, const juce::String& title, const juce::String& unit);
    void resized() override;

    juce::Slider slider { juce::Slider::RotaryHorizontalVerticalDrag, juce::Slider::TextBoxBelow };
    juce::Label label;
    juce::AudioProcessorValueTreeState::SliderAttachment attachment;
};

class VoxMorphEditor final : public juce::AudioProcessorEditor, private juce::Timer
{
public:
    explicit VoxMorphEditor (VoxMorphProcessor&);
    ~VoxMorphEditor() override;
    void paint (juce::Graphics&) override;
    void resized() override;
    void refresh(); ///< timer body, public so that headless tools can call it

private:
    void timerCallback() override { refresh(); }
    void modelButtonClicked();
    juce::String describeStatus (const Take*, const InferenceEngine::Status&) const;

    VoxMorphProcessor& processor;
    StudioLookAndFeel look;
    juce::TooltipWindow tooltips { this, 600 };

    juce::ComboBox presetBox;
    juce::TextButton loadButton { "Load .ONNX (Later)" };
    juce::Rectangle<int> badgeArea;
    juce::String badgeText;
    juce::Colour badgeColour;

    WaveformView waveform;
    juce::TextButton captureButton { "Capture" }, processButton { "Process" }, previewButton { "Preview" }, clearButton { "Clear" };
    double progressValue = 0.0;
    juce::ProgressBar progressBar { progressValue };
    juce::Label status;

    Knob transpose, tone, mix, gain;
    juce::TextButton doublerButton { "Doubler" };
    LevelMeter inputMeter { "IN", 1 }, outputMeter { "OUT", 2 };

    juce::AudioProcessorValueTreeState::ComboBoxAttachment presetAttachment;
    juce::AudioProcessorValueTreeState::ButtonAttachment doublerAttachment;
    std::unique_ptr<juce::FileChooser> chooser;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (VoxMorphEditor)
};
} // namespace voxmorph
