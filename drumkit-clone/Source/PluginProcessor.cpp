#include "PluginProcessor.h"
#include "PluginEditor.h"

using namespace dkc;

/** Note-ons for one block (MIDI in + groove steps), fixed size so the audio thread never allocates. */
struct EventList
{
    struct Event { int sample; int pad; float velocity; };
    std::array<Event, 512> items;
    int count = 0;

    void add (int sample, int pad, float velocity)
    {
        if (count < (int) items.size())
            items[(size_t) count++] = { sample, pad, velocity };
    }
    void sort()
    {
        std::stable_sort (items.begin(), items.begin() + count, [] (const Event& a, const Event& b) { return a.sample < b.sample; });
    }
};

//==============================================================================
class DrumkitCloneProcessor::AnalysisThread : public juce::Thread
{
public:
    AnalysisThread (DrumkitCloneProcessor& p, juce::File f, AnalysisSettings s)
        : juce::Thread ("Drumkit Clone analysis"), owner (p), file (std::move (f)), settings (s) {}

    void run() override
    {
        juce::String error;
        auto result = KitAnalyzer::analyseFile (file, settings, [this] (float p)
        {
            owner.progress.store (p);
            return ! threadShouldExit();
        }, error);

        if (threadShouldExit())
            return;

        {
            const juce::ScopedLock sl (owner.kitLock);
            if (result != nullptr && ! result->pads.empty())
            {
                owner.pendingKit = result;
                owner.hasPending = true;
                owner.sourcePath = file.getFullPathName();
                owner.status = {};
            }
            else
            {
                owner.status = error.isNotEmpty() ? error : juce::String ("Analysis failed");
            }
        }
        owner.analysing.store (false);
        owner.triggerAsyncUpdate();
    }

private:
    DrumkitCloneProcessor& owner;
    juce::File file;
    AnalysisSettings settings;
};

//==============================================================================
juce::AudioProcessorValueTreeState::ParameterLayout DrumkitCloneProcessor::createLayout()
{
    using namespace juce;
    AudioProcessorValueTreeState::ParameterLayout layout;

    layout.add (std::make_unique<AudioParameterFloat> (ParameterID { "swing", 1 }, "Swing",
                                                       NormalisableRange<float> (50.0f, 75.0f, 0.1f), 50.0f,
                                                       AudioParameterFloatAttributes().withLabel ("%")));
    layout.add (std::make_unique<AudioParameterFloat> (ParameterID { "master", 1 }, "Master",
                                                       NormalisableRange<float> (-36.0f, 6.0f, 0.1f), 0.0f,
                                                       AudioParameterFloatAttributes().withLabel ("dB")));
    for (int i = 0; i < kMaxPads; ++i)
    {
        const String n = "Pad " + String (i + 1) + " ";
        layout.add (std::make_unique<AudioParameterFloat> (ParameterID { gainId (i), 1 }, n + "Gain",
                                                           NormalisableRange<float> (-36.0f, 12.0f, 0.1f), 0.0f,
                                                           AudioParameterFloatAttributes().withLabel ("dB")));
        layout.add (std::make_unique<AudioParameterFloat> (ParameterID { tuneId (i), 1 }, n + "Tune",
                                                           NormalisableRange<float> (-24.0f, 24.0f, 0.01f), 0.0f,
                                                           AudioParameterFloatAttributes().withLabel ("st")));
        layout.add (std::make_unique<AudioParameterFloat> (ParameterID { panId (i), 1 }, n + "Pan",
                                                           NormalisableRange<float> (-1.0f, 1.0f, 0.01f), 0.0f));
    }
    return layout;
}

DrumkitCloneProcessor::DrumkitCloneProcessor()
    : AudioProcessor (BusesProperties().withOutput ("Output", juce::AudioChannelSet::stereo(), true)),
      apvts (*this, nullptr, "DrumkitClone", createLayout())
{
    masterParam = apvts.getRawParameterValue ("master");
    swingParam = apvts.getRawParameterValue ("swing");
    for (int i = 0; i < kMaxPads; ++i)
    {
        gainParams[(size_t) i] = apvts.getRawParameterValue (gainId (i));
        tuneParams[(size_t) i] = apvts.getRawParameterValue (tuneId (i));
        panParams[(size_t) i] = apvts.getRawParameterValue (panId (i));
        padTriggerCount[(size_t) i].store (0);
    }
}

