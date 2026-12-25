#include "Processor.h"
#include "Editor.h"

StemStudioProcessor::StemStudioProcessor()
    : AudioProcessor (BusesProperties().withInput ("Input", juce::AudioChannelSet::stereo())
                                       .withOutput ("Output", juce::AudioChannelSet::stereo()))
{
    engine.addChangeListener (this);
}

StemStudioProcessor::~StemStudioProcessor()
{
    cancelPendingUpdate();
    engine.removeChangeListener (this);
    writer.reset(); // the host no longer calls processBlock; this writes the rest to the file
    disk.stopThread (5000);
}

juce::File StemStudioProcessor::recordings()
{
    // Never cleaned up by us: a recording may be the only copy of a performance.
    const auto custom = juce::SystemStats::getEnvironmentVariable ("STEMSTUDIO_RECORDINGS", {}); // for the tests
    if (custom.isNotEmpty())
        return juce::File (custom);
    return juce::File::getSpecialLocation (juce::File::userMusicDirectory).getChildFile ("Stem Studio/Recordings");
}

// ---------------------------------------------------------------------------------------------
bool StemStudioProcessor::setSource (const juce::File& file)
{
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const std::unique_ptr<juce::AudioFormatReader> reader (formats.createReaderFor (file));
    const auto known = juce::WildcardFileFilter (readableTypes(), {}, {}).isFileSuitable (file);
    notice = {};
    if (! file.existsAsFile() || (reader == nullptr && ! known))
        notice = "This is not an audio file: " + file.getFileName();
    else if (reader != nullptr && reader->lengthInSamples < static_cast<juce::int64> (reader->sampleRate))
        notice = "The audio must be at least one second long.";
    else
    {
        // Formats only the engine can read (such as mp3 on some systems) have no length here.
        currentSource = { file, reader != nullptr ? static_cast<double> (reader->lengthInSamples) / reader->sampleRate : 0.0, 0.0, {} };
        options.projectTempo = false;
    }
    sendChangeMessage();
    return notice.isEmpty();
}

bool StemStudioProcessor::startRecording()
{
    if (recordState != Recording::off)
        return false;
    player.stop();
    notice = {};
    const auto channels = getMainBusNumInputChannels();
    const auto name = "Recording " + juce::Time::getCurrentTime().formatted ("%Y-%m-%d %H.%M.%S");
    recordingFile = recordings().getNonexistentChildFile (name, ".wav", true);
    std::unique_ptr<juce::FileOutputStream> stream;
    if (recordings().createDirectory().wasOk())
        stream = std::make_unique<juce::FileOutputStream> (recordingFile);

    std::unique_ptr<juce::AudioFormatWriter> wav;
    if (stream != nullptr && stream->openedOk() && channels > 0 && getSampleRate() > 0)
        wav.reset (juce::WavAudioFormat().createWriterFor (stream.get(), getSampleRate(),
                                                          static_cast<unsigned int> (channels), 32, {}, 0));
    if (wav == nullptr)
    {
        notice = "Cannot record to " + recordings().getFullPathName();
        sendChangeMessage();
        return false;
    }
    stream.release(); // now owned by the writer
    if (! disk.isThreadRunning())
        disk.startThread();
    auto fresh = std::make_unique<Writer> (wav.release(), disk, 1 << 18);
    recordedSamples = 0;
    samplesLost = false;
    recordingEnded = false;
    {
        const juce::SpinLock::ScopedLockType sl (writerLock);
        writer = std::move (fresh);
        writerChannels = channels;
        recordState = Recording::armed;
    }
    sendChangeMessage();
    return true;
}

void StemStudioProcessor::stopRecording()
{
    if (recordState != Recording::off)
        finishRecording();
}

double StemStudioProcessor::recordedSeconds() const
{
    return getSampleRate() > 0 ? static_cast<double> (recordedSamples.load()) / getSampleRate() : 0.0;
}

