#include "PluginEditor.h"

#include <algorithm>
#include <cmath>

using namespace voxdyn;

namespace
{
    namespace colours
    {
        const juce::Colour background { 0xff0b0f17 };
        const juce::Colour panel      { 0xff111824 };
        const juce::Colour outline    { 0xff1f2a3a };
        const juce::Colour grid       { 0xff1a2331 };
        const juce::Colour gridStrong { 0xff2a374a };
        const juce::Colour text       { 0xffe2e8f0 };
        const juce::Colour dimText    { 0xff8494ab };
        const juce::Colour accent     { 0xff38e1ff };
        const juce::Colour magenta    { 0xffe83fb8 };
        const juce::Colour amber      { 0xffffb020 };
    }

    const std::array<juce::Colour, kNumBands> bandColours
    { {
        juce::Colour (0xff22d3ee), // cyan, high-pass
        juce::Colour (0xfff5a623), // amber, low-mid
        juce::Colour (0xffa670f7), // purple, mid
        juce::Colour (0xff4ade80), // green, presence
        juce::Colour (0xfff8525b), // red, de-esser
        juce::Colour (0xff2bc4ad)  // teal, air
    } };

    const juce::Identifier progressProperty { "progress" };

    constexpr float kMinFrequency = 20.0f;
    constexpr float kMaxFrequency = 20000.0f;
    constexpr float kNodeRadius   = 8.0f;
    constexpr float kSpectrumFloorDb = -96.0f;

    juce::Font uiFont (float height, bool bold = false)
    {
        return juce::Font (juce::FontOptions (height, bold ? juce::Font::bold : juce::Font::plain));
    }

    juce::String signedDecibels (float decibels)
    {
        if (std::abs (decibels) < 0.05f)
            return "0.0 dB";

        return (decibels > 0.0f ? "+" : "") + juce::String (decibels, 1) + " dB";
    }

    void setParameterFromUi (juce::RangedAudioParameter* parameter, float value)
    {
        if (parameter != nullptr)
            parameter->setValueNotifyingHost (parameter->convertTo0to1 (value));
    }
}

//==============================================================================
VoxDynLookAndFeel::VoxDynLookAndFeel()
{
   #if JUCE_WINDOWS
    setDefaultSansSerifTypefaceName ("Segoe UI");
   #endif

    setColour (juce::ResizableWindow::backgroundColourId, colours::background);
    setColour (juce::Slider::textBoxTextColourId, colours::text);
    setColour (juce::Slider::textBoxOutlineColourId, juce::Colours::transparentBlack);
    setColour (juce::Slider::textBoxBackgroundColourId, juce::Colours::transparentBlack);
    setColour (juce::Slider::rotarySliderFillColourId, colours::accent);
    setColour (juce::Slider::trackColourId, colours::accent);
    setColour (juce::Label::textColourId, colours::text);
    setColour (juce::TextEditor::backgroundColourId, colours::background);
    setColour (juce::TextEditor::textColourId, colours::text);
    setColour (juce::TextEditor::highlightColourId, colours::accent.withAlpha (0.35f));
    setColour (juce::TextEditor::highlightedTextColourId, colours::text);
    setColour (juce::TextEditor::focusedOutlineColourId, colours::accent.withAlpha (0.6f));
    setColour (juce::CaretComponent::caretColourId, colours::accent);
    setColour (juce::TextButton::buttonOnColourId, colours::accent);
}

void VoxDynLookAndFeel::drawRotarySlider (juce::Graphics& g, int x, int y, int width, int height, float position,
                                          float startAngle, float endAngle, juce::Slider& slider)
{
    const auto area = juce::Rectangle<int> (x, y, width, height).toFloat().reduced (3.0f);
    const auto radius = juce::jmin (area.getWidth(), area.getHeight()) * 0.5f;
    const auto centre = area.getCentre();
    const auto angle = startAngle + position * (endAngle - startAngle);
    const auto accent = slider.findColour (juce::Slider::rotarySliderFillColourId)
                            .withMultipliedBrightness (slider.isMouseOverOrDragging() ? 1.15f : 1.0f);
    const juce::PathStrokeType stroke (3.0f, juce::PathStrokeType::curved, juce::PathStrokeType::rounded);

    juce::Path track;
    track.addCentredArc (centre.x, centre.y, radius, radius, 0.0f, startAngle, endAngle, true);
    g.setColour (colours::gridStrong);
    g.strokePath (track, stroke);

    // Bipolar controls fill outwards from zero, all others from their minimum.
    const auto bipolar = slider.getMinimum() < 0.0 && slider.getMaximum() > 0.0;
    const auto origin = bipolar ? startAngle + (float) slider.valueToProportionOfLength (0.0) * (endAngle - startAngle)
                                : startAngle;

    juce::Path fill;
    fill.addCentredArc (centre.x, centre.y, radius, radius, 0.0f,
                        juce::jmin (origin, angle), juce::jmax (origin, angle), true);
    g.setColour (accent);
    g.strokePath (fill, stroke);

    const auto body = radius - 5.0f;
    g.setGradientFill ({ juce::Colour (0xff27344a), centre.x, centre.y - body,
                         juce::Colour (0xff151d2b), centre.x, centre.y + body, false });
    g.fillEllipse (juce::Rectangle<float> (body * 2.0f, body * 2.0f).withCentre (centre));

    const auto tip = centre.getPointOnCircumference (body - 2.0f, angle);
    const auto base = centre.getPointOnCircumference (body * 0.4f, angle);
    g.setColour (colours::text);
    g.drawLine ({ base, tip }, 2.0f);
}

