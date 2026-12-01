#include "PluginEditor.h"

namespace {
const juce::Colour kBg{0xff0a0a0c}, kPanel{0xff16171c}, kLine{0xff26282f}, kText{0xffe8e8ee},
    kDim{0xff8a8d99}, kPurple{0xff9b4dff}, kCyan{0xff22e1ff}, kWarn{0xffff3b6b};
const char* kBandNames[7] = {"SUB", "BASS", "LO-MID", "MID", "HI-MID", "PRES", "HIGH"};
}  // namespace

BubLeonLinkEditor::BubLeonLinkEditor(BubLeonLinkProcessor& p) : AudioProcessorEditor(&p), proc(p) {
    for (auto* b : {&captureButton, &resetButton}) {
        b->setColour(juce::TextButton::buttonColourId, kPanel);
        b->setColour(juce::TextButton::textColourOffId, kText);
        addAndMakeVisible(b);
    }
    captureButton.onClick = [this] {
        if (proc.capture.isRecording()) proc.link->stopCapture();
        else proc.link->startCapture("manual_" + juce::Time::getCurrentTime().formatted("%Y%m%d_%H%M%S"));
    };
    resetButton.onClick = [this] { proc.requestReset(); };
    setResizable(true, true);
    setResizeLimits(520, 300, 1400, 820);
    getConstrainer()->setFixedAspectRatio(560.0 / 340.0);
    setSize(560, 340);
    startTimerHz(20);
}

BubLeonLinkEditor::~BubLeonLinkEditor() { stopTimer(); }

void BubLeonLinkEditor::timerCallback() {
    m = proc.meters.momentary.load(); s = proc.meters.shortTerm.load(); i = proc.meters.integrated.load();
    lra = proc.meters.lra.load(); tp = proc.meters.truePeak.load(); corr = proc.meters.correlation.load();
    for (size_t b = 0; b < 7; ++b) bands[b] = proc.meters.bands[b].load();
    const bool rec = proc.capture.isRecording();
    captureButton.setButtonText(rec ? "STOP CAPTURE" : "CAPTURE");
    captureButton.setColour(juce::TextButton::buttonColourId, rec ? kWarn.withAlpha(0.6f) : kPanel);
    status = "Link port " + juce::String(proc.link->commandPort()) + "  ·  commands " +
             juce::String(proc.link->commandsReceived());
    if (rec) status << "  ·  REC " << juce::String(proc.capture.framesWritten() / 48000.0, 1) << " s";
    if (proc.link->lastError().isNotEmpty()) status << "  ·  " << proc.link->lastError();
    repaint();
}

void BubLeonLinkEditor::drawReadout(juce::Graphics& g, juce::Rectangle<float> r, const juce::String& label,
                                    double value, const juce::String& unit, juce::Colour accent) {
    g.setColour(kPanel);
    g.fillRoundedRectangle(r, 8.0f);
    g.setColour(kLine);
    g.drawRoundedRectangle(r, 8.0f, 1.0f);
    const float sc = r.getHeight() / 70.0f;
    g.setColour(kDim);
    g.setFont(juce::FontOptions(11.0f * sc, juce::Font::bold));
    g.drawText(label, r.reduced(10 * sc, 6 * sc).removeFromTop(14 * sc), juce::Justification::topLeft);
    g.setColour(accent);
    g.setFont(juce::FontOptions(26.0f * sc, juce::Font::bold));
    const auto txt = value <= -119.0 ? juce::String("—") : juce::String(value, 1);
    g.drawText(txt + " " + unit, r.reduced(10 * sc, 4 * sc).withTrimmedTop(16 * sc), juce::Justification::centredLeft);
}