void StemStudioProcessor::finishRecording()
{
    std::unique_ptr<Writer> finished;
    {
        const juce::SpinLock::ScopedLockType sl (writerLock);
        finished = std::move (writer);
        recordState = Recording::off;
    }
    if (finished == nullptr)
        return;
    finished.reset(); // writes what is still buffered and closes the file

    if (recordedSamples == 0)
    {
        recordingFile.deleteFile();
        notice = "Nothing was recorded. Press Record, then start playback in your DAW.";
        sendChangeMessage();
        return;
    }
    if (setSource (recordingFile))
    {
        currentSource.bpm = startBpm;
        options.projectTempo = startBpm > 0;
        if (startBar > 0)
            currentSource.startsAt = juce::String (static_cast<int> (startBar)) + "."
                                   + juce::String (static_cast<int> (startBeat));
        if (samplesLost)
            notice = "The disk was too slow and parts of the recording are missing. Please record again.";
    }
}

void StemStudioProcessor::split()
{
    if (! currentSource.file.existsAsFile())
    {
        notice = "The audio file was moved or deleted.";
        sendChangeMessage();
        return;
    }
    notice = {};
    auto* settings = new juce::DynamicObject();
    const juce::var holder (settings);
    if (! options.stems.isEmpty())
    {
        juce::Array<juce::var> ids;
        for (auto& id : options.stems)
            ids.add (id);
        settings->setProperty ("stems", ids);
    }
    settings->setProperty ("quality", options.quality);
    settings->setProperty ("midi", options.midi);
    const auto bpm = currentSource.bpm > 0 ? currentSource.bpm : hostBpm.load();
    if (options.projectTempo && bpm >= 20 && bpm <= 400)
        settings->setProperty ("bpm", bpm);
    engine.submit (currentSource.file, currentSource.file.getFileNameWithoutExtension(), holder);
}

bool StemStudioProcessor::openSession (const juce::File& folder)
{
    juce::String error;
    if (auto loaded = Session::load (folder, error))
    {
        notice = loaded->warnings.joinIntoString (". ");
        currentSession = loaded;
        player.setSession (loaded);
    }
    else
        notice = error;
    sendChangeMessage();
    return error.isEmpty();
}

void StemStudioProcessor::changeListenerCallback (juce::ChangeBroadcaster*)
{
    const auto s = engine.snapshot();
    if (s.job == Engine::Job::done && s.jobNumber != seenJob)
    {
        seenJob = s.jobNumber;
        openSession (s.folder);
    }
    sendChangeMessage();
}

// ---------------------------------------------------------------------------------------------
void StemStudioProcessor::prepareToPlay (double sampleRate, int samplesPerBlock)
{
    if (recordState != Recording::off) // the file has a fixed rate and channel count
    {
        recordingEnded = true;
        triggerAsyncUpdate();
    }
    player.prepare (sampleRate, samplesPerBlock);
}

bool StemStudioProcessor::isBusesLayoutSupported (const BusesLayout& layout) const
{
    const auto in = layout.getMainInputChannelSet(), out = layout.getMainOutputChannelSet();
    return in == out && (in == juce::AudioChannelSet::mono() || in == juce::AudioChannelSet::stereo());
}

void StemStudioProcessor::processBlock (juce::AudioBuffer<float>& buffer, juce::MidiBuffer&)
{
    const juce::ScopedNoDenormals noDenormals;
    if (recordState != Recording::off && ! recordingEnded)
        capture (buffer);
    else if (auto* head = getPlayHead())
        if (const auto p = head->getPosition())
            hostBpm = p->getBpm().orFallback (0.0);
    player.process (buffer, isNonRealtime());
}

void StemStudioProcessor::capture (const juce::AudioBuffer<float>& buffer)
{
    juce::Optional<juce::AudioPlayHead::PositionInfo> position;
    if (auto* head = getPlayHead())
        position = head->getPosition();
    const auto playing = ! position.hasValue() || position->getIsPlaying(); // no transport: record at once

    const juce::SpinLock::ScopedTryLockType sl (writerLock);
    if (! sl.isLocked() || writer == nullptr)
        return;
    if (recordState == Recording::armed)
    {
        if (! playing)
            return;
        startBpm = startBar = startBeat = 0.0;
        if (position.hasValue())
        {
            const auto bpm = position->getBpm().orFallback (0.0);
            const auto meter = position->getTimeSignature().orFallback (juce::AudioPlayHead::TimeSignature {});
            startBpm = hostBpm = bpm;
            if (const auto ppq = position->getPpqPosition(); ppq.hasValue() && *ppq >= 0 && meter.numerator > 0 && meter.denominator > 0)
            {
                const auto beat = *ppq * meter.denominator / 4.0 + 1.0e-6;
                startBar = std::floor (beat / meter.numerator) + 1.0;
                startBeat = std::floor (std::fmod (beat, static_cast<double> (meter.numerator))) + 1.0;
            }
        }
        recordState = Recording::running;
    }
    else if (! playing)
    {
        recordingEnded = true;
        triggerAsyncUpdate();
        return;
    }
    if (buffer.getNumChannels() < writerChannels)
        return;
    if (! writer->write (buffer.getArrayOfReadPointers(), buffer.getNumSamples()))
        samplesLost = true;
    recordedSamples += buffer.getNumSamples();
}