DrumkitCloneProcessor::~DrumkitCloneProcessor()
{
    cancelAnalysis();
    cancelPendingUpdate();
}

bool DrumkitCloneProcessor::isBusesLayoutSupported (const BusesLayout& layouts) const
{
    return layouts.getMainOutputChannelSet() == juce::AudioChannelSet::stereo();
}

void DrumkitCloneProcessor::prepareToPlay (double sampleRate, int)
{
    const juce::SpinLock::ScopedLockType sl (audioLock);
    hostSampleRate = sampleRate;
    for (auto& v : voices) v.active = false;
}

//==============================================================================
void DrumkitCloneProcessor::startVoice (int pad, float velocity)
{
    if (activeKit == nullptr || ! juce::isPositiveAndBelow (pad, (int) activeKit->pads.size()))
        return;

    const auto& sample = activeKit->pads[(size_t) pad];
    if (sample.audio.getNumSamples() < 2)
        return;

    // a pad retriggering chokes its previous hit over 4 ms instead of stacking up
    const float chokeStep = 1.0f / (float) (0.004 * hostSampleRate);
    Voice* target = nullptr;
    for (auto& v : voices)
    {
        if (v.active && v.pad == pad && v.fadeStep == 0.0f)
            v.fadeStep = chokeStep;
        if (! v.active && target == nullptr)
            target = &v;
    }
    if (target == nullptr)
    {
        // steal the voice that is furthest through its sample
        double furthest = -1.0;
        for (auto& v : voices)
        {
            const double done = v.position / juce::jmax (1, activeKit->pads[(size_t) v.pad].audio.getNumSamples());
            if (done > furthest) { furthest = done; target = &v; }
        }
    }

    const float gain = juce::Decibels::decibelsToGain (gainParams[(size_t) pad]->load() + masterParam->load())
                       * velocity * velocity;
    const float pan = juce::jlimit (-1.0f, 1.0f, panParams[(size_t) pad]->load());

    target->active = true;
    target->pad = pad;
    target->position = 0.0;
    target->rate = sample.sampleRate / hostSampleRate * std::pow (2.0, (double) tuneParams[(size_t) pad]->load() / 12.0);
    target->gainL = gain * juce::jmin (1.0f, 1.0f - pan);
    target->gainR = gain * juce::jmin (1.0f, 1.0f + pan);
    target->fade = 1.0f;
    target->fadeStep = 0.0f;

    padTriggerCount[(size_t) pad].fetch_add (1, std::memory_order_relaxed);
}

void DrumkitCloneProcessor::render (juce::AudioBuffer<float>& buffer, int start, int num)
{
    if (num <= 0 || activeKit == nullptr)
        return;

    float* outL = buffer.getWritePointer (0, start);
    float* outR = buffer.getNumChannels() > 1 ? buffer.getWritePointer (1, start) : nullptr;

    for (auto& v : voices)
    {
        if (! v.active)
            continue;

        const auto& audio = activeKit->pads[(size_t) v.pad].audio;
        const int len = audio.getNumSamples();
        const float* inL = audio.getReadPointer (0);
        const float* inR = audio.getReadPointer (audio.getNumChannels() > 1 ? 1 : 0);

        for (int i = 0; i < num; ++i)
        {
            const int idx = (int) v.position;
            if (idx >= len - 1) { v.active = false; break; }

            const float frac = (float) (v.position - idx);
            const float l = inL[idx] + frac * (inL[idx + 1] - inL[idx]);
            const float r = inR[idx] + frac * (inR[idx + 1] - inR[idx]);

            if (outR != nullptr)
            {
                outL[i] += l * v.gainL * v.fade;
                outR[i] += r * v.gainR * v.fade;
            }
            else
            {
                outL[i] += 0.5f * (l * v.gainL + r * v.gainR) * v.fade;
            }

            v.position += v.rate;
            if (v.fadeStep > 0.0f)
            {
                v.fade -= v.fadeStep;
                if (v.fade <= 0.0f) { v.active = false; break; }
            }
        }
    }
}

