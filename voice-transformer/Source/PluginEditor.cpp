#include "PluginEditor.h"

namespace voxmorph
{
namespace
{
namespace colours
{
const juce::Colour background { 0xff15171b }, panel { 0xff1e2126 }, well { 0xff101215 }, outline { 0xff31363e };
const juce::Colour text { 0xffe6e8eb }, dim { 0xff98a0ab };
const juce::Colour dry { 0xff8b95a3 }, wet { 0xfff2a65a }, record { 0xffe5534b }, good { 0xff57c08a };
}
juce::Font font (float height, bool bold = false)
{
    return juce::Font (juce::FontOptions (height, bold ? juce::Font::bold : juce::Font::plain));
}
} // namespace

//==============================================================================
StudioLookAndFeel::StudioLookAndFeel()
{
    setColour (juce::ResizableWindow::backgroundColourId, colours::background);
    setColour (juce::ComboBox::backgroundColourId, colours::well);
    setColour (juce::ComboBox::outlineColourId, colours::outline);
    setColour (juce::ComboBox::textColourId, colours::text);
    setColour (juce::ComboBox::arrowColourId, colours::dim);
    setColour (juce::PopupMenu::backgroundColourId, colours::panel);
    setColour (juce::PopupMenu::textColourId, colours::text);
    setColour (juce::PopupMenu::highlightedBackgroundColourId, colours::outline);
    setColour (juce::TextButton::buttonColourId, colours::panel.brighter (0.08f));
    setColour (juce::TextButton::buttonOnColourId, colours::wet);
    setColour (juce::TextButton::textColourOffId, colours::text);
    setColour (juce::TextButton::textColourOnId, colours::well);
    setColour (juce::Slider::textBoxTextColourId, colours::text);
    setColour (juce::Slider::textBoxOutlineColourId, juce::Colours::transparentBlack);
    setColour (juce::Slider::rotarySliderFillColourId, colours::wet);
    setColour (juce::Label::textColourId, colours::dim);
    setColour (juce::ProgressBar::backgroundColourId, colours::well);
    setColour (juce::ProgressBar::foregroundColourId, colours::wet);
}

juce::Font StudioLookAndFeel::getTextButtonFont (juce::TextButton&, int) { return font (14.0f); }

void StudioLookAndFeel::drawButtonBackground (juce::Graphics& g, juce::Button& b, const juce::Colour& base, bool over, bool down)
{
    const auto area = b.getLocalBounds().toFloat().reduced (0.5f);
    g.setColour (base.withMultipliedAlpha (b.isEnabled() ? 1.0f : 0.5f).brighter (down ? 0.15f : over ? 0.07f : 0.0f));
    g.fillRoundedRectangle (area, 4.0f);
    g.setColour (b.hasKeyboardFocus (true) ? colours::wet : colours::outline);
    g.drawRoundedRectangle (area, 4.0f, 1.0f);
}

void StudioLookAndFeel::drawRotarySlider (juce::Graphics& g, int x, int y, int w, int h, float position, float startAngle, float endAngle, juce::Slider& s)
{
    const auto area = juce::Rectangle<int> (x, y, w, h).toFloat().reduced (6.0f);
    const float radius = juce::jmin (area.getWidth(), area.getHeight()) * 0.5f;
    const auto centre = area.getCentre();
    const float angle = startAngle + position * (endAngle - startAngle);
    const auto arc = [&] (float from, float to, juce::Colour c)
    {
        juce::Path p;
        p.addCentredArc (centre.x, centre.y, radius, radius, 0.0f, juce::jmin (from, to), juce::jmax (from, to), true);
        g.setColour (c);
        g.strokePath (p, { 3.5f, juce::PathStrokeType::curved, juce::PathStrokeType::rounded });
    };
    // Fill from the neutral position, so bipolar controls read correctly.
    const double origin = s.getMinimum() < 0.0 ? 0.0 : s.getMinimum();
    const float originAngle = startAngle + (float) s.valueToProportionOfLength (origin) * (endAngle - startAngle);
    arc (startAngle, endAngle, colours::outline);
    arc (originAngle, angle, s.findColour (juce::Slider::rotarySliderFillColourId));

    g.setColour (colours::panel.brighter (0.12f));
    g.fillEllipse (juce::Rectangle<float> (2.0f * (radius - 7.0f), 2.0f * (radius - 7.0f)).withCentre (centre));
    g.setColour (colours::text);
    g.drawLine ({ centre.getPointOnCircumference (radius * 0.35f, angle), centre.getPointOnCircumference (radius - 9.0f, angle) }, 2.5f);
}

//==============================================================================
WaveformView::WaveformView (VoxMorphProcessor& p) : processor (p)
{
    setTooltip ("Click to set where Preview starts");
}

void WaveformView::refresh()
{
    const auto newState = processor.getState();
    auto newTake = processor.getTake();
    if (newState != state || newTake != take)
        cacheDirty = true;
    state = newState;
    take = std::move (newTake);

    if (state == State::Recording)
    {
        liveSeconds = processor.getLiveCapture (live);
        cacheDirty = true;
    }
    const double newPlayhead = processor.getPlayheadSeconds();
    if (cacheDirty || newPlayhead != playhead)
        repaint();
    playhead = newPlayhead;
}

void WaveformView::mouseDown (const juce::MouseEvent& e)
{
    const auto plot = plotArea();
    if (take != nullptr && plot.getWidth() > 0)
        processor.seekPreview (juce::jlimit (0.0, 0.9999, (double) (e.x - plot.getX()) / plot.getWidth()) * take->lengthSeconds());
}

void WaveformView::drawLane (juce::Graphics& g, juce::Rectangle<float> area, const std::vector<Take::PeakPair>& peaks, juce::Colour colour)
{
    const float mid = area.getCentreY(), half = area.getHeight() * 0.46f;
    g.setColour (colours::outline);
    g.fillRect (area.getX(), mid, area.getWidth(), 1.0f);
    if (peaks.empty())
        return;
    g.setColour (colour);
    const int width = (int) area.getWidth();
    for (int x = 0; x < width; ++x)
    {
        const size_t from = (size_t) x * peaks.size() / (size_t) width;
        const size_t to = juce::jmax (from + 1, (size_t) (x + 1) * peaks.size() / (size_t) width);
        float low = 1.0f, high = -1.0f;
        for (size_t i = from; i < to; ++i) { low = juce::jmin (low, peaks[i].low); high = juce::jmax (high, peaks[i].high); }
        const float top = mid - half * juce::jlimit (-1.0f, 1.0f, high), bottom = mid - half * juce::jlimit (-1.0f, 1.0f, low);
        g.fillRect (area.getX() + (float) x, top, 1.0f, juce::jmax (1.0f, bottom - top));
    }
}

void WaveformView::paintWaves (juce::Graphics& g)
{
    g.fillAll (colours::background);
    g.setColour (colours::well);
    g.fillRoundedRectangle (getLocalBounds().toFloat(), 6.0f);

    auto plot = plotArea().toFloat();
    if (state == State::Recording)
    {
        drawLane (g, plot, live, colours::record);
        g.setColour (colours::text);
        g.setFont (font (14.0f));
        g.drawText (processor.isArmed() ? juce::String ("Armed: press play in your DAW") : "Capturing  " + juce::String (liveSeconds, 1) + " s",
                    plot.reduced (4.0f), juce::Justification::topLeft);
        return;
    }
    if (take == nullptr)
    {
        g.setColour (colours::dim);
        g.setFont (font (15.0f));
        g.drawText ("Press Capture, then play the vocal you want to transform", plot, juce::Justification::centred);
        return;
    }
    const auto top = plot.removeFromTop (plot.getHeight() * 0.5f);
    drawLane (g, top, take->dryPeaks, colours::dry);
    drawLane (g, plot, take->wetPeaks, colours::wet);
    g.setFont (font (12.0f));
    g.setColour (colours::dim);
    g.drawText ("Dry", top, juce::Justification::topLeft);
    g.drawText (juce::String (take->lengthSeconds(), 1) + " s", top, juce::Justification::topRight);
    g.drawText (take->hasWet() ? "Processed" : "Not processed yet", plot, juce::Justification::topLeft);
}

void WaveformView::paint (juce::Graphics& g)
{
    // The waves are cached, so that moving the playhead costs one image blit.
    const float scale = g.getInternalContext().getPhysicalPixelScaleFactor();
    const int w = juce::roundToInt ((float) getWidth() * scale), h = juce::roundToInt ((float) getHeight() * scale);
    if (w <= 0 || h <= 0)
        return;
    if (cacheDirty || cache.getWidth() != w || cache.getHeight() != h)
    {
        cache = juce::Image (juce::Image::RGB, w, h, true);
        juce::Graphics cg (cache);
        cg.addTransform (juce::AffineTransform::scale (scale));
        paintWaves (cg);
        cacheDirty = false;
    }
    g.drawImage (cache, getLocalBounds().toFloat());

    if (take != nullptr && playhead >= 0.0 && state != State::Recording)
    {
        const auto plot = plotArea().toFloat();
        g.setColour (colours::text);
        g.fillRect (plot.getX() + plot.getWidth() * (float) (playhead / take->lengthSeconds()), plot.getY(), 1.5f, plot.getHeight());
    }
}

//==============================================================================
void LevelMeter::push (int channel, float peak)
{
    const float db = juce::Decibels::gainToDecibels (peak, -60.0f);
    levelDb[channel] = juce::jmax (db, levelDb[channel] - 1.2f); // 36 dB/s fall at 30 Hz
    repaint();
}

void LevelMeter::paint (juce::Graphics& g)
{
    auto area = getLocalBounds();
    g.setColour (colours::dim);
    g.setFont (font (12.0f));
    g.drawText (name, area.removeFromBottom (18), juce::Justification::centred);
    auto bars = area.toFloat();
    const float width = juce::jmin (12.0f, bars.getWidth() / (float) numChannels - 3.0f);
    bars = bars.withSizeKeepingCentre ((width + 3.0f) * (float) numChannels - 3.0f, bars.getHeight());
    for (int ch = 0; ch < numChannels; ++ch)
    {
        const auto bar = bars.removeFromLeft (width);
        bars.removeFromLeft (3.0f);
        g.setColour (colours::well);
        g.fillRoundedRectangle (bar, 2.0f);
        const float fill = juce::jlimit (0.0f, 1.0f, (levelDb[ch] + 60.0f) / 66.0f); // -60..+6 dB
        g.setColour (levelDb[ch] > 0.0f ? colours::record : colours::good);
        g.fillRoundedRectangle (bar.withTop (bar.getBottom() - fill * bar.getHeight()), 2.0f);
    }
}

//==============================================================================
Knob::Knob (juce::AudioProcessorValueTreeState& state, const char* id, const juce::String& title, const juce::String& unit)
    : attachment (state, id, slider)
{
    slider.setTextValueSuffix (" " + unit);
    slider.setTitle (title);
    slider.setColour (juce::Slider::textBoxOutlineColourId, juce::Colours::transparentBlack);
    slider.setDoubleClickReturnValue (true, state.getParameter (id)->convertFrom0to1 (state.getParameter (id)->getDefaultValue()));
    label.setText (title, juce::dontSendNotification);
    label.setJustificationType (juce::Justification::centred);
    label.setFont (font (13.0f));
    addAndMakeVisible (slider);
    addAndMakeVisible (label);
}

void Knob::resized()
{
    auto area = getLocalBounds();
    label.setBounds (area.removeFromTop (20));
    slider.setTextBoxStyle (juce::Slider::TextBoxBelow, false, juce::jmin (80, area.getWidth()), 20);
    slider.setBounds (area);
}

//==============================================================================
VoxMorphEditor::VoxMorphEditor (VoxMorphProcessor& p)
    : AudioProcessorEditor (p), processor (p), waveform (p),
      transpose (p.apvts, ids::transpose, "Transpose", "st"),
      tone (p.apvts, ids::tone, "Tone", "%"),
      mix (p.apvts, ids::mix, "Mix", "%"),
      gain (p.apvts, ids::gain, "Gain", "dB"),
      presetAttachment (p.apvts, ids::preset, (presetBox.addItemList (presetNames(), 1), presetBox)),
      doublerAttachment (p.apvts, ids::doubler, (doublerButton.setClickingTogglesState (true), doublerButton))
{
    setLookAndFeel (&look);
    presetBox.setTitle ("Preset");
    status.setFont (font (13.0f));
    status.setMinimumHorizontalScale (0.8f);
    captureButton.setColour (juce::TextButton::buttonOnColourId, colours::record);
    captureButton.setColour (juce::TextButton::textColourOnId, juce::Colours::white);
    previewButton.setTooltip ("Plays the take while the DAW is stopped");
    progressBar.setPercentageDisplay (true);

    for (auto* c : std::initializer_list<juce::Component*> { &presetBox, &loadButton, &waveform, &captureButton, &processButton, &previewButton,
             &clearButton, &status, &transpose, &tone, &mix, &gain, &doublerButton, &inputMeter, &outputMeter })
        addAndMakeVisible (c);
    addChildComponent (progressBar);

    loadButton.onClick = [this] { modelButtonClicked(); };
    clearButton.onClick = [this] { processor.clear(); };
    previewButton.onClick = [this] { processor.setPreview (! processor.isPreviewing()); };
    captureButton.onClick = [this] { processor.getState() == State::Recording ? processor.stopCapture() : processor.startCapture(); };
    processButton.onClick = [this] { processor.getState() == State::Processing ? processor.cancelProcessing() : processor.startProcessing(); };

    // Only once an editor opens, so that plugin scans never load CUDA.
    processor.probeHardware();
    processor.loadSelectedModel();
    presetBox.onChange = [this] { processor.loadSelectedModel(); };
    setResizable (true, true);
    setResizeLimits (720, 460, 1600, 1100);
    setSize (900, 560);
    refresh();
    startTimerHz (30);
}

VoxMorphEditor::~VoxMorphEditor()
{
    stopTimer();
    setLookAndFeel (nullptr);
}

void VoxMorphEditor::modelButtonClicked()
{
    const int slot = processor.getPreset();
    const auto choose = [this, slot]
    {
        chooser = std::make_unique<juce::FileChooser> ("Model for " + presetNames()[slot], processor.getModelForSlot (slot), "*.onnx");
        chooser->launchAsync (juce::FileBrowserComponent::openMode | juce::FileBrowserComponent::canSelectFiles, [this, slot] (const juce::FileChooser& fc)
        {
            if (fc.getResult().existsAsFile())
                processor.setModelForSlot (slot, fc.getResult());
        });
    };
    if (processor.getModelForSlot (slot) == juce::File())
    {
        choose();
        return;
    }
    juce::PopupMenu menu;
    menu.addItem ("Replace model...", choose);
    menu.addItem ("Remove model from " + presetNames()[slot], [this, slot] { processor.setModelForSlot (slot, {}); });
    menu.showMenuAsync (juce::PopupMenu::Options().withTargetComponent (loadButton).withDeletionCheck (*this));
}

juce::String VoxMorphEditor::describeStatus (const Take* take, const InferenceEngine::Status& engine) const
{
    const auto state = processor.getState();
    if (state == State::Recording)
        return processor.isArmed() ? "Waiting for the DAW to play" : "Recording the dry vocal. It passes through unchanged.";
    if (state == State::Processing)
        return "Transforming to " + presetNames()[processor.getPreset()];
    if (const auto message = processor.getMessage(); message.isNotEmpty())
        return message;
    if (engine.error.isNotEmpty())
        return engine.error;
    if (take == nullptr)
        return "Ready to capture";
    if (! take->hasWet())
        return "Captured. Press Process to transform it.";
    if (take->wetPreset != processor.getPreset())
        return "The preset has changed. Press Process to apply it.";
    return presetNames()[take->wetPreset] + " made with " + take->wetBackend;
}

void VoxMorphEditor::refresh()
{
    const auto state = processor.getState();
    const auto take = processor.getTake();
    const auto engine = processor.getEngineStatus();
    waveform.refresh();

    captureButton.setButtonText (state == State::Recording ? "Stop" : "Capture");
    captureButton.setToggleState (state == State::Recording, juce::dontSendNotification);
    captureButton.setEnabled (state != State::Processing);
    processButton.setButtonText (state == State::Processing ? "Cancel" : "Process");
    processButton.setEnabled (state == State::Processing || (take != nullptr && state != State::Recording));
    previewButton.setToggleState (processor.isPreviewing(), juce::dontSendNotification);
    previewButton.setButtonText (processor.isPreviewing() ? "Pause" : "Preview");
    previewButton.setEnabled (state == State::Ready || processor.isPreviewing());
    clearButton.setEnabled (take != nullptr || state == State::Recording);

    progressValue = processor.getProgress();
    progressBar.setVisible (state == State::Processing);
    const auto text = describeStatus (take.get(), engine);
    status.setText (text, juce::dontSendNotification);
    status.setTooltip (text);

    const auto model = processor.getModelForSlot (processor.getPreset());
    loadButton.setButtonText (model == juce::File() ? juce::String ("Load .ONNX (Later)") : model.getFileName());
    loadButton.setTooltip (model == juce::File() ? juce::String ("No model in this slot: the built-in stub is used") : model.getFullPathName());

    juce::String badge = "Stub Mode";
    auto colour = colours::dim;
    if (engine.device == Device::tensorRt)  { badge = "TensorRT Ready"; colour = colours::good; }
    else if (engine.device == Device::cpu)  { badge = "ONNX on CPU";    colour = colours::wet; }
    else if (engine.gpuReady)               { badge = "CUDA Ready";     colour = colours::good; }
    else if (! engine.probed)               { badge = "Checking GPU"; }
    if (badge != badgeText || colour != badgeColour)
    {
        badgeText = badge;
        badgeColour = colour;
        repaint (badgeArea);
    }

    inputMeter.push (0, processor.inputMeter.take());
    for (int ch = 0; ch < 2; ++ch)
        outputMeter.push (ch, processor.outputMeter[ch].take());
}

void VoxMorphEditor::paint (juce::Graphics& g)
{
    g.fillAll (colours::background);
    g.setColour (colours::panel);
    g.fillRect (getLocalBounds().removeFromTop (52));
    g.fillRect (getLocalBounds().removeFromBottom (150));

    g.setColour (colours::text);
    g.setFont (font (20.0f, true));
    g.drawText ("VoxMorph", 16, 0, 120, 52, juce::Justification::centredLeft);

    g.setColour (colours::well);
    g.fillRoundedRectangle (badgeArea.toFloat(), 4.0f);
    g.setColour (badgeColour);
    g.fillEllipse (badgeArea.toFloat().removeFromLeft (26.0f).withSizeKeepingCentre (8.0f, 8.0f));
    g.setFont (font (13.0f));
    g.drawText (badgeText, badgeArea.withTrimmedLeft (26), juce::Justification::centredLeft);
}

void VoxMorphEditor::resized()
{
    auto area = getLocalBounds();
    auto header = area.removeFromTop (52).reduced (16, 11);
    header.removeFromLeft (124);
    badgeArea = header.removeFromRight (136);
    header.removeFromRight (10);
    loadButton.setBounds (header.removeFromRight (juce::jmin (200, header.getWidth() / 2)));
    header.removeFromRight (10);
    presetBox.setBounds (header.withWidth (juce::jmin (260, header.getWidth())));

    auto strip = area.removeFromBottom (150).reduced (16, 12);
    inputMeter.setBounds (strip.removeFromLeft (36));
    outputMeter.setBounds (strip.removeFromRight (36));
    strip.reduce (12, 0);
    const int cell = strip.getWidth() / 5;
    for (auto* knob : { &transpose, &tone, &mix, &gain })
        knob->setBounds (strip.removeFromLeft (cell));
    doublerButton.setBounds (strip.withSizeKeepingCentre (juce::jmin (100, strip.getWidth()), 32));

    auto row = area.removeFromBottom (52).reduced (16, 9);
    for (auto* button : { &captureButton, &processButton, &previewButton, &clearButton })
    {
        button->setBounds (row.removeFromLeft (92));
        row.removeFromLeft (8);
    }
    progressBar.setBounds (row.removeFromRight (180).reduced (0, 5));
    row.removeFromRight (8);
    status.setBounds (row);
    waveform.setBounds (area.reduced (16, 0).withTrimmedTop (14));
}
} // namespace voxmorph