void VoxDynLookAndFeel::drawLinearSlider (juce::Graphics& g, int x, int y, int width, int height, float position,
                                          float, float, juce::Slider::SliderStyle, juce::Slider&)
{
    const auto area = juce::Rectangle<int> (x, y, width, height).toFloat().reduced (0.5f);
    g.setColour (colours::panel);
    g.fillRoundedRectangle (area, 4.0f);

    {
        const juce::Graphics::ScopedSaveState state (g);
        g.reduceClipRegion (area.withRight (position).toNearestInt());
        g.setColour (colours::accent.withAlpha (0.22f));
        g.fillRoundedRectangle (area, 4.0f);
    }

    g.setColour (colours::gridStrong);
    g.drawRoundedRectangle (area, 4.0f, 1.0f);
}

juce::Label* VoxDynLookAndFeel::createSliderTextBox (juce::Slider& slider)
{
    auto* label = LookAndFeel_V4::createSliderTextBox (slider);
    label->setFont (uiFont (11.5f));
    label->setMinimumHorizontalScale (0.8f);
    label->setBorderSize ({ 0, 0, 0, 0 });
    label->setColour (juce::Label::outlineColourId, juce::Colours::transparentBlack);
    label->setColour (juce::Label::backgroundColourId, juce::Colours::transparentBlack);
    return label;
}

void VoxDynLookAndFeel::drawButtonBackground (juce::Graphics& g, juce::Button& button, const juce::Colour&,
                                              bool over, bool down)
{
    const auto area = button.getLocalBounds().toFloat().reduced (0.5f);
    const auto accent = button.findColour (juce::TextButton::buttonOnColourId);
    const auto lit = button.getToggleState() || down;

    g.setColour (lit ? accent.withAlpha (0.20f) : (over ? colours::outline : colours::panel));
    g.fillRoundedRectangle (area, 4.0f);
    g.setColour (lit ? accent.withAlpha (0.9f) : (over ? colours::dimText : colours::gridStrong));
    g.drawRoundedRectangle (area, 4.0f, 1.0f);

    // ANALYZE VOCAL doubles as its own progress bar.
    if (const auto progress = (float) button.getProperties().getWithDefault (progressProperty, 0.0f); progress > 0.0f)
    {
        const juce::Graphics::ScopedSaveState state (g);
        g.reduceClipRegion (area.withWidth (area.getWidth() * progress).toNearestInt());
        g.setColour (accent.withAlpha (0.35f));
        g.fillRoundedRectangle (area, 4.0f);
    }
}

void VoxDynLookAndFeel::drawButtonText (juce::Graphics& g, juce::TextButton& button, bool, bool down)
{
    const auto accent = button.findColour (juce::TextButton::buttonOnColourId);
    const auto lit = button.getToggleState() || down || ! button.getClickingTogglesState();

    g.setColour (lit ? accent.brighter (0.2f) : colours::dimText);
    g.setFont (uiFont (11.5f, true));
    g.drawText (button.getButtonText(), button.getLocalBounds(), juce::Justification::centred, false);
}

//==============================================================================
LabelledKnob::LabelledKnob (const juce::String& caption) : text (caption)
{
    slider.setTextBoxStyle (juce::Slider::TextBoxBelow, false, 60, 15);
    slider.setMouseDragSensitivity (180);
    slider.setTitle (caption);
    addAndMakeVisible (slider);
}

void LabelledKnob::attach (juce::AudioProcessorValueTreeState& state, const juce::String& parameterID)
{
    attachment.reset();
    attachment = std::make_unique<juce::AudioProcessorValueTreeState::SliderAttachment> (state, parameterID, slider);

    if (auto* parameter = state.getParameter (parameterID))
        slider.setDoubleClickReturnValue (true, (double) parameter->convertFrom0to1 (parameter->getDefaultValue()));

    slider.updateText();
}

void LabelledKnob::setAccent (juce::Colour colour)
{
    slider.setColour (juce::Slider::rotarySliderFillColourId, colour);
}

void LabelledKnob::resized()
{
    slider.setBounds (getLocalBounds().withTrimmedTop (16));
}

void LabelledKnob::paint (juce::Graphics& g)
{
    g.setColour (colours::dimText);
    g.setFont (uiFont (10.0f, true));
    g.drawText (text, getLocalBounds().removeFromTop (14), juce::Justification::centred, false);
}

//==============================================================================
void SpectrumDisplay::drawGrid (juce::Graphics& g) const
{
    g.fillAll (colours::background);

    const auto width = (float) getWidth();
    const auto height = (float) getHeight();

    for (int decade = 10; decade <= 10000; decade *= 10)
    {
        for (int multiple = 1; multiple < 10; ++multiple)
        {
            const auto frequency = (float) (decade * multiple);

            if (frequency <= kMinFrequency || frequency >= kMaxFrequency)
                continue;

            g.setColour (multiple == 1 ? colours::gridStrong : colours::grid);
            g.fillRect (std::round (frequencyToX (frequency, width)), 0.0f, 1.0f, height);
        }
    }

    g.setFont (uiFont (10.0f));

    for (int decibels = -18; decibels <= 18; decibels += 6)
    {
        const auto y = std::round (decibelsToY ((float) decibels, height));
        g.setColour (decibels == 0 ? colours::gridStrong.brighter (0.15f) : colours::grid);
        g.fillRect (0.0f, y, width, 1.0f);
        g.setColour (colours::dimText.withAlpha (0.8f));
        g.drawText ((decibels > 0 ? "+" : "") + juce::String (decibels),
                    juce::Rectangle<float> (5.0f, y - 13.0f, 30.0f, 12.0f), juce::Justification::centredLeft, false);
    }

    const std::pair<float, const char*> labels[] { { 50.0f, "50" }, { 100.0f, "100" }, { 200.0f, "200" }, { 500.0f, "500" },
                                                   { 1000.0f, "1k" }, { 2000.0f, "2k" }, { 5000.0f, "5k" }, { 10000.0f, "10k" } };
    g.setColour (colours::dimText);

    for (const auto& [frequency, label] : labels)
        g.drawText (label, juce::Rectangle<float> (40.0f, 12.0f)
                               .withCentre ({ frequencyToX (frequency, width), height - 9.0f }),
                    juce::Justification::centred, false);
}