void DrumkitCloneProcessor::processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer& midi)
{
    juce::ScopedNoDenormals noDenormals;
    buffer.clear();

    const juce::SpinLock::ScopedTryLockType lock (audioLock);
    if (! lock.isLocked())
        return;     // the kit is being swapped; one silent block

    const int numSamples = buffer.getNumSamples();

    if (auto triggers = uiTriggers.exchange (0))
        for (int pad = 0; pad < kMaxPads; ++pad)
            if (triggers & (1u << pad))
                startVoice (pad, 0.9f);

    // MIDI notes and groove steps, in time order
    EventList events;
    for (const auto metadata : midi)
    {
        const auto msg = metadata.getMessage();
        if (msg.isNoteOn())     // one-shots: note-offs are ignored
            events.add (juce::jlimit (0, numSamples, metadata.samplePosition), msg.getNoteNumber() - firstNote, msg.getFloatVelocity());
    }
    collectGrooveHits (numSamples, events);
    events.sort();

    int position = 0;
    for (int i = 0; i < events.count; ++i)
    {
        const auto& e = events.items[(size_t) i];
        render (buffer, position, e.sample - position);
        position = e.sample;
        startVoice (e.pad, e.velocity);
    }
    render (buffer, position, numSamples - position);
}

void DrumkitCloneProcessor::collectGrooveHits (int numSamples, EventList& events)
{
    if (previewRestart.exchange (false))
    {
        previewPpq = 0.0;
        lastGrooveEnd = -1.0;
    }

    double bpm = grooveBpm.load(), hostPpq = 0.0;
    bool hostPlaying = false;
    if (auto* playHead = getPlayHead())
        if (auto pos = playHead->getPosition())
        {
            if (auto b = pos->getBpm()) bpm = *b;
            if (auto p = pos->getPpqPosition()) { hostPpq = *p; hostPlaying = pos->getIsPlaying(); }
        }

    const double ppqPerSample = juce::jlimit (20.0, 400.0, bpm) / 60.0 / hostSampleRate;
    double start;
    if (grooveSync.load() && hostPlaying)
        start = hostPpq;
    else if (groovePreview.load())
        start = previewPpq;
    else
    {
        grooveStep.store (-1, std::memory_order_relaxed);
        lastGrooveEnd = -1.0;
        return;
    }
    if (groovePreview.load())
        previewPpq += numSamples * ppqPerSample;

    // hosts report positions with rounding: continue exactly where the last block ended
    if (lastGrooveEnd >= 0.0 && std::abs (start - lastGrooveEnd) < 1.0e-6)
        start = lastGrooveEnd;
    const double end = start + numSamples * ppqPerSample;
    lastGrooveEnd = end;

    const double loop = audioGroove.loopLengthPpq();
    audioGroove.forEachHit (getSwing(), [&] (const Groove::Hit& h)
    {
        for (double t = h.ppq + std::ceil ((start - h.ppq) / loop) * loop; t < end; t += loop)
            events.add (juce::jlimit (0, numSamples - 1, (int) ((t - start) / ppqPerSample)), h.pad, h.velocity);
    });
    grooveStep.store ((int) (std::fmod (juce::jmax (0.0, end), loop) / 0.25), std::memory_order_relaxed);
}

//==============================================================================
Kit::Ptr DrumkitCloneProcessor::getKit() const
{
    const juce::ScopedLock sl (kitLock);
    return kit;
}

void DrumkitCloneProcessor::setKit (Kit::Ptr newKit, bool keepVoices)
{
    Kit::Ptr old;
    {
        const juce::ScopedLock sl (kitLock);
        old = kit;
        kit = newKit;
        {
            const juce::SpinLock::ScopedLockType al (audioLock);
            const bool samePads = old != nullptr && newKit != nullptr && old->pads.size() == newKit->pads.size();
            activeKit = newKit.get();
            for (auto& v : voices)
                if (! (keepVoices && samePads))
                    v.active = false;
                else if (v.active && v.position >= newKit->pads[(size_t) v.pad].audio.getNumSamples() - 1)
                    v.active = false;     // the edit made this pad shorter than where it is playing
        }
    }
    // 'old' is released here, off the audio thread and after the audio thread let go of it
}

void DrumkitCloneProcessor::applyPadEdit (int pad, const SampleEdit& e)
{
    const auto current = getKit();
    if (current == nullptr || ! juce::isPositiveAndBelow (pad, (int) current->pads.size()))
        return;
    if (current->pads[(size_t) pad].edit == e)
        return;

    // copy-on-write: the audio thread keeps playing the old kit until the swap
    Kit::Ptr copy = new Kit (*current);
    copy->pads[(size_t) pad].edit = e;
    copy->pads[(size_t) pad].applyEdit();
    setKit (copy, true);
    sendChangeMessage();
}

