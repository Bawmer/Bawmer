#include "Editor.h"

namespace
{
    // The same palette as the Stem Studio app (stemstudio/static/styles.css)
    const juce::Colour bg (0xff17181b), panel (0xff1e2024), raised (0xff282a30), line (0xff32353c), edge (0xff6f7580),
        text (0xffeceded), soft (0xffa9aeb8), bad (0xffff8d7e), good (0xff6fd08c), warn (0xfff0b958);
    constexpr int rowHeight = 38, nameWidth = 168, mixWidth = 66, handlesWidth = 136;

    juce::Font font (float size, bool bold = false)
    {
        return juce::Font (juce::FontOptions (size, bold ? juce::Font::bold : juce::Font::plain));
    }

    juce::String clock (double seconds)
    {
        const auto s = static_cast<int> (juce::jmax (0.0, seconds));
        return juce::String (s / 60) + ":" + juce::String (s % 60).paddedLeft ('0', 2);
    }

    juce::String tempo (double bpm) { return juce::String (bpm, 2).trimCharactersAtEnd ("0").trimCharactersAtEnd (".") + " BPM"; }

    void style (juce::Label& l, float size, juce::Colour c, bool bold = false)
    {
        l.setFont (font (size, bold));
        l.setColour (juce::Label::textColourId, c);
        l.setBorderSize ({});
        l.setMinimumHorizontalScale (1.0f);
        l.setInterceptsMouseClicks (false, false);
    }
}

// ---------------------------------------------------------------------------------------------
Look::Look()
{
    setColourScheme ({ bg, panel, raised, edge, text, raised, juce::Colour (0xff17181b), text, text });
    setColour (juce::TextButton::buttonColourId, raised);
    setColour (juce::TextButton::textColourOffId, text);
    setColour (juce::ComboBox::backgroundColourId, bg);
    setColour (juce::ComboBox::outlineColourId, edge);
    setColour (juce::ToggleButton::tickDisabledColourId, edge);
    setColour (juce::PopupMenu::highlightedBackgroundColourId, line);
    setColour (juce::PopupMenu::highlightedTextColourId, text);
    setColour (juce::ScrollBar::thumbColourId, edge);
    setColour (juce::TooltipWindow::backgroundColourId, raised);
}

juce::Font Look::getTextButtonFont (juce::TextButton&, int height) { return font (height < 24 ? 12.0f : 14.0f); }
juce::Font Look::getComboBoxFont (juce::ComboBox&) { return font (14.0f); }

void Look::drawButtonBackground (juce::Graphics& g, juce::Button& b, const juce::Colour& colour, bool over, bool down)
{
    auto fill = colour;
    if (! b.isEnabled())
        fill = raised.withAlpha (0.5f);
    else if (down)
        fill = fill.darker (0.15f);
    else if (over)
        fill = fill.brighter (0.12f);
    g.setColour (fill);
    g.fillRoundedRectangle (b.getLocalBounds().toFloat(), 6.0f);
    if (b.hasKeyboardFocus (true))
    {
        g.setColour (text);
        g.drawRoundedRectangle (b.getLocalBounds().toFloat().reduced (1.0f), 5.0f, 1.5f);
    }
}

// ---------------------------------------------------------------------------------------------
bool DragHandle::dragging = false;

DragHandle::DragHandle (const juce::String& label, std::function<juce::StringArray()> filesToDrag)
    : text (label), files (std::move (filesToDrag))
{
    setMouseCursor (juce::MouseCursor::DraggingHandCursor);
    setTooltip ("Drag onto a track or an empty area in your DAW");
}

void DragHandle::paint (juce::Graphics& g)
{
    const auto area = getLocalBounds().toFloat().reduced (0.5f);
    g.setColour (isMouseOver() ? line : raised);
    g.fillRoundedRectangle (area, 6.0f);
    g.setColour (soft);
    for (int i = 0; i < 6; ++i) // grip
        g.fillEllipse (9.0f + 4.0f * static_cast<float> (i % 2), area.getCentreY() - 6.0f + 5.0f * static_cast<float> (i / 2), 2.0f, 2.0f);
    g.setColour (::text);
    g.setFont (font (13.0f));
    g.drawText (text, getLocalBounds().withTrimmedLeft (22).withTrimmedRight (6), juce::Justification::centredLeft);
}

void DragHandle::mouseDrag (const juce::MouseEvent& e)
{
    if (dragging || e.getDistanceFromDragStart() < 4)
        return;
    const auto list = files();
    if (list.isEmpty())
        return;
    dragging = true;
    if (! juce::DragAndDropContainer::performExternalDragDropOfFiles (list, false, this, [] { dragging = false; }))
        dragging = false;
}