//==============================================================================
SpectrumDisplay::SpectrumDisplay (VoxDynAudioProcessor& p) : processor (p)
{
    for (int b = 0; b < kNumBands; ++b)
    {
        auto& view = bands[(size_t) b];
        view.active = processor.apvts.getRawParameterValue (ids::band (b, ids::active));
        view.freq   = processor.apvts.getRawParameterValue (ids::band (b, ids::freq));
        view.gain   = processor.apvts.getRawParameterValue (ids::band (b, ids::gain));
        view.q      = processor.apvts.getRawParameterValue (ids::band (b, ids::q));
    }

    resoEnabled = processor.apvts.getRawParameterValue (ids::resoEnabled);
    resoMin     = processor.apvts.getRawParameterValue (ids::resoMinFreq);
    resoMax     = processor.apvts.getRawParameterValue (ids::resoMaxFreq);
    spectrumDb.fill (kSpectrumFloorDb);

    setOpaque (true);

    // Drop whatever piled up while no editor was open.
    while (processor.analyserFifo.pull (history.data(), kFftSize) > 0) {}
    history.fill (0.0f);

    startTimerHz (60);
}

SpectrumDisplay::~SpectrumDisplay()
{
    stopTimer();
}

float SpectrumDisplay::frequencyToX (float frequency, float width) noexcept
{
    return width * std::log (frequency / kMinFrequency) / std::log (kMaxFrequency / kMinFrequency);
}

float SpectrumDisplay::xToFrequency (float x, float width) noexcept
{
    return kMinFrequency * std::pow (kMaxFrequency / kMinFrequency, x / width);
}

float SpectrumDisplay::decibelsToY (float decibels, float height) noexcept
{
    return height * (0.5f - 0.5f * decibels / kCurveRangeDb);
}

float SpectrumDisplay::yToDecibels (float y, float height) noexcept
{
    return kCurveRangeDb * (1.0f - 2.0f * y / height);
}

void SpectrumDisplay::resized()
{
    gridImage = {};

    const auto columns = (size_t) juce::jmax (2, getWidth());
    columnFrequencies.resize (columns);

    for (size_t x = 0; x < columns; ++x)
        columnFrequencies[x] = (double) xToFrequency ((float) x, (float) (columns - 1));

    for (auto& view : bands)
    {
        view.staticDb.assign (columns, 0.0f);
        view.dynamicDb.assign (columns, 0.0f);
        view.cachedFreq = -1.0f; // forces a recalculation
    }

    staticSumDb.assign (columns, 0.0f);
    dynamicSumDb.assign (columns, 0.0f);
    spectrumY.assign (columns, (float) getHeight());
    resonanceDb.assign (columns, 0.0f);
    updateCurves();
}

//==============================================================================
void SpectrumDisplay::timerCallback()
{
    updateSpectrum();
    updateCurves();
    repaint();

    if (onFrame != nullptr)
        onFrame();
}

void SpectrumDisplay::updateSpectrum()
{
    std::array<float, kFftSize> incoming;

    for (int count; (count = processor.analyserFifo.pull (incoming.data(), kFftSize)) > 0;)
    {
        std::copy (history.begin() + count, history.end(), history.begin());
        std::copy (incoming.begin(), incoming.begin() + count, history.end() - count);
    }

    fftData.fill (0.0f);
    std::copy (history.begin(), history.end(), fftData.begin());
    window.multiplyWithWindowingTable (fftData.data(), (size_t) kFftSize);
    fft.performFrequencyOnlyForwardTransform (fftData.data(), true);

    const auto hostRate = processor.getSampleRate() > 0.0 ? processor.getSampleRate() : 48000.0;
    const auto binHz = hostRate / kFftSize;

    for (size_t k = 1; k < (size_t) kNumBins; ++k)
    {
        // Hann coherent gain compensation, plus the usual 3 dB per octave display tilt around 1 kHz.
        const auto tilt = 3.0f * std::log2 ((float) ((double) k * binHz) / 1000.0f);
        const auto level = juce::jmax (kSpectrumFloorDb,
                                       juce::Decibels::gainToDecibels (fftData[k] * 4.0f / kFftSize, -140.0f) + tilt);
        auto& shown = spectrumDb[k];
        shown += (level - shown) * (level > shown ? 0.55f : 0.12f);

        auto& cut = resonanceBins[k];
        cut += (processor.getResonanceAttenuationDb ((int) k) - cut) * 0.35f;
    }

    spectrumDb[0] = spectrumDb[1];

    // Resample both onto pixel columns: smooth interpolation where bins are wider than a pixel,
    // the loudest bin where several share one.
    const auto height = (float) getHeight();
    const auto columns = columnFrequencies.size();

    const auto sample = [] (const std::array<float, kNumBins>& data, double position, double span) noexcept
    {
        if (span <= 1.0)
        {
            const auto index = juce::jlimit (1, kNumBins - 3, (int) position);
            const auto t = juce::jlimit (0.0f, 1.0f, (float) (position - (double) index));
            const auto a = data[(size_t) index - 1], b = data[(size_t) index],
                       c = data[(size_t) index + 1], d = data[(size_t) index + 2];
            const auto cubic = b + 0.5f * t * (c - a + t * (2.0f * a - 5.0f * b + 4.0f * c - d + t * (3.0f * (b - c) + d - a)));
            return juce::jlimit (juce::jmin (b, c), juce::jmax (b, c), cubic);
        }

        const auto first = juce::jlimit (1, kNumBins - 1, (int) position);
        const auto last = juce::jlimit (first, kNumBins - 1, (int) (position + span));
        return *std::max_element (data.begin() + first, data.begin() + last + 1);
    };

    for (size_t x = 0; x < columns; ++x)
    {
        const auto position = columnFrequencies[x] / binHz;
        const auto next = columnFrequencies[juce::jmin (columns - 1, x + 1)] / binHz;
        const auto level = position < (double) kNumBins ? sample (spectrumDb, position, next - position) : kSpectrumFloorDb;
        spectrumY[x] = juce::jmap (level, kSpectrumFloorDb, 0.0f, height, 0.0f);
        resonanceDb[x] = position < (double) kNumBins ? sample (resonanceBins, position, next - position) : 0.0f;
    }
}