bool DrumkitCloneProcessor::replacePadSample (int pad, const juce::File& file, juce::String& error)
{
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    std::unique_ptr<juce::AudioFormatReader> reader (formats.createReaderFor (file));
    if (reader == nullptr || reader->lengthInSamples <= 0 || reader->sampleRate <= 0.0)
    {
        error = "Couldn't read \"" + file.getFileName() + "\" as audio";
        return false;
    }

    const int length = (int) juce::jmin (reader->lengthInSamples, (juce::int64) (10.0 * reader->sampleRate));
    const int channels = (int) juce::jlimit (1u, 2u, reader->numChannels);
    juce::AudioBuffer<float> buffer (channels, length);
    reader->read (&buffer, 0, length, 0, true, channels > 1);

    const float peak = buffer.getMagnitude (0, length);
    if (peak < 1.0e-5f)
    {
        error = "\"" + file.getFileName() + "\" is silent";
        return false;
    }

    // trim silence at both ends (-60 dB), keep a hair before the attack, normalise like the analyser
    auto loud = [&] (int i) { for (int ch = 0; ch < channels; ++ch) if (std::abs (buffer.getSample (ch, i)) > peak * 0.001f) return true; return false; };
    int first = 0, last = length - 1;
    while (first < last && ! loud (first)) ++first;
    while (last > first && ! loud (last)) --last;
    first = juce::jmax (0, first - (int) (0.001 * reader->sampleRate));
    last = juce::jmin (length, last + 1 + (int) (0.005 * reader->sampleRate));

    juce::AudioBuffer<float> trimmed (channels, last - first);
    for (int ch = 0; ch < channels; ++ch)
        trimmed.copyFrom (ch, 0, buffer, ch, first, last - first);
    trimmed.applyGain (0.89f / peak);

    const auto current = getKit();
    Kit::Ptr copy = current != nullptr ? new Kit (*current) : new Kit();
    if (current == nullptr)
        copy->sourceName = "Custom Kit";

    if (pad < 0 || pad >= (int) copy->pads.size())
    {
        if ((int) copy->pads.size() >= kMaxPads)
        {
            error = "All 16 pads are in use - drop it on a pad to replace that one";
            return false;
        }
        pad = (int) copy->pads.size();
        copy->pads.emplace_back();
    }

    auto& p = copy->pads[(size_t) pad];
    p.name = file.getFileNameWithoutExtension().substring (0, 24);
    p.sampleRate = reader->sampleRate;
    p.original = std::move (trimmed);
    p.audio.setSize (0, 0);
    p.edit = {};
    p.type = KitAnalyzer::guessType (p.original, p.sampleRate);
    p.applyEdit();      // keeps its hit count, so the pattern/MIDI of the pad it replaces stays

    setKit (copy, false);
    sendChangeMessage();
    return true;
}

juce::String DrumkitCloneProcessor::getStatusMessage() const
{
    const juce::ScopedLock sl (kitLock);
    return status;
}

void DrumkitCloneProcessor::handleAsyncUpdate()
{
    Kit::Ptr incoming;
    bool got = false;
    {
        const juce::ScopedLock sl (kitLock);
        if (hasPending)
        {
            incoming = pendingKit;
            pendingKit = nullptr;
            hasPending = false;
            got = true;
        }
    }
    if (got)
    {
        setKit (incoming);
        // a new analysis brings its groove
        grooveBpm.store (getMidiBpm());
        originalGroove = incoming != nullptr ? GrooveMaker::fromKit (*incoming, getMidiBpm(), groove.length) : Groove {};
        setGroove (originalGroove);
    }
    sendChangeMessage();
}

void DrumkitCloneProcessor::cancelAnalysis()
{
    if (analysisThread != nullptr)
    {
        analysisThread->stopThread (10000);
        analysisThread.reset();
    }
    analysing.store (false);
    isolating.store (false);
}

void DrumkitCloneProcessor::startAnalysis (const juce::File& file)
{
    cancelAnalysis();
    {
        const juce::ScopedLock sl (kitLock);
        status = {};
    }
    progress.store (0.0f);
    analysing.store (true);

    AnalysisSettings settings;
    settings.sensitivity = sensitivity.load();
    settings.separation = separation.load();
    settings.aiIsolation = aiIsolation.load();
    settings.onStage = [this] (bool on) { isolating.store (on); };
    analysisThread = std::make_unique<AnalysisThread> (*this, file, settings);
    analysisThread->startThread();
    sendChangeMessage();
}