// ---------------------------------------------------------------------------------------------
TrackRow::TrackRow (const Session::Track& t, double seconds, float waveZoom, std::function<void()> onMix, std::function<void (double)> onSeek)
    : track (t), seek (std::move (onSeek)), zoom (waveZoom), length (seconds)
{
    for (auto* b : { &solo, &mute })
    {
        b->setClickingTogglesState (true);
        b->onClick = onMix;
        addAndMakeVisible (b);
    }
    solo.setColour (juce::TextButton::buttonOnColourId, warn);
    solo.setColour (juce::TextButton::textColourOnId, bg);
    solo.setTooltip ("Solo");
    solo.setTitle ("Solo " + t.label);
    mute.setColour (juce::TextButton::buttonOnColourId, bad);
    mute.setColour (juce::TextButton::textColourOnId, bg);
    mute.setTooltip ("Mute");
    mute.setTitle ("Mute " + t.label);

    audio = std::make_unique<DragHandle> ("Audio", [f = t.audio] { return juce::StringArray (f.getFullPathName()); });
    addAndMakeVisible (*audio);
    if (t.midi != juce::File())
    {
        midi = std::make_unique<DragHandle> ("MIDI", [f = t.midi] { return juce::StringArray (f.getFullPathName()); });
        midi->setTooltip (juce::String (t.notes) + " notes. Drag onto an instrument track in your DAW");
        addAndMakeVisible (*midi);
    }
}

juce::Rectangle<int> TrackRow::wave() const
{
    return getLocalBounds().withTrimmedLeft (nameWidth + mixWidth).withTrimmedRight (handlesWidth).reduced (0, 4);
}

int TrackRow::playheadX() const
{
    const auto w = wave();
    return w.getX() + juce::roundToInt (length > 0 ? playhead / length * w.getWidth() : 0.0);
}

void TrackRow::resized()
{
    auto r = getLocalBounds().withTrimmedLeft (nameWidth);
    auto buttons = r.removeFromLeft (mixWidth).withSizeKeepingCentre (mixWidth, 22);
    solo.setBounds (buttons.removeFromLeft (26));
    mute.setBounds (buttons.withTrimmedLeft (4).removeFromLeft (26));
    auto handles = r.removeFromRight (handlesWidth).withTrimmedLeft (10).withSizeKeepingCentre (handlesWidth - 10, 26);
    audio->setBounds (handles.removeFromLeft (62));
    if (midi != nullptr)
        midi->setBounds (handles.withTrimmedLeft (4));

    shape.clear();
    const auto w = wave().toFloat();
    const auto n = track.peaks.size();
    if (n == 0 || w.getWidth() < 2)
        return;
    const auto columns = static_cast<size_t> (w.getWidth());
    const auto y = [&] (float v) { return w.getCentreY() - juce::jlimit (-1.0f, 1.0f, v * zoom) * w.getHeight() * 0.5f; };
    for (size_t x = 0; x < columns; ++x)
    {
        juce::Range<float> range = track.peaks[x * n / columns];
        for (auto i = x * n / columns; i < juce::jmax (x * n / columns + 1, (x + 1) * n / columns); ++i)
            range = range.getUnionWith (track.peaks[i]);
        const auto top = y (range.getEnd());
        shape.addRectangle (w.getX() + static_cast<float> (x), top, 1.0f, juce::jmax (1.0f, y (range.getStart()) - top));
    }
}

void TrackRow::paint (juce::Graphics& g)
{
    const auto alpha = track.silent ? 0.45f : 1.0f;
    g.setColour (track.colour.withMultipliedAlpha (alpha));
    g.fillRoundedRectangle (4.0f, 10.0f, 4.0f, static_cast<float> (getHeight()) - 20.0f, 2.0f);
    g.setColour (track.silent ? soft : text);
    g.setFont (font (14.0f));
    const juce::Rectangle<int> name (18, 0, nameWidth - 26, getHeight());
    if (track.silent)
    {
        g.drawText (track.label, name.withHeight (getHeight() / 2 + 2), juce::Justification::bottomLeft);
        g.setFont (font (11.5f));
        g.drawText ("not in this song", name.withTrimmedTop (getHeight() / 2 + 2), juce::Justification::topLeft);
    }
    else
        g.drawText (track.label, name, juce::Justification::centredLeft);

    g.setColour (panel);
    g.fillRect (wave());
    g.setColour (track.colour.withMultipliedAlpha (heard ? alpha : 0.25f));
    g.fillPath (shape);
    g.setColour (text);
    g.fillRect (playheadX(), wave().getY(), 1, wave().getHeight());
}