void SpectrumDisplay::computeResponse (const BandView& view, int band, float gainDb, double rate,
                                       std::vector<float>& destination) const
{
    using Coefficients = juce::dsp::IIR::Coefficients<double>;

    const auto frequency = limitFrequency ((double) view.freq->load(), rate);
    const auto q = (double) view.q->load();
    const auto gain = juce::Decibels::decibelsToGain ((double) gainDb);

    std::array<Coefficients::Ptr, 2> stages;

    switch (kBandDefaults[(size_t) band].type)
    {
        case BandType::highPass:
            stages[0] = Coefficients::makeHighPass (rate, frequency, q);
            stages[1] = Coefficients::makePeakFilter (rate, frequency, (double) kHighPassBellQ, gain);
            break;

        case BandType::peak:
            stages[0] = Coefficients::makePeakFilter (rate, frequency, q, gain);
            break;

        case BandType::highShelf:
            stages[0] = Coefficients::makeHighShelf (rate, frequency, q, gain);
            break;
    }

    for (size_t x = 0; x < columnFrequencies.size(); ++x)
    {
        const auto f = juce::jmin (columnFrequencies[x], rate * 0.4999);
        auto magnitude = 1.0;

        for (const auto& stage : stages)
            if (stage != nullptr)
                magnitude *= stage->getMagnitudeForFrequency (f, rate);

        destination[x] = (float) juce::Decibels::gainToDecibels (magnitude, -120.0);
    }
}

void SpectrumDisplay::updateCurves()
{
    const auto rate = processor.getFilterRate();
    std::fill (staticSumDb.begin(), staticSumDb.end(), 0.0f);
    std::fill (dynamicSumDb.begin(), dynamicSumDb.end(), 0.0f);

    for (int b = 0; b < kNumBands; ++b)
    {
        auto& view = bands[(size_t) b];
        const auto freq = view.freq->load(), gain = view.gain->load(), q = view.q->load();
        const auto active = view.active->load() > 0.5f;
        const auto dynamicGain = active ? processor.getBandDynamicGainDb (b) : 0.0f;

        const auto changed = ! (juce::exactlyEqual (freq, view.cachedFreq) && juce::exactlyEqual (gain, view.cachedGain)
                                && juce::exactlyEqual (q, view.cachedQ) && juce::exactlyEqual (rate, view.cachedRate));

        if (changed)
        {
            view.cachedFreq = freq;
            view.cachedGain = gain;
            view.cachedQ = q;
            view.cachedRate = rate;
            computeResponse (view, b, gain, rate, view.staticDb);
        }

        if (changed || active != view.wasActive || ! juce::exactlyEqual (dynamicGain, view.dynamicGain))
        {
            if (std::abs (dynamicGain) < 0.01f)
                view.dynamicDb = view.staticDb;
            else
                computeResponse (view, b, gain + dynamicGain, rate, view.dynamicDb);
        }

        view.dynamicGain = dynamicGain;
        view.wasActive = active;

        if (active)
        {
            juce::FloatVectorOperations::add (staticSumDb.data(), view.staticDb.data(), (int) staticSumDb.size());
            juce::FloatVectorOperations::add (dynamicSumDb.data(), view.dynamicDb.data(), (int) dynamicSumDb.size());
        }
    }
}

//==============================================================================
juce::Path SpectrumDisplay::createCurvePath (const std::vector<float>& decibels) const
{
    juce::Path path;
    path.preallocateSpace ((int) decibels.size() * 3 + 16);
    const auto height = (float) getHeight();

    for (size_t x = 0; x < decibels.size(); ++x)
    {
        // Kept just outside the component so that steep slopes still leave the view cleanly.
        const auto y = juce::jlimit (-20.0f, height + 20.0f, decibelsToY (decibels[x], height));

        if (x == 0)
            path.startNewSubPath (0.0f, y);
        else
            path.lineTo ((float) x, y);
    }

    return path;
}

juce::Point<float> SpectrumDisplay::getNodePosition (int band) const
{
    const auto& view = bands[(size_t) band];
    return { frequencyToX (view.freq->load(), (float) getWidth()), decibelsToY (view.gain->load(), (float) getHeight()) };
}

//==============================================================================
void SpectrumDisplay::paint (juce::Graphics& g)
{
    const auto scale = juce::jmax (1.0f, g.getInternalContext().getPhysicalPixelScaleFactor());
    const auto imageWidth = juce::roundToInt ((float) getWidth() * scale);
    const auto imageHeight = juce::roundToInt ((float) getHeight() * scale);

    if (gridImage.getWidth() != imageWidth || gridImage.getHeight() != imageHeight)
    {
        gridImage = juce::Image (juce::Image::RGB, imageWidth, imageHeight, true);
        juce::Graphics gridGraphics (gridImage);
        gridGraphics.addTransform (juce::AffineTransform::scale (scale));
        drawGrid (gridGraphics);
    }

    g.drawImage (gridImage, getLocalBounds().toFloat());
    drawSpectrum (g);
    drawResonanceOverlay (g);
    drawCurves (g);
    drawNodes (g);
}