void DrumkitCloneProcessor::loadFile (const juce::File& file)
{
    if (file.existsAsFile())
    {
        juce::String previous;
        {
            const juce::ScopedLock sl (kitLock);
            previous = sourcePath;
        }
        if (file.getFullPathName() != previous)
            midiBpmOverride.store (0.0);    // a new file brings its own tempo
        startAnalysis (file);
    }
}

bool DrumkitCloneProcessor::canReanalyse() const
{
    const juce::ScopedLock sl (kitLock);
    return sourcePath.isNotEmpty() && juce::File (sourcePath).existsAsFile();
}

void DrumkitCloneProcessor::reanalyse()
{
    juce::String path;
    {
        const juce::ScopedLock sl (kitLock);
        path = sourcePath;
    }
    if (path.isNotEmpty())
        loadFile (juce::File (path));
}

//==============================================================================
bool DrumkitCloneProcessor::writeWav (const PadSample& pad, const juce::File& file)
{
    file.deleteFile();
    auto stream = file.createOutputStream();
    if (stream == nullptr)
        return false;

    juce::WavAudioFormat wav;
    std::unique_ptr<juce::AudioFormatWriter> writer (wav.createWriterFor (stream.get(), pad.sampleRate,
                                                                          (unsigned int) pad.audio.getNumChannels(), 24, {}, 0));
    if (writer == nullptr)
        return false;
    stream.release();   // the writer owns it now
    return writer->writeFromAudioSampleBuffer (pad.audio, 0, pad.audio.getNumSamples());
}

bool DrumkitCloneProcessor::exportKit (const juce::File& folder, juce::String& error) const
{
    const auto current = getKit();
    if (current == nullptr || current->pads.empty())
    {
        error = "There is no kit to export";
        return false;
    }
    if (! folder.createDirectory())
    {
        error = "Couldn't create " + folder.getFullPathName();
        return false;
    }

    int index = 1;
    for (auto& pad : current->pads)
    {
        const auto name = juce::String (index++).paddedLeft ('0', 2) + " " + pad.name + ".wav";
        if (! writeWav (pad, folder.getChildFile (juce::File::createLegalFileName (name))))
        {
            error = "Couldn't write " + name;
            return false;
        }
    }

    // the AI-isolated drum stem, when this kit was made from one
    if (current->drumStem != nullptr)
    {
        PadSample stem;
        stem.sampleRate = current->stemSampleRate;
        stem.audio.makeCopyOf (*current->drumStem);
        if (! writeWav (stem, folder.getChildFile ("Drum stem.wav")))
        {
            error = "Couldn't write the drum stem";
            return false;
        }
    }

    // MIDI: the whole pattern as one multi-track file, plus one file per drum
    auto options = getMidiOptions();
    const auto midiFolder = folder.getChildFile ("MIDI");
    midiFolder.deleteRecursively();
    options.layout = MidiOptions::multiTrackFile;
    const bool multiOk = ! MidiExport::writeForDrag (*current, options, midiFolder).isEmpty();
    options.layout = MidiOptions::filePerDrum;
    if (! multiOk || MidiExport::writeForDrag (*current, options, midiFolder).isEmpty())
    {
        error = "Couldn't write the MIDI files";
        return false;
    }
    return true;
}

//==============================================================================
void DrumkitCloneProcessor::setGroove (const Groove& g)
{
    groove = g;
    const juce::SpinLock::ScopedLockType al (audioLock);
    audioGroove = g;
}

Groove DrumkitCloneProcessor::getGroove() const          { return groove; }
Groove DrumkitCloneProcessor::getOriginalGroove() const  { return originalGroove; }
void DrumkitCloneProcessor::restoreOriginalGroove()      { setGroove (originalGroove); sendChangeMessage(); }

void DrumkitCloneProcessor::rollNewGroove()
{
    const auto current = getKit();
    if (current == nullptr)
        return;
    // each roll starts from the found groove, so rolling again gives a fresh take rather than drifting further away
    const auto base = originalGroove.isEmpty() ? groove : originalGroove;
    setGroove (GrooveMaker::roll (*current, base, grooveVariation.load(), grooveRolls.load(), juce::Random::getSystemRandom().nextInt64()));
    sendChangeMessage();
}