void TrackRow::mouseDown (const juce::MouseEvent& e)
{
    const auto w = wave();
    if (length > 0 && w.contains (e.getMouseDownPosition()))
        seek (juce::jlimit (0.0, 1.0, (e.x - w.getX()) / static_cast<double> (juce::jmax (1, w.getWidth()))) * length);
}

void TrackRow::setPlayhead (double seconds)
{
    const auto before = playheadX();
    playhead = seconds;
    const auto after = playheadX();
    if (before == after)
        return;
    repaint (before, 0, 1, getHeight());
    repaint (after, 0, 1, getHeight());
}

void TrackRow::setHeard (bool b)
{
    if (std::exchange (heard, b) != b)
        repaint();
}

// ---------------------------------------------------------------------------------------------
ChordLane::ChordLane (std::function<void (double)> onSeek)
    : seek (std::move (onSeek)),
      midi ("MIDI", [this] { return session != nullptr ? juce::StringArray (session->chordMidi.getFullPathName()) : juce::StringArray(); })
{
    midi.setTooltip ("Drag the chords onto an instrument track in your DAW");
    addChildComponent (midi);
}

void ChordLane::setSession (std::shared_ptr<const Session> s)
{
    session = std::move (s);
    current = -1;
    midi.setVisible (session != nullptr && session->chordMidi != juce::File());
    repaint();
}

juce::Rectangle<int> ChordLane::lane() const
{
    return getLocalBounds().withTrimmedLeft (nameWidth + mixWidth).withTrimmedRight (handlesWidth).reduced (0, 4);
}

int ChordLane::at (double seconds) const
{
    const auto r = lane();
    return r.getX() + juce::roundToInt (session->seconds > 0 ? seconds / session->seconds * r.getWidth() : 0.0);
}

void ChordLane::resized()
{
    // below the MIDI handles of the tracks
    midi.setBounds (getLocalBounds().removeFromRight (handlesWidth).withTrimmedLeft (76).withSizeKeepingCentre (handlesWidth - 76, 26));
}

void ChordLane::paint (juce::Graphics& g)
{
    if (session == nullptr)
        return;
    g.setFont (font (14.0f));
    g.setColour (text);
    g.drawText ("Chords", 18, 0, 64, getHeight(), juce::Justification::centredLeft);
    if (juce::isPositiveAndBelow (current, static_cast<int> (session->chords.size())))
    {
        g.setFont (font (17.0f, true));
        g.drawText (session->chords[static_cast<size_t> (current)].name, nameWidth - 40, 0, mixWidth + 30, getHeight(),
                    juce::Justification::centredLeft);
    }
    g.setFont (font (12.5f));
    for (size_t i = 0; i < session->chords.size(); ++i)
    {
        const auto& chord = session->chords[i];
        const auto x = at (chord.start);
        const juce::Rectangle<int> box (x, lane().getY(), juce::jmax (1, at (chord.end) - x - 1), lane().getHeight());
        const auto now = static_cast<int> (i) == current;
        g.setColour (now ? text : raised);
        g.fillRoundedRectangle (box.toFloat(), 3.0f);
        // A name that does not fit is left out rather than cut: "Am" cut to "A" would be another chord.
        if (juce::GlyphArrangement::getStringWidth (g.getCurrentFont(), chord.name) + 7.0f <= static_cast<float> (box.getWidth()))
        {
            g.setColour (now ? bg : text);
            g.drawText (chord.name, box.withTrimmedLeft (4), juce::Justification::centredLeft, false);
        }
    }
}

void ChordLane::mouseDown (const juce::MouseEvent& e)
{
    if (session != nullptr && lane().contains (e.getPosition()))
        for (const auto& chord : session->chords)
            if (e.x >= at (chord.start) && e.x < at (chord.end))
                return seek (chord.start);
}

void ChordLane::setPlayhead (double seconds)
{
    if (session == nullptr)
        return;
    int found = -1;
    for (size_t i = 0; i < session->chords.size(); ++i)
        if (seconds >= session->chords[i].start - 0.001 && seconds < session->chords[i].end)
            found = static_cast<int> (i);
    if (std::exchange (current, found) != found)
        repaint();
}