void SpectrumDisplay::drawSpectrum (juce::Graphics& g) const
{
    const auto width = (float) getWidth();
    const auto height = (float) getHeight();

    juce::Path outline;
    outline.preallocateSpace ((int) spectrumY.size() * 3 + 16);
    outline.startNewSubPath (0.0f, spectrumY.front());

    for (size_t x = 1; x < spectrumY.size(); ++x)
        outline.lineTo ((float) x, spectrumY[x]);

    auto fill = outline;
    fill.lineTo (width, height);
    fill.lineTo (0.0f, height);
    fill.closeSubPath();

    g.setGradientFill ({ juce::Colour (0xff4a7bb5).withAlpha (0.42f), 0.0f, 0.0f,
                         juce::Colour (0xff24405f).withAlpha (0.10f), 0.0f, height, false });
    g.fillPath (fill);
    g.setColour (juce::Colour (0xff7fb2ea).withAlpha (0.45f));
    g.strokePath (outline, juce::PathStrokeType (1.0f));
}

void SpectrumDisplay::drawResonanceOverlay (juce::Graphics& g) const
{
    if (resoEnabled->load() < 0.5f)
        return;

    const auto width = (float) getWidth();
    const auto height = (float) getHeight();

    // Hangs from the top line, which stands for 0 dB of attenuation; 12 dB reaches 45 % down.
    const auto pixelsPerDb = height * 0.45f / kMaxResoCutDb;

    juce::Path edge;
    edge.preallocateSpace ((int) resonanceDb.size() * 3 + 16);
    edge.startNewSubPath (0.0f, resonanceDb.front() * pixelsPerDb);

    for (size_t x = 1; x < resonanceDb.size(); ++x)
        edge.lineTo ((float) x, resonanceDb[x] * pixelsPerDb);

    auto fill = edge;
    fill.lineTo (width, 0.0f);
    fill.lineTo (0.0f, 0.0f);
    fill.closeSubPath();

    g.setGradientFill ({ colours::magenta.withAlpha (0.50f), 0.0f, 0.0f,
                         colours::amber.withAlpha (0.45f), 0.0f, height * 0.40f, false });
    g.fillPath (fill);
    g.setColour (colours::magenta.withAlpha (0.75f));
    g.strokePath (edge, juce::PathStrokeType (1.2f));

    const float dashes[] { 3.0f, 4.0f };
    g.setFont (uiFont (9.5f, true));

    const auto low = juce::jmin (resoMin->load(), resoMax->load());
    const auto high = juce::jmax (resoMin->load(), resoMax->load());

    for (const auto isLow : { true, false })
    {
        const auto x = frequencyToX (isLow ? low : high, width);
        g.setColour (colours::magenta.withAlpha (0.40f));
        g.drawDashedLine ({ x, 0.0f, x, height }, dashes, 2, 1.0f);
        g.setColour (colours::magenta.withAlpha (0.75f));
        g.drawText (isLow ? "RESO MIN" : "RESO MAX",
                    juce::Rectangle<float> (isLow ? x + 5.0f : x - 65.0f, height - 32.0f, 60.0f, 12.0f),
                    isLow ? juce::Justification::centredLeft : juce::Justification::centredRight, false);
    }
}

void SpectrumDisplay::drawCurves (juce::Graphics& g) const
{
    const auto width = (float) getWidth();
    const auto height = (float) getHeight();
    const auto zeroY = decibelsToY (0.0f, height);

    const auto focus = hoveredBand >= 0 ? hoveredBand : processor.selectedBand.load();

    if (juce::isPositiveAndBelow (focus, kNumBands) && bands[(size_t) focus].wasActive)
    {
        g.setColour (bandColours[(size_t) focus].withAlpha (0.50f));
        g.strokePath (createCurvePath (bands[(size_t) focus].dynamicDb), juce::PathStrokeType (1.2f));
    }

    g.setColour (juce::Colours::white.withAlpha (0.32f));
    g.strokePath (createCurvePath (staticSumDb), juce::PathStrokeType (1.0f));

    const auto curve = createCurvePath (dynamicSumDb);

    auto fill = curve;
    fill.lineTo (width, zeroY);
    fill.lineTo (0.0f, zeroY);
    fill.closeSubPath();

    juce::ColourGradient gradient (colours::accent.withAlpha (0.28f), 0.0f, 0.0f,
                                   colours::accent.withAlpha (0.28f), 0.0f, height, false);
    gradient.addColour (0.5, colours::accent.withAlpha (0.02f));
    g.setGradientFill (gradient);
    g.fillPath (fill);

    const juce::PathStrokeType::JointStyle joint = juce::PathStrokeType::curved;
    g.setColour (colours::accent.withAlpha (0.10f));
    g.strokePath (curve, juce::PathStrokeType (8.0f, joint));
    g.setColour (colours::accent.withAlpha (0.25f));
    g.strokePath (curve, juce::PathStrokeType (4.0f, joint));
    g.setColour (juce::Colour (0xffd8f8ff));
    g.strokePath (curve, juce::PathStrokeType (1.7f, joint));
}