void DrumkitCloneProcessor::setGrooveLength (int steps)
{
    steps = steps == 32 ? 32 : 16;
    if (steps == groove.length)
        return;
    auto g = groove;
    if (steps == 32)
        for (int pad = 0; pad < kMaxPads; ++pad)      // the new bar starts as a copy of the first
            for (int s = 0; s < 16; ++s)
            {
                g.velocity[(size_t) pad][(size_t) s + 16] = g.velocity[(size_t) pad][(size_t) s];
                g.roll[(size_t) pad][(size_t) s + 16] = g.roll[(size_t) pad][(size_t) s];
            }
    g.length = steps;
    if (const auto current = getKit())
        originalGroove = GrooveMaker::fromKit (*current, getMidiBpm(), steps);
    setGroove (g);
    sendChangeMessage();
}

void DrumkitCloneProcessor::setGroovePreview (bool shouldPlay)
{
    if (shouldPlay && ! groovePreview.load())
        previewRestart.store (true);
    groovePreview.store (shouldPlay);
}

juce::StringArray DrumkitCloneProcessor::writeGrooveMidiForDrag() const
{
    const auto current = getKit();
    if (current == nullptr || current->pads.empty() || groove.isEmpty())
        return {};
    auto options = getMidiOptions();
    options.swing = getSwing();
    auto root = juce::File::getSpecialLocation (juce::File::tempDirectory).getChildFile ("Drumkit Clone").getChildFile ("Groove");
    for (auto& old : root.findChildFiles (juce::File::findDirectories, false))
        if (old.getLastModificationTime() < juce::Time::getCurrentTime() - juce::RelativeTime::days (1))
            old.deleteRecursively();
    return GrooveMaker::writeForDrag (*current, groove, options, root.getNonexistentChildFile ("Groove", {}, false));
}

void DrumkitCloneProcessor::setMidiTempo (double bpm)
{
    midiBpmOverride.store (bpm);
    grooveBpm.store (bpm);
    if (const auto current = getKit())
    {
        const bool unedited = groove == originalGroove;
        originalGroove = GrooveMaker::fromKit (*current, bpm, groove.length);
        if (unedited)
            setGroove (originalGroove);
    }
}

//==============================================================================
double DrumkitCloneProcessor::getMidiBpm() const
{
    const double manual = midiBpmOverride.load();
    if (manual > 0.0)
        return manual;
    const auto current = getKit();
    return current != nullptr ? current->bpm : 120.0;
}

MidiOptions DrumkitCloneProcessor::getMidiOptions() const
{
    MidiOptions o;
    o.bpm = getMidiBpm();
    o.quantize = midiQuantize.load();
    o.noteMap = midiNoteMap.load();
    o.layout = midiLayout.load();
    o.swing = getSwing();
    return o;
}

juce::StringArray DrumkitCloneProcessor::writeMidiForDrag (int pad) const
{
    const auto current = getKit();
    if (current == nullptr || current->pads.empty())
        return {};

    // a fresh folder per drag, so a DAW still reading the previous files isn't disturbed
    auto root = juce::File::getSpecialLocation (juce::File::tempDirectory).getChildFile ("Drumkit Clone").getChildFile ("MIDI");
    for (auto& old : root.findChildFiles (juce::File::findDirectories, false))
        if (old.getLastModificationTime() < juce::Time::getCurrentTime() - juce::RelativeTime::days (1))
            old.deleteRecursively();
    const auto folder = root.getNonexistentChildFile (juce::File::createLegalFileName (current->sourceName), {}, false);
    return MidiExport::writeForDrag (*current, getMidiOptions(), folder, pad);
}