void BubLeonLinkEditor::paint(juce::Graphics& g) {
    g.fillAll(kBg);
    auto area = getLocalBounds().toFloat().reduced(14.0f);
    const float sc = getWidth() / 560.0f;
    auto header = area.removeFromTop(30 * sc);
    g.setColour(kText);
    g.setFont(juce::FontOptions(18.0f * sc, juce::Font::bold));
    g.drawText("BUB LEON", header, juce::Justification::centredLeft);
    g.setColour(kPurple);
    g.setFont(juce::FontOptions(11.0f * sc, juce::Font::bold));
    g.drawText("LINK  ·  AI PLUGIN PRODUCER", header.withTrimmedLeft(100 * sc), juce::Justification::centredLeft);
    area.removeFromTop(8 * sc);

    auto row = area.removeFromTop(72 * sc);
    const float w = (row.getWidth() - 3 * 8 * sc) / 4.0f;
    drawReadout(g, row.removeFromLeft(w), "MOMENTARY", m, "LUFS", kCyan); row.removeFromLeft(8 * sc);
    drawReadout(g, row.removeFromLeft(w), "SHORT-TERM", s, "LUFS", kCyan); row.removeFromLeft(8 * sc);
    drawReadout(g, row.removeFromLeft(w), "INTEGRATED", i, "LUFS", kPurple); row.removeFromLeft(8 * sc);
    drawReadout(g, row, "TRUE PEAK", tp, "dBTP", tp > -1.0 ? kWarn : kCyan);
    area.removeFromTop(10 * sc);

    // band levels
    auto bandsArea = area.removeFromTop(150 * sc);
    auto left = bandsArea.removeFromLeft(bandsArea.getWidth() * 0.68f);
    g.setColour(kPanel);
    g.fillRoundedRectangle(left, 8.0f);
    const float bw = (left.getWidth() - 20 * sc) / 7.0f;
    for (int b = 0; b < 7; ++b) {
        auto col = juce::Rectangle<float>(left.getX() + 10 * sc + b * bw, left.getY() + 10 * sc, bw - 6 * sc,
                                          left.getHeight() - 34 * sc);
        g.setColour(kLine);
        g.fillRoundedRectangle(col, 3.0f);
        const double norm = juce::jlimit(0.0, 1.0, (bands[(size_t) b] + 70.0) / 70.0);
        auto fill = col.withTrimmedTop(col.getHeight() * (float) (1.0 - norm));
        g.setGradientFill(juce::ColourGradient(kCyan, fill.getBottomLeft(), kPurple, col.getTopLeft(), false));
        g.fillRoundedRectangle(fill, 3.0f);
        g.setColour(kDim);
        g.setFont(juce::FontOptions(9.0f * sc));
        g.drawText(kBandNames[b], col.withY(col.getBottom() + 4 * sc).withHeight(14 * sc), juce::Justification::centred);
    }
    bandsArea.removeFromLeft(8 * sc);
    drawReadout(g, bandsArea.removeFromTop(70 * sc), "LRA", lra, "LU", kText);
    bandsArea.removeFromTop(8 * sc);
    // correlation
    g.setColour(kPanel);
    g.fillRoundedRectangle(bandsArea, 8.0f);
    g.setColour(kDim);
    g.setFont(juce::FontOptions(11.0f * sc, juce::Font::bold));
    g.drawText("CORRELATION " + juce::String(corr, 2), bandsArea.reduced(10 * sc, 6 * sc).removeFromTop(14 * sc),
               juce::Justification::topLeft);
    auto bar = bandsArea.reduced(10 * sc).withTrimmedTop(22 * sc).withHeight(10 * sc);
    g.setColour(kLine);
    g.fillRoundedRectangle(bar, 4.0f);
    const float x = bar.getX() + bar.getWidth() * (float) ((juce::jlimit(-1.0, 1.0, corr) + 1.0) / 2.0);
    g.setColour(corr < 0 ? kWarn : kCyan);
    g.fillRoundedRectangle(juce::Rectangle<float>(x - 3 * sc, bar.getY() - 3 * sc, 6 * sc, bar.getHeight() + 6 * sc), 3.0f);

    g.setColour(kDim);
    g.setFont(juce::FontOptions(10.0f * sc));
    g.drawText(status, getLocalBounds().toFloat().reduced(14.0f).removeFromBottom(16 * sc), juce::Justification::centredLeft);
}

void BubLeonLinkEditor::resized() {
    const float sc = getWidth() / 560.0f;
    auto r = getLocalBounds().reduced(14).removeFromBottom((int) (54 * sc)).removeFromTop((int) (28 * sc));
    captureButton.setBounds(r.removeFromRight((int) (130 * sc)));
    r.removeFromRight((int) (8 * sc));
    resetButton.setBounds(r.removeFromRight((int) (80 * sc)));
}