void StemStudioProcessor::handleAsyncUpdate()
{
    juce::ValueTree saved;
    {
        const juce::ScopedLock sl (restoreLock);
        std::swap (saved, toRestore);
    }
    if (saved.isValid())
        restore (saved);
    if (recordingEnded.exchange (false))
        finishRecording();
}

// ---------------------------------------------------------------------------------------------
void StemStudioProcessor::getStateInformation (juce::MemoryBlock& block)
{
    juce::ValueTree t ("StemStudio");
    {
        const juce::ScopedLock sl (restoreLock);
        if (toRestore.isValid()) // asked before the message thread got to apply it
            t = toRestore.createCopy();
        else
        {
            t.setProperty ("stems", options.stems.joinIntoString (","), nullptr);
            t.setProperty ("quality", options.quality, nullptr);
            t.setProperty ("midi", options.midi, nullptr);
            t.setProperty ("projectTempo", options.projectTempo, nullptr);
            t.setProperty ("source", currentSource.file.getFullPathName(), nullptr);
            t.setProperty ("sourceBpm", currentSource.bpm, nullptr);
            t.setProperty ("startsAt", currentSource.startsAt, nullptr);
            t.setProperty ("session", currentSession != nullptr ? currentSession->folder.getFullPathName() : juce::String(), nullptr);
            t.setProperty ("width", editorSize.x, nullptr);
            t.setProperty ("height", editorSize.y, nullptr);
        }
    }
    juce::MemoryOutputStream out (block, false);
    t.writeToStream (out);
}

void StemStudioProcessor::setStateInformation (const void* data, int size)
{
    if (data == nullptr || size <= 0)
        return;
    const auto t = juce::ValueTree::readFromData (data, static_cast<size_t> (size));
    if (! t.hasType ("StemStudio"))
        return;
    {
        const juce::ScopedLock sl (restoreLock);
        toRestore = t;
    }
    if (juce::MessageManager::getInstance()->isThisTheMessageThread())
        handleAsyncUpdate();
    else
        triggerAsyncUpdate();
}

void StemStudioProcessor::restore (const juce::ValueTree& t)
{
    const auto file = t["source"].toString();
    currentSource = {};
    if (juce::File::isAbsolutePath (file) && setSource (juce::File (file)))
    {
        currentSource.bpm = t["sourceBpm"];
        currentSource.startsAt = t["startsAt"].toString();
    }
    options.stems = juce::StringArray::fromTokens (t["stems"].toString(), ",", {});
    options.stems.removeEmptyStrings();
    const auto quality = t["quality"].toString();
    options.quality = juce::StringArray { "fast", "studio", "max" }.contains (quality) ? quality : "studio";
    options.midi = t.getProperty ("midi", true);
    options.projectTempo = t["projectTempo"];
    editorSize = { static_cast<int> (t.getProperty ("width", 940)), static_cast<int> (t.getProperty ("height", 660)) };
    const auto folder = t["session"].toString();
    currentSession = nullptr;
    if (juce::File::isAbsolutePath (folder))
        openSession (juce::File (folder));
    else
        player.setSession (nullptr);
    sendChangeMessage();
}

juce::AudioProcessorEditor* StemStudioProcessor::createEditor() { return new StemStudioEditor (*this); }

juce::AudioProcessor* JUCE_CALLTYPE createPluginFilter() { return new StemStudioProcessor(); }
