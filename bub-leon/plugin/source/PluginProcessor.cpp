#include "PluginProcessor.h"

#include "PluginEditor.h"

BubLeonLinkProcessor::BubLeonLinkProcessor()
    : AudioProcessor(BusesProperties()
                         .withInput("Input", juce::AudioChannelSet::stereo(), true)
                         .withOutput("Output", juce::AudioChannelSet::stereo(), true)) {
    link = std::make_unique<bubleon::LinkService>(meters, capture, [this] { requestReset(); });
}

BubLeonLinkProcessor::~BubLeonLinkProcessor() {
    link.reset();
    capture.stop();
}

bool BubLeonLinkProcessor::isBusesLayoutSupported(const BusesLayout& layouts) const {
    const auto in = layouts.getMainInputChannelSet(), out = layouts.getMainOutputChannelSet();
    return in == out && (out == juce::AudioChannelSet::stereo() || out == juce::AudioChannelSet::mono());
}

void BubLeonLinkProcessor::prepareToPlay(double sampleRate, int samplesPerBlock) {
    meter.prepare(sampleRate);
    convert.setSize(2, juce::jmax(1, samplesPerBlock), false, true, true);
    if (link) link->setSampleRate(sampleRate);
}

void BubLeonLinkProcessor::meterBlock(const float* l, const float* r, int n) noexcept {
    if (resetRequested.exchange(false)) meter.reset();
    meter.process(l, r, n);
    capture.push(l, r, n);
    publishCounter += n;
    if (publishCounter >= 2048) {      // publish ~20x per second; snapshot is computed on the audio thread
        publishCounter = 0;
        const auto s = meter.snapshot();
        meters.momentary.store(s.momentary);
        meters.shortTerm.store(s.shortTerm);
        meters.integrated.store(s.integrated);
        meters.lra.store(s.lra);
        meters.truePeak.store(s.truePeakDb);
        meters.samplePeak.store(s.samplePeakDb);
        meters.correlation.store(s.correlation);
        for (size_t b = 0; b < 7; ++b) meters.bands[b].store(s.bandsDb[b]);
    }
}

void BubLeonLinkProcessor::processBlock(juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) {
    juce::ScopedNoDenormals noDenormals;
    const int n = buffer.getNumSamples();
    if (n == 0 || buffer.getNumChannels() == 0) return;
    const float* l = buffer.getReadPointer(0);
    const float* r = buffer.getNumChannels() > 1 ? buffer.getReadPointer(1) : l;
    meterBlock(l, r, n);              // audio passes through untouched (bit-transparent)
}

void BubLeonLinkProcessor::processBlock(juce::AudioBuffer<double>& buffer, juce::MidiBuffer&) {
    juce::ScopedNoDenormals noDenormals;
    const int n = buffer.getNumSamples();
    if (n == 0 || buffer.getNumChannels() == 0) return;
    if (convert.getNumSamples() < n) return;  // host exceeded prepared block size: skip metering, keep audio
    for (int ch = 0; ch < 2; ++ch) {
        const double* src = buffer.getReadPointer(juce::jmin(ch, buffer.getNumChannels() - 1));
        float* dst = convert.getWritePointer(ch);
        for (int i = 0; i < n; ++i) dst[i] = static_cast<float>(src[i]);
    }
    meterBlock(convert.getReadPointer(0), convert.getReadPointer(1), n);
}

juce::AudioProcessorEditor* BubLeonLinkProcessor::createEditor() { return new BubLeonLinkEditor(*this); }

void BubLeonLinkProcessor::getStateInformation(juce::MemoryBlock& dest) {
    juce::ValueTree state("BubLeonLink");
    state.setProperty("version", JucePlugin_VersionString, nullptr);
    juce::MemoryOutputStream out(dest, false);
    state.writeToStream(out);
}

void BubLeonLinkProcessor::setStateInformation(const void* data, int size) {
    juce::ignoreUnused(juce::ValueTree::readFromData(data, static_cast<size_t>(size)));
}

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter() { return new BubLeonLinkProcessor(); }
