// BUB LEON Link — VST3 effect for the Cubase Stereo Out: transparent pass-through, BS.1770 metering,
// master-bus capture for mix analysis, localhost link to the BUB LEON backend.
#pragma once

#include <JuceHeader.h>
#include <bubleon/Meters.h>

#include "LinkService.h"

class BubLeonLinkProcessor : public juce::AudioProcessor {
public:
    BubLeonLinkProcessor();
    ~BubLeonLinkProcessor() override;

    void prepareToPlay(double sampleRate, int samplesPerBlock) override;
    void releaseResources() override {}
    bool isBusesLayoutSupported(const BusesLayout& layouts) const override;
    void processBlock(juce::AudioBuffer<float>&, juce::MidiBuffer&) override;
    void processBlock(juce::AudioBuffer<double>&, juce::MidiBuffer&) override;
    bool supportsDoublePrecisionProcessing() const override { return true; }

    juce::AudioProcessorEditor* createEditor() override;
    bool hasEditor() const override { return true; }
    const juce::String getName() const override { return JucePlugin_Name; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram(int) override {}
    const juce::String getProgramName(int) override { return "Default"; }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock& dest) override;
    void setStateInformation(const void* data, int size) override;

    bubleon::MeterValues meters;
    bubleon::CaptureWriter capture;
    std::unique_ptr<bubleon::LinkService> link;
    void requestReset() noexcept { resetRequested.store(true); }

private:
    void meterBlock(const float* l, const float* r, int n) noexcept;
    bubleon::LoudnessMeter meter;
    std::atomic<bool> resetRequested{false};
    juce::AudioBuffer<float> convert;      // double -> float scratch for metering/capture
    int publishCounter = 0;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR(BubLeonLinkProcessor)
};