// ---------------------------------------------------------------------------------------------
StemPicker::StemPicker (const juce::var& info, juce::StringArray start, std::function<void (juce::StringArray)> onChange)
    : members (info["members"]), limit (info["max_stems"]), chosen (std::move (start)), changed (std::move (onChange))
{
    if (auto* list = info["stems"].getArray())
        for (const auto& s : *list)
        {
            Item item { s["id"].toString(), s["group"].toString(),
                        juce::Colour::fromString ("ff" + s["color"].toString().substring (1)),
                        std::make_unique<juce::ToggleButton> (s["label"].toString()) };
            item.button->onClick = [this, id = item.id] { toggled (id); };
            addAndMakeVisible (*item.button);
            items.push_back (std::move (item));
        }
    style (count, 14.0f, text, true);
    addAndMakeVisible (count);
    refresh();
    setSize (760, 506);
}

void StemPicker::toggled (const juce::String& id)
{
    if (chosen.contains (id))
        chosen.removeString (id);
    else
    {
        // The same audio must not be printed twice: a family replaces its members and vice versa.
        juce::StringArray clash;
        if (auto* families = members.getDynamicObject())
            for (const auto& family : families->getProperties())
                if (auto* list = family.value.getArray())
                    for (const auto& member : *list)
                    {
                        if (family.name.toString() == id)
                            clash.add (member.toString());
                        if (member.toString() == id)
                            clash.add (family.name.toString());
                    }
        auto next = chosen;
        for (const auto& c : clash)
            next.removeString (c);
        if (next.size() < limit)
        {
            next.add (id);
            chosen = next;
        }
    }
    refresh();
    if (! chosen.isEmpty())
        changed (chosen);
}

void StemPicker::refresh()
{
    for (auto& item : items)
        item.button->setToggleState (chosen.contains (item.id), juce::dontSendNotification);
    count.setText (chosen.isEmpty() ? juce::String ("Choose at least one stem")
                                    : juce::String (chosen.size()) + " of " + juce::String (limit) + " stems"
                                          + (chosen.size() >= limit ? ". Untick one to choose another." : ""),
                   juce::dontSendNotification);
}

void StemPicker::resized()
{
    auto r = getLocalBounds().reduced (14, 10);
    count.setBounds (r.removeFromTop (26));
    const auto columns = 4, perColumn = (static_cast<int> (items.size()) + columns - 1) / columns;
    const auto w = r.getWidth() / columns;
    for (size_t i = 0; i < items.size(); ++i)
        items[i].button->setBounds (r.getX() + w * (static_cast<int> (i) / perColumn) + 8,
                                    r.getY() + 32 * (static_cast<int> (i) % perColumn), w - 12, 30);
}

void StemPicker::paint (juce::Graphics& g)
{
    for (auto& item : items)
    {
        g.setColour (item.colour);
        g.fillRoundedRectangle (item.button->getBounds().toFloat().translated (-6.0f, 0.0f).withWidth (3.0f).reduced (0.0f, 6.0f), 1.5f);
    }
}