//==============================================================================
// The kit itself is saved with the project (one-shots as 24-bit FLAC), so a session
// reopens with its pads even if the original file has moved.
void DrumkitCloneProcessor::getStateInformation (juce::MemoryBlock& dest)
{
    auto root = apvts.copyState();
    root.removeChild (root.getChildWithName ("Kit"), nullptr);
    root.setProperty ("sensitivity", sensitivity.load(), nullptr);
    root.setProperty ("separation", separation.load(), nullptr);
    root.setProperty ("aiIsolation", aiIsolation.load(), nullptr);
    root.setProperty ("groove", groove.toString(), nullptr);
    root.setProperty ("grooveOriginal", originalGroove.toString(), nullptr);
    root.setProperty ("grooveSync", grooveSync.load(), nullptr);
    root.setProperty ("grooveVariation", grooveVariation.load(), nullptr);
    root.setProperty ("grooveRolls", grooveRolls.load(), nullptr);
    root.setProperty ("midiBpm", midiBpmOverride.load(), nullptr);
    root.setProperty ("midiQuantize", midiQuantize.load(), nullptr);
    root.setProperty ("midiNoteMap", midiNoteMap.load(), nullptr);
    root.setProperty ("midiLayout", midiLayout.load(), nullptr);

    Kit::Ptr current;
    {
        const juce::ScopedLock sl (kitLock);
        current = kit;
        root.setProperty ("sourcePath", sourcePath, nullptr);
    }

    if (current != nullptr && ! current->pads.empty())
    {
        juce::ValueTree k ("Kit");
        k.setProperty ("sourceName", current->sourceName, nullptr);
        k.setProperty ("sourceSeconds", current->sourceSeconds, nullptr);
        k.setProperty ("totalHits", current->totalHits, nullptr);
        k.setProperty ("bpm", current->bpm, nullptr);
        k.setProperty ("overview", juce::MemoryBlock (current->overview.data(), current->overview.size() * sizeof (float)), nullptr);

        juce::MemoryBlock hitData;
        {
            juce::MemoryOutputStream hs (hitData, false);
            for (auto& h : current->hits)
            {
                hs.writeFloat (h.position);
                hs.writeShort ((short) h.pad);
                hs.writeDouble (h.seconds);
                hs.writeFloat (h.velocity);
            }
        }
        k.setProperty ("hits2", hitData, nullptr);

        juce::FlacAudioFormat flac;
        for (auto& pad : current->pads)
        {
            juce::MemoryBlock encoded;
            {
                auto* ms = new juce::MemoryOutputStream (encoded, false);
                const auto& source = pad.original.getNumSamples() > 0 ? pad.original : pad.audio;
                std::unique_ptr<juce::AudioFormatWriter> writer (flac.createWriterFor (ms, pad.sampleRate,
                                                                                       (unsigned int) source.getNumChannels(), 24, {}, 5));
                if (writer == nullptr) { delete ms; continue; }
                writer->writeFromAudioSampleBuffer (source, 0, source.getNumSamples());
            }
            juce::ValueTree p ("Pad");
            p.setProperty ("name", pad.name, nullptr);
            p.setProperty ("type", pad.type, nullptr);
            p.setProperty ("hits", pad.hitCount, nullptr);
            p.setProperty ("audio", encoded, nullptr);
            if (! pad.edit.isDefault())
            {
                p.setProperty ("editStart", pad.edit.start, nullptr);
                p.setProperty ("editEnd", pad.edit.end, nullptr);
                p.setProperty ("editFadeIn", pad.edit.fadeIn, nullptr);
                p.setProperty ("editFadeOut", pad.edit.fadeOut, nullptr);
                p.setProperty ("editReverse", pad.edit.reverse, nullptr);
                p.setProperty ("editPitch", pad.edit.pitch, nullptr);
                p.setProperty ("editStretch", pad.edit.stretch, nullptr);
            }
            k.appendChild (p, nullptr);
        }
        root.appendChild (k, nullptr);
    }

    juce::MemoryOutputStream out (dest, false);
    root.writeToStream (out);
}

