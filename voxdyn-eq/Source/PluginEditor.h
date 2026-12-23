#pragma once

#include <juce_audio_utils/juce_audio_utils.h>

#include "PluginProcessor.h"

#include <functional>
#include <memory>

//==============================================================================
class VoxDynLookAndFeel final : public juce::LookAndFeel_V4
{
public:
    VoxDynLookAndFeel();

    void drawRotarySlider (juce::Graphics&, int x, int y, int width, int height, float position,
                           float startAngle, float endAngle, juce::Slider&) override;
    void drawLinearSlider (juce::Graphics&, int x, int y, int width, int height, float position,
                           float minPosition, float maxPosition, juce::Slider::SliderStyle, juce::Slider&) override;
    juce::Label* createSliderTextBox (juce::Slider&) override;

    void drawButtonBackground (juce::Graphics&, juce::Button&, const juce::Colour&, bool over, bool down) override;
    void drawButtonText (juce::Graphics&, juce::TextButton&, bool over, bool down) override;
};

//==============================================================================
/** Rotary control with a caption above and an editable value below. */
class LabelledKnob final : public juce::Component
{
public:
    explicit LabelledKnob (const juce::String& caption);

    /** Binds to another parameter, releasing the previous one first. */
    void attach (juce::AudioProcessorValueTreeState&, const juce::String& parameterID);
    void setAccent (juce::Colour);

    void resized() override;
    void paint (juce::Graphics&) override;

private:
    juce::String text;
    juce::Slider slider { juce::Slider::RotaryHorizontalVerticalDrag, juce::Slider::TextBoxBelow };
    std::unique_ptr<juce::AudioProcessorValueTreeState::SliderAttachment> attachment;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (LabelledKnob)
};

//==============================================================================
/** Analyser, resonance overlay, EQ curves and draggable band nodes. */
class SpectrumDisplay final : public juce::Component,
                              private juce::Timer
{
public:
    explicit SpectrumDisplay (VoxDynAudioProcessor&);
    ~SpectrumDisplay() override;

    std::function<void (int)> onBandSelected;
    std::function<void()> onFrame;

    void paint (juce::Graphics&) override;
    void resized() override;

    void mouseMove (const juce::MouseEvent&) override;
    void mouseExit (const juce::MouseEvent&) override;
    void mouseDown (const juce::MouseEvent&) override;
    void mouseDrag (const juce::MouseEvent&) override;
    void mouseUp (const juce::MouseEvent&) override;
    void mouseDoubleClick (const juce::MouseEvent&) override;
    void mouseWheelMove (const juce::MouseEvent&, const juce::MouseWheelDetails&) override;

    static constexpr float kCurveRangeDb = 24.0f; // the EQ scale runs from +24 dB to -24 dB

    static float frequencyToX (float frequency, float width) noexcept;
    static float xToFrequency (float x, float width) noexcept;
    static float decibelsToY (float decibels, float height) noexcept;
    static float yToDecibels (float y, float height) noexcept;

private:
    struct BandView
    {
        std::atomic<float> *active = nullptr, *freq = nullptr, *gain = nullptr, *q = nullptr;

        // The settings for which staticDb was last computed.
        float cachedFreq = -1.0f, cachedGain = 0.0f, cachedQ = 0.0f;
        double cachedRate = 0.0;
        bool wasActive = false;

        float dynamicGain = 0.0f;
        std::vector<float> staticDb, dynamicDb;
    };

    void timerCallback() override;
    void updateSpectrum();
    void updateCurves();
    void computeResponse (const BandView&, int band, float gainDb, double rate, std::vector<float>& destination) const;

    juce::Path createCurvePath (const std::vector<float>& decibels) const;
    void drawGrid (juce::Graphics&) const;
    void drawSpectrum (juce::Graphics&) const;
    void drawResonanceOverlay (juce::Graphics&) const;
    void drawCurves (juce::Graphics&) const;
    void drawNodes (juce::Graphics&) const;

    juce::Point<float> getNodePosition (int band) const;
    int findNodeAt (juce::Point<float>) const;
    void selectBand (int band);
    juce::RangedAudioParameter* getBandParameter (int band, const char* suffix) const;

    VoxDynAudioProcessor& processor;
    juce::Image gridImage; // the grid only changes with size and display scale, so it is cached

    std::array<BandView, voxdyn::kNumBands> bands;
    std::vector<double> columnFrequencies;
    std::vector<float> staticSumDb, dynamicSumDb, spectrumY, resonanceDb;

    juce::dsp::FFT fft { voxdyn::kFftOrder };
    juce::dsp::WindowingFunction<float> window { (size_t) voxdyn::kFftSize, juce::dsp::WindowingFunction<float>::hann, false };
    std::array<float, voxdyn::kFftSize> history {};
    std::array<float, voxdyn::kFftSize * 2> fftData {};
    std::array<float, voxdyn::kNumBins> spectrumDb {}, resonanceBins {};

    std::atomic<float> *resoEnabled = nullptr, *resoMin = nullptr, *resoMax = nullptr;

    int hoveredBand = -1, draggedBand = -1;
    juce::Point<float> dragOffset;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (SpectrumDisplay)
};

//==============================================================================
class VoxDynAudioProcessorEditor final : public juce::AudioProcessorEditor
{
public:
    explicit VoxDynAudioProcessorEditor (VoxDynAudioProcessor&);
    ~VoxDynAudioProcessorEditor() override;

    void paint (juce::Graphics&) override;
    void resized() override;

private:
    using ButtonAttachment = juce::AudioProcessorValueTreeState::ButtonAttachment;
    using SliderAttachment = juce::AudioProcessorValueTreeState::SliderAttachment;

    void showBand (int band);
    void updateReadout();
    void updateAnalyseButton();

    VoxDynAudioProcessor& processor;
    VoxDynLookAndFeel lookAndFeel;
    SpectrumDisplay display;

    juce::TextButton oversamplingButton { "2x OS" }, lookaheadButton { "LOOKAHEAD" },
                     resoButton { "RESO" }, deltaButton { "DELTA" }, smartButton { "SMART AUTO-EQ" },
                     analyseButton { "ANALYZE VOCAL" },
                     bandActiveButton { "ON" };
    juce::Slider lookaheadTime { juce::Slider::LinearBar, juce::Slider::TextBoxLeft };

    LabelledKnob freqKnob { "FREQ" }, gainKnob { "GAIN" }, qKnob { "Q" }, rangeKnob { "DYN RANGE" },
                 threshKnob { "THRESH" }, attackKnob { "ATTACK" }, releaseKnob { "RELEASE" }, outputKnob { "OUTPUT" };
    LabelledKnob depthKnob { "DEPTH" }, sharpnessKnob { "SHARP" }, selectivityKnob { "SELECT" },
                 minFreqKnob { "MIN FREQ" }, maxFreqKnob { "MAX FREQ" };

    // Declared after the controls so that every attachment is destroyed before its control.
    ButtonAttachment oversamplingAttachment, lookaheadAttachment, resoAttachment, deltaAttachment;
    SliderAttachment lookaheadTimeAttachment;
    std::unique_ptr<ButtonAttachment> bandActiveAttachment;

    int shownBand = -1, shownLatency = -1;
    int shownAnalyses = 0, analysisMessageFrames = 0;
    std::array<juce::String, 5> readout;
    juce::Rectangle<int> headerArea, readoutArea, bandArea, resoArea, latencyArea;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (VoxDynAudioProcessorEditor)
};