// ---------------------------------------------------------------------------------------------
StemStudioEditor::StemStudioEditor (StemStudioProcessor& p)
    : AudioProcessorEditor (p), processor (p), chordLane ([this] (double s) { processor.player.setPosition (s); }),
      dragAudio ("Drag all audio", [this] { return allFiles (false); }),
      dragMidi ("Drag all MIDI", [this] { return allFiles (true); })
{
    setLookAndFeel (&look);
    tooltips.setLookAndFeel (&look);
    style (gpu, 13.0f, soft);
    style (sourceName, 15.0f, text, true);
    style (sourceDetail, 13.0f, soft);
    style (status, 13.0f, soft);
    style (sessionTitle, 15.0f, text, true);
    style (sessionDetail, 13.0f, soft);
    style (time, 13.0f, soft);
    for (auto* c : std::initializer_list<juce::Component*> { &gpu, &sourceName, &sourceDetail, &status, &sessionTitle,
             &sessionDetail, &time, &sessions, &folder, &record, &choose, &split, &play, &stemBox, &qualityBox, &tempoBox,
             &midiToggle, &viewport, &dragAudio, &dragMidi })
        addAndMakeVisible (c);
    addChildComponent (chordLane);
    viewport.setViewedComponent (&rowHolder, false);
    viewport.setScrollBarsShown (true, false);

    record.setTooltip ("Records this track while your DAW plays");
    record.onClick = [this]
    {
        if (processor.recording() == StemStudioProcessor::Recording::off)
            processor.startRecording();
        else
            processor.stopRecording();
    };
    choose.onClick = [this] { chooseFile(); };
    sessions.setTooltip ("Open an earlier split");
    sessions.onClick = [this] { chooseSession(); };
    folder.onClick = [this] { if (shown != nullptr) shown->folder.revealToUser(); };

    split.setColour (juce::TextButton::buttonColourId, text);
    split.setColour (juce::TextButton::textColourOffId, bg);
    split.onClick = [this]
    {
        if (processor.engine.snapshot().job == Engine::Job::active)
            processor.engine.cancel();
        else
            processor.split();
    };
    play.onClick = [this] { processor.player.isPlaying() ? processor.player.stop() : processor.player.play(); };

    stemBox.setTitle ("Stems");
    stemBox.setTextWhenNothingSelected ("Full session (18)");
    qualityBox.setTitle ("Quality");
    qualityBox.addItem ("Fast", 1);
    qualityBox.addItem ("Studio quality", 2);
    qualityBox.addItem ("Max quality", 3);
    qualityBox.setTooltip ("Max takes at least four times as long as Studio");
    qualityBox.onChange = [this]
    {
        const char* ids[] = { "fast", "studio", "max" };
        if (qualityBox.getSelectedId() > 0)
            processor.options.quality = ids[qualityBox.getSelectedId() - 1];
    };
    tempoBox.setTitle ("Tempo for the MIDI files");
    tempoBox.setTooltip ("The tempo the MIDI files are written in");
    tempoBox.addItem ("Detect tempo", 1);
    tempoBox.addItem ("Project tempo", 2);
    tempoBox.onChange = [this] { processor.options.projectTempo = tempoBox.getSelectedId() == 2; };
    midiToggle.onClick = [this] { processor.options.midi = midiToggle.getToggleState(); };

    processor.addChangeListener (this);
    processor.engine.connect(); // shows the GPU and the list of stems
    const auto size = processor.editorSize; // resized() overwrites it from here on
    setResizable (true, true);
    setResizeLimits (800, 480, 1800, 1400);
    setSize (juce::jlimit (800, 1800, size.x), juce::jlimit (480, 1400, size.y));
    refresh();
    startTimerHz (30);
}

StemStudioEditor::~StemStudioEditor()
{
    processor.removeChangeListener (this);
    tooltips.setLookAndFeel (nullptr);
    setLookAndFeel (nullptr);
}

void StemStudioEditor::resized()
{
    processor.editorSize = { getWidth(), getHeight() };
    auto r = getLocalBounds();
    auto top = r.removeFromTop (48).reduced (16, 9);
    top.removeFromLeft (120); // title, painted
    folder.setBounds (top.removeFromRight (106));
    top.removeFromRight (8);
    sessions.setBounds (top.removeFromRight (88));
    gpu.setBounds (top.withTrimmedLeft (16).withTrimmedRight (12));

    auto source = r.removeFromTop (64).reduced (16, 14);
    record.setBounds (source.removeFromLeft (118));
    source.removeFromLeft (16);
    choose.setBounds (source.removeFromRight (106));
    source.removeFromRight (12);
    sourceName.setBounds (source.removeFromTop (19));
    sourceDetail.setBounds (source);

    auto settings = r.removeFromTop (46).reduced (16, 6);
    split.setBounds (settings.removeFromRight (106));
    settings.removeFromRight (16);
    stemBox.setBounds (settings.removeFromLeft (210));
    settings.removeFromLeft (8);
    qualityBox.setBounds (settings.removeFromLeft (142));
    settings.removeFromLeft (8);
    tempoBox.setBounds (settings.removeFromLeft (142));
    settings.removeFromLeft (8);
    midiToggle.setBounds (settings.removeFromLeft (120));
    status.setBounds (r.removeFromTop (30).reduced (16, 4).withTrimmedBottom (4));

    r.removeFromTop (1);
    auto bar = r.removeFromBottom (56).reduced (16, 12);
    play.setBounds (bar.removeFromLeft (76));
    time.setBounds (bar.removeFromLeft (110).withTrimmedLeft (12));
    dragMidi.setBounds (bar.removeFromRight (130));
    bar.removeFromRight (8);
    dragAudio.setBounds (bar.removeFromRight (134));
    bar.removeFromRight (16);
    sessionTitle.setBounds (bar.removeFromTop (17));
    sessionDetail.setBounds (bar);
    r = r.reduced (12, 4);
    if (chordLane.isVisible())
        chordLane.setBounds (r.removeFromTop (36).withTrimmedRight (viewport.getScrollBarThickness() + 4));
    viewport.setBounds (r);
    layoutRows();
}