void SpectrumDisplay::drawNodes (juce::Graphics& g) const
{
    const auto height = (float) getHeight();
    const auto selected = processor.selectedBand.load();

    for (int b = 0; b < kNumBands; ++b)
    {
        const auto& view = bands[(size_t) b];
        const auto colour = bandColours[(size_t) b].withMultipliedAlpha (view.wasActive ? 1.0f : 0.35f);
        const auto centre = getNodePosition (b);

        if (std::abs (view.dynamicGain) > 0.05f)
        {
            const auto liveY = juce::jlimit (2.0f, height - 2.0f, decibelsToY (view.gain->load() + view.dynamicGain, height));
            g.setColour (colour.withAlpha (0.30f));
            g.drawLine (centre.x, centre.y, centre.x, liveY, 7.0f);
            g.setColour (colour);
            g.drawLine (centre.x, centre.y, centre.x, liveY, 2.5f);
            g.fillRoundedRectangle (juce::Rectangle<float> (13.0f, 3.0f).withCentre ({ centre.x, liveY }), 1.5f);
        }

        if (b == selected || b == hoveredBand)
        {
            const auto halo = juce::Rectangle<float> (1.0f, 1.0f).withCentre (centre).expanded (kNodeRadius + 5.0f);
            g.setColour (colour.withAlpha (b == selected ? 0.28f : 0.16f));
            g.fillEllipse (halo);

            if (b == selected)
            {
                g.setColour (colour.withAlpha (0.9f));
                g.drawEllipse (halo, 1.2f);
            }
        }

        const auto body = juce::Rectangle<float> (kNodeRadius * 2.0f, kNodeRadius * 2.0f).withCentre (centre);
        g.setColour (colours::background);
        g.fillEllipse (body.expanded (1.5f));
        g.setColour (colour);
        g.fillEllipse (body);
        g.setColour (colours::background);
        g.setFont (uiFont (11.0f, true));
        g.drawText (juce::String (b + 1), body, juce::Justification::centred, false);
    }

    const auto& deEsser = bands[(size_t) kDeEssBand];

    if (deEsser.dynamicGain < -0.2f)
    {
        const auto centre = getNodePosition (kDeEssBand);
        auto badge = juce::Rectangle<float> (46.0f, 16.0f).withCentre ({ centre.x, centre.y - 25.0f });
        badge = badge.constrainedWithin (getLocalBounds().toFloat().reduced (2.0f));

        g.setColour (bandColours[(size_t) kDeEssBand]);
        g.fillRoundedRectangle (badge, 4.0f);
        g.setColour (colours::background);
        g.setFont (uiFont (10.5f, true));
        g.drawText (juce::String (deEsser.dynamicGain, 1) + " dB", badge, juce::Justification::centred, false);
    }
}

//==============================================================================
juce::RangedAudioParameter* SpectrumDisplay::getBandParameter (int band, const char* suffix) const
{
    return processor.apvts.getParameter (ids::band (band, suffix));
}

int SpectrumDisplay::findNodeAt (juce::Point<float> position) const
{
    const auto selected = processor.selectedBand.load();
    auto best = -1;
    auto bestDistance = kNodeRadius + 7.0f;

    for (int b = 0; b < kNumBands; ++b)
    {
        // Where nodes overlap, the selected one stays easiest to grab.
        const auto distance = getNodePosition (b).getDistanceFrom (position) - (b == selected ? 3.0f : 0.0f);

        if (distance < bestDistance)
        {
            bestDistance = distance;
            best = b;
        }
    }

    return best;
}

void SpectrumDisplay::selectBand (int band)
{
    processor.selectedBand = band;

    if (onBandSelected != nullptr)
        onBandSelected (band);
}

void SpectrumDisplay::mouseMove (const juce::MouseEvent& e)
{
    hoveredBand = findNodeAt (e.position);
    setMouseCursor (hoveredBand >= 0 ? juce::MouseCursor::PointingHandCursor : juce::MouseCursor::NormalCursor);
}

void SpectrumDisplay::mouseExit (const juce::MouseEvent&)
{
    if (draggedBand < 0)
        hoveredBand = -1;
}

void SpectrumDisplay::mouseDown (const juce::MouseEvent& e)
{
    if (draggedBand >= 0)
        return;

    const auto band = findNodeAt (e.position);

    if (band < 0)
        return;

    selectBand (band);

    if (! e.mods.isLeftButtonDown())
        return;

    draggedBand = band;
    dragOffset = getNodePosition (band) - e.position;
    getBandParameter (band, ids::freq)->beginChangeGesture();
    getBandParameter (band, ids::gain)->beginChangeGesture();
}

void SpectrumDisplay::mouseDrag (const juce::MouseEvent& e)
{
    // Ignores the tiny movements that come with an ordinary click.
    if (draggedBand < 0 || ! e.mouseWasDraggedSinceMouseDown())
        return;

    const auto position = e.position + dragOffset;
    const auto width = (float) getWidth();

    setParameterFromUi (getBandParameter (draggedBand, ids::freq),
                        juce::jlimit (kMinFrequency, kMaxFrequency,
                                      xToFrequency (juce::jlimit (0.0f, width, position.x), width)));
    setParameterFromUi (getBandParameter (draggedBand, ids::gain),
                        juce::jlimit (-18.0f, 18.0f, yToDecibels (position.y, (float) getHeight())));
}

void SpectrumDisplay::mouseUp (const juce::MouseEvent& e)
{
    // With two buttons held, the drag lasts until the left one is released.
    if (draggedBand < 0 || ! e.mods.isLeftButtonDown())
        return;

    getBandParameter (draggedBand, ids::freq)->endChangeGesture();
    getBandParameter (draggedBand, ids::gain)->endChangeGesture();
    draggedBand = -1;
    hoveredBand = findNodeAt (e.position);
}

void SpectrumDisplay::mouseDoubleClick (const juce::MouseEvent& e)
{
    const auto band = findNodeAt (e.position);

    if (band < 0)
        return;

    auto* active = getBandParameter (band, ids::active);
    const auto turnOn = active->getValue() < 0.5f;

    active->beginChangeGesture();
    active->setValueNotifyingHost (turnOn ? 1.0f : 0.0f);
    active->endChangeGesture();
}

void SpectrumDisplay::mouseWheelMove (const juce::MouseEvent& e, const juce::MouseWheelDetails& wheel)
{
    const auto movement = wheel.isReversed ? -wheel.deltaY : wheel.deltaY;

    if (std::abs (movement) < 1.0e-5f)
        return;

    // Over a node the wheel picks it up; anywhere else it keeps acting on the selected band.
    const auto underMouse = draggedBand >= 0 ? draggedBand : findNodeAt (e.position);

    if (underMouse >= 0 && underMouse != processor.selectedBand.load())
        selectBand (underMouse);

    auto* q = getBandParameter (processor.selectedBand.load(), ids::q);
    const auto current = q->convertFrom0to1 (q->getValue());
    const auto speed = e.mods.isShiftDown() ? 0.4f : 1.6f;

    q->beginChangeGesture();
    setParameterFromUi (q, juce::jlimit (0.2f, 10.0f, current * std::exp2 (movement * speed)));
    q->endChangeGesture();
}

