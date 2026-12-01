#pragma once

#include <JuceHeader.h>

#include "PluginProcessor.h"

class BubLeonLinkEditor : public juce::AudioProcessorEditor, private juce::Timer {
public:
    explicit BubLeonLinkEditor(BubLeonLinkProcessor&);
    ~BubLeonLinkEditor() override;
    void paint(juce::Graphics&) override;
    void resized() override;

private:
    void timerCallback() override;
    void drawReadout(juce::Graphics&, juce::Rectangle<float>, const juce::String& label, double value,
                     const juce::String& unit, juce::Colour accent);
    BubLeonLinkProcessor& proc;
    juce::TextButton captureButton{"CAPTURE"}, resetButton{"RESET"};
    double m = -120, s = -120, i = -120, lra = 0, tp = -120, corr = 1;
    std::array<double, 7> bands{};
    juce::String status;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR(BubLeonLinkEditor)
};