void StemStudioEditor::layoutRows()
{
    rowHolder.setSize (juce::jmax (0, viewport.getWidth() - viewport.getScrollBarThickness() - 4),
                       rowHeight * static_cast<int> (rows.size()));
    for (size_t i = 0; i < rows.size(); ++i)
        rows[i]->setBounds (0, rowHeight * static_cast<int> (i), rowHolder.getWidth(), rowHeight);
}

void StemStudioEditor::paint (juce::Graphics& g)
{
    g.fillAll (bg);
    g.setColour (text);
    g.setFont (font (16.0f, true));
    g.drawText ("Stem Studio", 16, 0, 120, 48, juce::Justification::centredLeft);
    g.setColour (line);
    g.fillRect (0, 47, getWidth(), 1);
    g.fillRect (0, 187, getWidth(), 1);
    g.fillRect (0, getHeight() - 56, getWidth(), 1);
    if (progress >= 0.0)
    {
        g.setColour (raised);
        g.fillRect (0, 185, getWidth(), 3);
        g.setColour (good);
        g.fillRect (0, 185, juce::roundToInt (getWidth() * progress), 3);
    }
    if (rows.empty())
    {
        g.setColour (soft);
        g.setFont (font (15.0f));
        g.drawFittedText ("1.  Press Record and play your song, or drop an audio file here\n"
                          "2.  Press Split\n"
                          "3.  Drag the finished stems and MIDI into your project",
                          viewport.getBounds().withSizeKeepingCentre (430, 90), juce::Justification::centredLeft, 3);
    }
}

void StemStudioEditor::paintOverChildren (juce::Graphics& g)
{
    if (! dropHover)
        return;
    g.setColour (bg.withAlpha (0.8f));
    g.fillRect (getLocalBounds());
    g.setColour (text);
    g.drawRoundedRectangle (getLocalBounds().toFloat().reduced (10.0f), 8.0f, 2.0f);
    g.setFont (font (18.0f, true));
    g.drawText ("Drop to use this song", getLocalBounds(), juce::Justification::centred);
}

bool StemStudioEditor::isInterestedInFileDrag (const juce::StringArray& files)
{
    return ! DragHandle::dragging && files.size() == 1
        && juce::WildcardFileFilter (StemStudioProcessor::readableTypes(), {}, {}).isFileSuitable (juce::File (files[0]));
}

void StemStudioEditor::filesDropped (const juce::StringArray& files, int, int)
{
    dropHover = false;
    repaint();
    if (processor.recording() == StemStudioProcessor::Recording::off)
        processor.setSource (juce::File (files[0]));
}

void StemStudioEditor::chooseFile()
{
    chooser = std::make_unique<juce::FileChooser> ("Choose a song", processor.source().file.getParentDirectory(),
                                                   StemStudioProcessor::readableTypes());
    chooser->launchAsync (juce::FileBrowserComponent::openMode | juce::FileBrowserComponent::canSelectFiles,
                          [safe = SafePointer (this)] (const juce::FileChooser& c)
                          {
                              if (safe != nullptr && c.getResult() != juce::File())
                                  safe->processor.setSource (c.getResult());
                          });
}

void StemStudioEditor::chooseSession()
{
    const auto info = processor.engine.snapshot().info;
    juce::Array<juce::File> found;
    const auto output = info["output"].toString();
    if (juce::File::isAbsolutePath (output))
        for (const auto& entry : juce::RangedDirectoryIterator (juce::File (output), false, "*", juce::File::findDirectories))
            if (entry.getFile().getChildFile ("session.json").existsAsFile())
                found.add (entry.getFile());
    std::sort (found.begin(), found.end(), [] (const juce::File& a, const juce::File& b)
               { return a.getLastModificationTime() > b.getLastModificationTime(); });
    if (found.size() > 40)
        found.resize (40);

    juce::PopupMenu menu;
    menu.setLookAndFeel (&look);
    for (int i = 0; i < found.size(); ++i)
        menu.addItem (i + 1, found[i].getFileName(), true, shown != nullptr && shown->folder == found[i]);
    if (found.isEmpty())
        menu.addItem (-1, output.isEmpty() ? "The engine is not running yet" : "No finished splits yet", false);
    menu.showMenuAsync (juce::PopupMenu::Options().withTargetComponent (sessions),
                        [safe = SafePointer (this), found] (int choice)
                        {
                            if (safe != nullptr && choice > 0)
                                safe->processor.openSession (found[choice - 1]);
                        });
}