void DrumkitCloneProcessor::setStateInformation (const void* data, int size)
{
    auto root = juce::ValueTree::readFromData (data, (size_t) size);
    if (! root.isValid() || root.getType() != apvts.state.getType())
        return;

    auto k = root.getChildWithName ("Kit");
    root.removeChild (k, nullptr);

    sensitivity.store ((float) root.getProperty ("sensitivity", 0.5f));
    separation.store ((float) root.getProperty ("separation", 0.5f));
    aiIsolation.store ((int) root.getProperty ("aiIsolation", (int) AnalysisSettings::aiAuto));
    root.removeProperty ("aiIsolation", nullptr);
    grooveSync.store ((bool) root.getProperty ("grooveSync", false));
    grooveVariation.store ((float) root.getProperty ("grooveVariation", 0.6f));
    grooveRolls.store ((float) root.getProperty ("grooveRolls", 0.3f));
    const auto savedGroove = Groove::fromString (root.getProperty ("groove").toString());
    originalGroove = Groove::fromString (root.getProperty ("grooveOriginal").toString());
    for (auto id : { "groove", "grooveOriginal", "grooveSync", "grooveVariation", "grooveRolls" })
        root.removeProperty (id, nullptr);
    midiBpmOverride.store ((double) root.getProperty ("midiBpm", 0.0));
    midiQuantize.store ((int) root.getProperty ("midiQuantize", 0));
    midiNoteMap.store ((int) root.getProperty ("midiNoteMap", (int) MidiOptions::padNotes));
    midiLayout.store ((int) root.getProperty ("midiLayout", (int) MidiOptions::filePerDrum));
    for (auto id : { "midiBpm", "midiQuantize", "midiNoteMap", "midiLayout" })
        root.removeProperty (id, nullptr);

    Kit::Ptr restored;
    if (k.isValid())
    {
        restored = new Kit();
        restored->sourceName = k["sourceName"].toString();
        restored->sourceSeconds = k["sourceSeconds"];
        restored->totalHits = k["totalHits"];
        restored->bpm = k.getProperty ("bpm", 120.0);

        if (auto* ov = k["overview"].getBinaryData())
        {
            restored->overview.resize (ov->getSize() / sizeof (float));
            std::memcpy (restored->overview.data(), ov->getData(), restored->overview.size() * sizeof (float));
        }
        if (auto* hd = k["hits2"].getBinaryData())
        {
            juce::MemoryInputStream hs (*hd, false);
            while (hs.getNumBytesRemaining() >= 18)
            {
                HitMark m;
                m.position = hs.readFloat();
                m.pad = hs.readShort();
                m.seconds = hs.readDouble();
                m.velocity = hs.readFloat();
                restored->hits.push_back (m);
            }
        }
        else if (auto* old = k["hits"].getBinaryData())     // saved before MIDI export existed
        {
            juce::MemoryInputStream hs (*old, false);
            while (hs.getNumBytesRemaining() >= 6)
            {
                HitMark m;
                m.position = hs.readFloat();
                m.pad = hs.readShort();
                m.seconds = m.position * restored->sourceSeconds;
                restored->hits.push_back (m);
            }
        }

        juce::FlacAudioFormat flac;
        for (auto p : k)
        {
            auto* encoded = p["audio"].getBinaryData();
            if (encoded == nullptr || (int) restored->pads.size() >= kMaxPads)
                continue;
            std::unique_ptr<juce::AudioFormatReader> reader (flac.createReaderFor (new juce::MemoryInputStream (*encoded, false), true));
            if (reader == nullptr)
                continue;

            PadSample pad;
            pad.name = p["name"].toString();
            pad.type = p["type"];
            pad.hitCount = p["hits"];
            pad.sampleRate = reader->sampleRate;
            pad.original.setSize ((int) reader->numChannels, (int) reader->lengthInSamples);
            reader->read (&pad.original, 0, (int) reader->lengthInSamples, 0, true, true);
            pad.edit.start = p.getProperty ("editStart", 0.0f);
            pad.edit.end = p.getProperty ("editEnd", 1.0f);
            pad.edit.fadeIn = p.getProperty ("editFadeIn", 0.0f);
            pad.edit.fadeOut = p.getProperty ("editFadeOut", 0.0f);
            pad.edit.reverse = p.getProperty ("editReverse", false);
            pad.edit.pitch = p.getProperty ("editPitch", 0.0f);
            pad.edit.stretch = p.getProperty ("editStretch", 1.0f);
            pad.applyEdit();
            restored->pads.push_back (std::move (pad));
        }
    }

    cancelAnalysis();
    {
        const juce::ScopedLock sl (kitLock);
        sourcePath = root.getProperty ("sourcePath").toString();
        status = {};
        hasPending = false;
        pendingKit = nullptr;
    }
    root.removeProperty ("sourcePath", nullptr);
    apvts.replaceState (root);
    setKit (restored);
    setGroove (savedGroove);
    grooveBpm.store (getMidiBpm());
    sendChangeMessage();
}

//==============================================================================
juce::AudioProcessorEditor* DrumkitCloneProcessor::createEditor()
{
    return new DrumkitCloneEditor (*this);
}

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter()
{
    return new DrumkitCloneProcessor();
}