//==============================================================================
VoxDynAudioProcessorEditor::VoxDynAudioProcessorEditor (VoxDynAudioProcessor& p)
    : AudioProcessorEditor (p),
      processor (p),
      display (p),
      oversamplingAttachment  (p.apvts, ids::oversampling2x,   oversamplingButton),
      lookaheadAttachment     (p.apvts, ids::deEssLookahead,   lookaheadButton),
      resoAttachment          (p.apvts, ids::resoEnabled,      resoButton),
      deltaAttachment         (p.apvts, ids::resoDelta,        deltaButton),
      lookaheadTimeAttachment (p.apvts, ids::deEssLookaheadMs, lookaheadTime)
{
    setLookAndFeel (&lookAndFeel);

    for (auto* button : { &oversamplingButton, &lookaheadButton, &resoButton, &deltaButton, &bandActiveButton })
    {
        button->setClickingTogglesState (true);
        addAndMakeVisible (*button);
    }

    addAndMakeVisible (smartButton);
    addAndMakeVisible (analyseButton);
    addAndMakeVisible (lookaheadTime);
    addAndMakeVisible (display);

    lookaheadButton.setColour (juce::TextButton::buttonOnColourId, bandColours[(size_t) kDeEssBand]);
    resoButton.setColour (juce::TextButton::buttonOnColourId, colours::magenta);
    deltaButton.setColour (juce::TextButton::buttonOnColourId, colours::amber);
    smartButton.setColour (juce::TextButton::buttonOnColourId, bandColours[3]);
    smartButton.onClick = [this] { processor.applySmartAutoEq(); };
    analyseButton.setColour (juce::TextButton::buttonOnColourId, colours::accent);
    analyseButton.onClick = [this] { processor.toggleVocalAnalysis(); updateAnalyseButton(); };
    shownAnalyses = processor.getNumVocalAnalyses();

    for (auto* knob : { &freqKnob, &gainKnob, &qKnob, &rangeKnob, &threshKnob, &attackKnob, &releaseKnob, &outputKnob,
                        &depthKnob, &sharpnessKnob, &selectivityKnob, &minFreqKnob, &maxFreqKnob })
        addAndMakeVisible (*knob);

    auto& state = processor.apvts;
    outputKnob.attach (state, ids::outputGain);
    depthKnob.attach (state, ids::resoDepth);
    sharpnessKnob.attach (state, ids::resoSharpness);
    selectivityKnob.attach (state, ids::resoSelectivity);
    minFreqKnob.attach (state, ids::resoMinFreq);
    maxFreqKnob.attach (state, ids::resoMaxFreq);

    outputKnob.setAccent (colours::text);

    for (auto* knob : { &depthKnob, &sharpnessKnob, &selectivityKnob, &minFreqKnob, &maxFreqKnob })
        knob->setAccent (colours::magenta);

    display.onBandSelected = [this] (int band) { showBand (band); };
    display.onFrame = [this] { updateReadout(); updateAnalyseButton(); };

    showBand (juce::jlimit (0, kNumBands - 1, processor.selectedBand.load()));

    // The sliders built their text boxes before this look-and-feel existed.
    sendLookAndFeelChange();

    setResizable (false, false);
    setSize (980, 580);
}

VoxDynAudioProcessorEditor::~VoxDynAudioProcessorEditor()
{
    setLookAndFeel (nullptr);
}

void VoxDynAudioProcessorEditor::showBand (int band)
{
    if (band == shownBand)
        return;

    shownBand = band;

    auto& state = processor.apvts;
    const auto colour = bandColours[(size_t) band];

    const std::pair<LabelledKnob*, const char*> bindings[] {
        { &freqKnob, ids::freq }, { &gainKnob, ids::gain }, { &qKnob, ids::q }, { &rangeKnob, ids::dynRange },
        { &threshKnob, ids::thresh }, { &attackKnob, ids::attack }, { &releaseKnob, ids::release } };

    for (const auto& [knob, suffix] : bindings)
    {
        knob->attach (state, ids::band (band, suffix));
        knob->setAccent (colour);
    }

    bandActiveAttachment.reset();
    bandActiveAttachment = std::make_unique<ButtonAttachment> (state, ids::band (band, ids::active), bandActiveButton);
    bandActiveButton.setColour (juce::TextButton::buttonOnColourId, colour);

    updateReadout();
    repaint (readoutArea);
}

void VoxDynAudioProcessorEditor::updateReadout()
{
    const auto parameterText = [this] (const char* suffix)
    {
        return processor.apvts.getParameter (ids::band (shownBand, suffix))->getCurrentValueAsText();
    };

    std::array<juce::String, 5> latest { parameterText (ids::freq), parameterText (ids::gain), parameterText (ids::q),
                                         parameterText (ids::dynRange),
                                         signedDecibels (processor.getBandDynamicGainDb (shownBand)) };

    if (latest != readout)
    {
        readout = std::move (latest);
        repaint (readoutArea);
    }

    if (const auto latency = processor.getLatencySamples(); latency != shownLatency)
    {
        shownLatency = latency;
        repaint (latencyArea);
    }
}