void StemStudioEditor::openPicker()
{
    const auto info = processor.engine.snapshot().info;
    auto start = processor.options.stems;
    if (start.isEmpty())
        if (auto* first = info["presets"][juce::Identifier ("Full session (18)")].getArray())
            for (const auto& id : *first)
                start.add (id.toString());
    auto picker = std::make_unique<StemPicker> (info, start, [safe = SafePointer (this)] (juce::StringArray chosen)
    {
        if (safe == nullptr)
            return;
        safe->processor.options.stems = chosen;
        safe->refresh();
    });
    picker->setLookAndFeel (&look);
    auto& box = juce::CallOutBox::launchAsynchronously (std::move (picker), getLocalArea (&stemBox, stemBox.getLocalBounds()), this);
    box.setLookAndFeel (&look);
}

juce::StringArray StemStudioEditor::allFiles (bool midi) const
{
    juce::StringArray list;
    if (shown != nullptr)
        for (const auto& t : shown->tracks)
            if (! t.silent && (! midi || t.midi != juce::File()))
                list.add ((midi ? t.midi : t.audio).getFullPathName());
    return list;
}

// ---------------------------------------------------------------------------------------------
void StemStudioEditor::refreshStemBox (const juce::var& info)
{
    const auto key = processor.options.stems.joinIntoString (",") + (info.isObject() ? "+" : "-");
    if (std::exchange (stemBoxFor, key) == key)
        return;
    stemBox.onChange = nullptr;
    stemBox.clear (juce::dontSendNotification);
    stemBox.setEnabled (info.isObject());
    if (auto* presets = info["presets"].getDynamicObject())
    {
        int id = 1, selected = 0;
        for (const auto& preset : presets->getProperties())
        {
            juce::StringArray ids;
            for (const auto& s : *preset.value.getArray())
                ids.add (s.toString());
            stemBox.addItem (preset.name.toString(), id);
            auto a = ids, b = processor.options.stems;
            a.sort (false);
            b.sort (false);
            if (a == b || (b.isEmpty() && id == 1))
                selected = id;
            ++id;
        }
        if (selected == 0)
        {
            selected = 99;
            stemBox.addItem ("My choice (" + juce::String (processor.options.stems.size()) + ")", selected);
        }
        stemBox.addSeparator();
        stemBox.addItem ("Choose stems...", 100);
        stemBox.setSelectedId (selected, juce::dontSendNotification);
    }
    stemBox.onChange = [this]
    {
        const auto id = stemBox.getSelectedId();
        if (id == 100)
        {
            stemBoxFor = {};
            refresh(); // put the current choice back into the box
            openPicker();
        }
        else if (id > 0 && id < 99)
        {
            processor.options.stems.clear();
            if (auto* list = processor.engine.snapshot().info["presets"][juce::Identifier (stemBox.getText())].getArray())
                for (const auto& s : *list)
                    processor.options.stems.add (s.toString());
        }
    };
}

void StemStudioEditor::refresh()
{
    const auto e = processor.engine.snapshot();
    const auto& source = processor.source();
    const auto recording = processor.recording();
    const auto active = e.job == Engine::Job::active;

    const auto graphics = e.info["gpu"];
    if (e.link == Engine::Link::online && graphics["cuda"])
    {
        const auto device = graphics["devices"][0];
        gpu.setText (device["name"].toString() + "  " + device["total_gb"].toString() + " GB", juce::dontSendNotification);
        gpu.setColour (juce::Label::textColourId, good);
    }
    else
    {
        gpu.setText (e.link == Engine::Link::online ? "Running on the CPU, which is slow. " + graphics["hint"].toString()
                     : e.link == Engine::Link::idle ? juce::String() : e.linkMessage, juce::dontSendNotification);
        gpu.setColour (juce::Label::textColourId, e.link == Engine::Link::starting ? soft : warn);
    }
    gpu.setTooltip (gpu.getText());
    refreshStemBox (e.info);

    record.setButtonText (recording == StemStudioProcessor::Recording::off ? "Record" : "Stop");
    record.setColour (juce::TextButton::buttonColourId, recording == StemStudioProcessor::Recording::off ? raised : bad);
    record.setColour (juce::TextButton::textColourOffId, recording == StemStudioProcessor::Recording::off ? text : bg);
    record.setEnabled (! active);
    choose.setEnabled (recording == StemStudioProcessor::Recording::off && ! active);
    if (recording == StemStudioProcessor::Recording::off)
    {
        const auto have = source.file != juce::File();
        sourceName.setText (have ? source.file.getFileNameWithoutExtension() : juce::String ("No song yet"), juce::dontSendNotification);
        juce::StringArray detail;
        if (source.seconds > 0)
            detail.add (clock (source.seconds));
        if (source.bpm > 0)
            detail.add (tempo (source.bpm));
        if (source.startsAt.isNotEmpty())
            detail.add ("Recorded from bar " + source.startsAt + ": place the stems there");
        sourceDetail.setText (have ? detail.joinIntoString ("   ") : juce::String ("Record this track or drop an audio file anywhere in this window"),
                              juce::dontSendNotification);
    }

    split.setButtonText (active ? "Cancel" : "Split");
    split.setEnabled (active || (source.file != juce::File() && recording == StemStudioProcessor::Recording::off));
    qualityBox.setSelectedId (processor.options.quality == "fast" ? 1 : processor.options.quality == "max" ? 3 : 2, juce::dontSendNotification);
    tempoBox.setSelectedId (processor.options.projectTempo ? 2 : 1, juce::dontSendNotification);
    midiToggle.setToggleState (processor.options.midi, juce::dontSendNotification);

    const auto failed = e.job == Engine::Job::failed;
    const auto problem = processor.notice.isNotEmpty() ? processor.notice : failed ? e.message : juce::String();
    status.setColour (juce::Label::textColourId, problem.isNotEmpty() ? bad : soft);
    status.setText (problem.isNotEmpty() ? problem
                    : active ? juce::String (juce::roundToInt (e.progress * 100)) + " %   " + e.message
                             + (e.link == Engine::Link::starting ? ": the engine is loading" : "")
                    : e.job == Engine::Job::cancelled ? juce::String ("Cancelled") : juce::String(),
                    juce::dontSendNotification);
    status.setTooltip (problem);
    const auto now = active ? e.progress : -1.0;
    if (! juce::exactlyEqual (std::exchange (progress, now), now))
        repaint (0, 185, getWidth(), 3);

    if (shown != processor.session())
        rebuildRows();
}

void StemStudioEditor::rebuildRows()
{
    rows.clear();
    shown = processor.session();
    // One zoom for all rows, so their levels stay comparable
    float peak = 0.05f;
    if (shown != nullptr)
        for (const auto& track : shown->tracks)
            for (const auto& range : track.peaks)
                peak = juce::jmax (peak, range.getEnd(), -range.getStart());
    if (shown != nullptr)
        for (const auto& track : shown->tracks)
        {
            rows.push_back (std::make_unique<TrackRow> (track, shown->seconds, 1.0f / peak, [this] { applyMix(); },
                                                        [this] (double s) { processor.player.setPosition (s); }));
            rowHolder.addAndMakeVisible (*rows.back());
        }
    const auto have = shown != nullptr;
    for (auto* c : std::initializer_list<juce::Component*> { &play, &time, &dragAudio, &dragMidi, &folder })
        c->setVisible (have);
    dragAudio.setTooltip ("Hold Ctrl while dropping into Ableton Live to give each stem its own track");
    dragMidi.setVisible (! allFiles (true).isEmpty());
    chordLane.setSession (shown);
    chordLane.setVisible (have && ! shown->chords.empty());
    sessionTitle.setText (have ? shown->title : juce::String(), juce::dontSendNotification);
    sessionDetail.setText (have ? tempo (shown->bpm) + (shown->key.isNotEmpty() ? "   " + shown->key : juce::String()) + "   Ctrl + drop: one track each" : juce::String(),
                           juce::dontSendNotification);
    resized();
    applyMix();
    repaint();
}

void StemStudioEditor::applyMix()
{
    const auto anySolo = std::any_of (rows.begin(), rows.end(), [] (auto& r) { return r->solo.getToggleState(); });
    for (size_t i = 0; i < rows.size(); ++i)
    {
        const auto on = anySolo ? rows[i]->solo.getToggleState() : ! rows[i]->mute.getToggleState();
        processor.player.setAudible (static_cast<int> (i), on);
        rows[i]->setHeard (on);
    }
}

void StemStudioEditor::timerCallback()
{
    const auto recording = processor.recording();
    if (recording != StemStudioProcessor::Recording::off)
    {
        const auto running = recording == StemStudioProcessor::Recording::running;
        sourceName.setText (running ? "Recording  " + clock (processor.recordedSeconds()) : juce::String ("Ready to record"), juce::dontSendNotification);
        sourceDetail.setText (running ? "Stops when your DAW stops" : "Start playback in your DAW", juce::dontSendNotification);
    }
    if (shown != nullptr)
    {
        const auto position = processor.player.position();
        for (auto& r : rows)
            r->setPlayhead (position);
        chordLane.setPlayhead (position);
        time.setText (clock (position) + " / " + clock (shown->seconds), juce::dontSendNotification);
        play.setButtonText (processor.player.isPlaying() ? "Stop" : "Play");
    }
}