void VoxDynAudioProcessorEditor::updateAnalyseButton()
{
    const auto listening = processor.isAnalysingVocal();
    const auto progress = listening ? processor.getVocalAnalysisProgress() : 0.0f;

    if (const auto analyses = processor.getNumVocalAnalyses(); analyses != shownAnalyses)
    {
        shownAnalyses = analyses;
        analysisMessageFrames = 150; // two and a half seconds at 60 Hz
    }
    else if (analysisMessageFrames > 0)
    {
        --analysisMessageFrames;
    }

    const auto text = listening ? (progress > 0.0f ? "LISTENING " + juce::String (juce::roundToInt (progress * 100.0f)) + "%"
                                                   : juce::String ("PLAY VOCAL..."))
                                : juce::String (analysisMessageFrames > 0 ? "EQ APPLIED" : "ANALYZE VOCAL");

    if (text != analyseButton.getButtonText())
    {
        analyseButton.getProperties().set (progressProperty, progress);
        analyseButton.setButtonText (text);
        analyseButton.repaint();
    }
}

void VoxDynAudioProcessorEditor::resized()
{
    auto area = getLocalBounds();
    headerArea = area.removeFromTop (48);
    auto strip = area.removeFromBottom (138);
    display.setBounds (area);

    auto header = headerArea.reduced (12, 11);
    smartButton.setBounds (header.removeFromRight (118));
    header.removeFromRight (6);
    analyseButton.setBounds (header.removeFromRight (118));
    header.removeFromRight (14);
    deltaButton.setBounds (header.removeFromRight (58));
    header.removeFromRight (6);
    resoButton.setBounds (header.removeFromRight (54));
    header.removeFromRight (14);
    lookaheadTime.setBounds (header.removeFromRight (62));
    header.removeFromRight (4);
    lookaheadButton.setBounds (header.removeFromRight (88));
    header.removeFromRight (14);
    oversamplingButton.setBounds (header.removeFromRight (58));
    header.removeFromRight (16);
    latencyArea = header.removeFromRight (100);

    strip.reduce (10, 10);
    readoutArea = strip.removeFromLeft (158);
    strip.removeFromLeft (8);
    resoArea = strip.removeFromRight (300);
    strip.removeFromRight (8);
    bandArea = strip;

    bandActiveButton.setBounds (readoutArea.getRight() - 46, readoutArea.getY() + 8, 38, 20);

    const auto layOut = [] (juce::Rectangle<int> section, std::initializer_list<LabelledKnob*> knobs)
    {
        section = section.reduced (4, 0).withTrimmedTop (24).withTrimmedBottom (6);
        const auto left = section.getX(), width = section.getWidth(), count = (int) knobs.size();
        auto index = 0;

        for (auto* knob : knobs)
        {
            const auto x0 = left + width * index / count;
            const auto x1 = left + width * (index + 1) / count;
            knob->setBounds (x0, section.getY(), x1 - x0, section.getHeight());
            ++index;
        }
    };

    layOut (bandArea, { &freqKnob, &gainKnob, &qKnob, &rangeKnob, &threshKnob, &attackKnob, &releaseKnob, &outputKnob });
    layOut (resoArea, { &depthKnob, &sharpnessKnob, &selectivityKnob, &minFreqKnob, &maxFreqKnob });
}

void VoxDynAudioProcessorEditor::paint (juce::Graphics& g)
{
    g.fillAll (colours::background);

    g.setGradientFill ({ juce::Colour (0xff152031), 0.0f, 0.0f, colours::background, 0.0f, (float) headerArea.getBottom(), false });
    g.fillRect (headerArea);

    auto brand = headerArea.reduced (14, 0);
    g.setColour (colours::text);
    g.setFont (uiFont (21.0f, true));
    g.drawText ("VoxDyn", brand.removeFromLeft (76), juce::Justification::centredLeft, false);
    g.setColour (colours::accent);
    g.drawText ("EQ", brand.removeFromLeft (34), juce::Justification::centredLeft, false);
    g.setColour (colours::dimText);
    g.setFont (uiFont (10.5f, true));
    g.drawText ("BUB LEON", brand.removeFromLeft (90).translated (0, 3), juce::Justification::centredLeft, false);

    g.setFont (uiFont (10.5f));
    g.drawText ("Latency " + juce::String (shownLatency) + " smp", latencyArea, juce::Justification::centredRight, false);

    for (const auto& section : { readoutArea, bandArea, resoArea })
    {
        const auto box = section.toFloat().reduced (0.5f);
        g.setColour (colours::panel);
        g.fillRoundedRectangle (box, 6.0f);
        g.setColour (colours::outline);
        g.drawRoundedRectangle (box, 6.0f, 1.0f);
    }

    const auto colour = bandColours[(size_t) shownBand];

    g.setFont (uiFont (10.5f, true));
    g.setColour (colour);
    g.drawText ("DYNAMIC EQ", bandArea.withHeight (24).withTrimmedLeft (12), juce::Justification::centredLeft, false);
    g.setColour (colours::magenta);
    g.drawText ("AUTO-RESO", resoArea.withHeight (24).withTrimmedLeft (12), juce::Justification::centredLeft, false);

    auto info = readoutArea.reduced (12, 8);
    g.setFont (uiFont (13.0f, true));
    g.setColour (colour);
    g.drawText (juce::String (shownBand + 1) + "  " + kBandDefaults[(size_t) shownBand].name,
                info.removeFromTop (20), juce::Justification::centredLeft, false);
    info.removeFromTop (5);

    const char* const captions[] { "Freq", "Gain", "Q", "Dyn Range", "Live GR" };
    const auto rowHeight = info.getHeight() / 5;

    for (size_t i = 0; i < readout.size(); ++i)
    {
        const auto row = info.removeFromTop (rowHeight);
        const auto isLive = i == readout.size() - 1;
        g.setFont (uiFont (11.5f));
        g.setColour (colours::dimText);
        g.drawText (captions[i], row, juce::Justification::centredLeft, false);
        g.setFont (uiFont (11.5f, true));
        g.setColour (isLive ? colour : colours::text);
        g.drawText (readout[i], row, juce::Justification::centredRight, false);
    }
}
