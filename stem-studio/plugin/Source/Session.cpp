#include "Session.h"

std::shared_ptr<const Session> Session::load (const juce::File& folder, juce::String& error)
{
    const auto file = folder.getChildFile ("session.json");
    if (! file.existsAsFile())
    {
        error = "The session folder was moved or deleted: " + folder.getFullPathName();
        return nullptr;
    }
    const auto json = juce::JSON::parse (file);
    const auto* list = json["tracks"].getArray();
    if (list == nullptr || list->isEmpty())
    {
        error = "This folder does not contain a readable Stem Studio session.";
        return nullptr;
    }

    auto session = std::make_shared<Session>();
    session->folder = folder;
    session->title = json["title"].toString();
    session->bpm = json["bpm"];
    if (json["key"].isString())
        session->key = json["key"].toString();
    if (json["chords_midi"].isString())
        session->chordMidi = folder.getChildFile (json["chords_midi"].toString());
    if (auto* chords = json["chords"].getArray())
        for (const auto& c : *chords)
            session->chords.push_back ({ c["start"], c["end"], c["name"].toString() });
    if (auto* warnings = json["warnings"].getArray())
        for (const auto& w : *warnings)
            session->warnings.add (w.toString());
    session->seconds = json["duration"];
    session->sampleRate = json["sample_rate"];
    for (const auto& t : *list)
    {
        Track track;
        track.label = t["label"].toString();
        track.colour = juce::Colour::fromString ("ff" + t["color"].toString().substring (1));
        track.audio = folder.getChildFile (t["file"].toString());
        if (t["midi"].isString())
            track.midi = folder.getChildFile (t["midi"].toString());
        if (auto* notes = t["notes"].getArray())
            track.notes = notes->size();
        track.silent = t["silent"];
        if (auto* peaks = t["peaks"].getArray())
        {
            track.peaks.reserve (static_cast<size_t> (peaks->size()));
            for (const auto& p : *peaks)
                track.peaks.push_back ({ static_cast<float> (p[0]), static_cast<float> (p[1]) });
        }
        session->tracks.push_back (std::move (track));
    }
    return session;
}

// ---------------------------------------------------------------------------------------------
class StemPlayer::Mix : public juce::PositionableAudioSource
{
public:
    Mix (const Session& session, juce::AudioFormatManager& formats, juce::TimeSliceThread& disk,
         const std::atomic<bool>& isOffline)
        : audible (session.tracks.size()), offline (isOffline)
    {
        for (const auto& track : session.tracks)
        {
            auto* reader = formats.createReaderFor (track.audio);
            if (reader != nullptr)
                length = juce::jmax (length, reader->lengthInSamples);
            readers.push_back (reader != nullptr
                                   ? std::make_unique<juce::BufferingAudioReader> (reader, disk, 65536) : nullptr);
        }
        for (auto& a : audible)
            a = true;
        gains.assign (readers.size(), 1.0f);
    }

    void prepareToPlay (int blockSize, double) override { block.setSize (2, blockSize); }
    void releaseResources() override {}

    void getNextAudioBlock (const juce::AudioSourceChannelInfo& info) override
    {
        info.clearActiveBufferRegion();
        // The resampler in front of us may ask for more than one host block.
        for (int done = 0; done < info.numSamples;)
        {
            const auto n = juce::jmin (info.numSamples - done, block.getNumSamples());
            if (n <= 0)
                return;
            for (size_t i = 0; i < readers.size(); ++i)
            {
                if (readers[i] == nullptr)
                    continue;
                readers[i]->setReadTimeout (offline ? 2000 : 0);
                readers[i]->read (&block, 0, n, position, true, true); // also when muted, to keep it buffered
                const auto target = audible[i] ? 1.0f : 0.0f;
                for (int c = 0; c < juce::jmin (2, info.buffer->getNumChannels()); ++c)
                    info.buffer->addFromWithRamp (c, info.startSample + done, block.getReadPointer (c), n, gains[i], target);
                gains[i] = target;
            }
            position += n;
            done += n;
        }
    }

    void setNextReadPosition (juce::int64 p) override { position = p; }
    juce::int64 getNextReadPosition() const override { return position; }
    juce::int64 getTotalLength() const override { return length; }
    bool isLooping() const override { return false; }

    std::vector<std::atomic<bool>> audible;

private:
    const std::atomic<bool>& offline;
    std::vector<std::unique_ptr<juce::BufferingAudioReader>> readers;
    std::vector<float> gains;
    juce::AudioBuffer<float> block { 2, 512 };
    std::atomic<juce::int64> position { 0 };
    juce::int64 length = 0;
};

StemPlayer::StemPlayer() { formats.registerBasicFormats(); }

StemPlayer::~StemPlayer()
{
    transport.setSource (nullptr);
    mix.reset();
    disk.stopThread (5000);
}

void StemPlayer::prepare (double sampleRate, int blockSize)
{
    scratch.setSize (2, blockSize);
    transport.prepareToPlay (blockSize, sampleRate);
}

void StemPlayer::setSession (std::shared_ptr<const Session> session)
{
    transport.stop();
    transport.setSource (nullptr); // after this the audio thread no longer touches the old mix
    mix.reset();
    if (session == nullptr)
        return;
    if (! disk.isThreadRunning())
        disk.startThread();
    mix = std::make_unique<Mix> (*session, formats, disk, offline);
    transport.setSource (mix.get(), 0, nullptr, session->sampleRate, 2);
}

void StemPlayer::setAudible (int track, bool on)
{
    if (mix != nullptr && juce::isPositiveAndBelow (track, static_cast<int> (mix->audible.size())))
        mix->audible[static_cast<size_t> (track)] = on;
}

void StemPlayer::play()
{
    if (transport.hasStreamFinished() || transport.getCurrentPosition() >= transport.getLengthInSeconds())
        transport.setPosition (0.0);
    transport.start();
}

void StemPlayer::stop() { transport.stop(); }

void StemPlayer::process (juce::AudioBuffer<float>& buffer, bool rendering)
{
    const auto playing = transport.isPlaying();
    if (! playing && ! wasPlaying) // one more block after stop() carries the transport's fade-out
        return;
    wasPlaying = playing;
    offline = rendering;
    const auto channels = juce::jmin (2, buffer.getNumChannels());
    for (int done = 0; done < buffer.getNumSamples();)
    {
        const auto n = juce::jmin (buffer.getNumSamples() - done, scratch.getNumSamples());
        if (n <= 0)
            return;
        transport.getNextAudioBlock ({ &scratch, 0, n });
        if (channels == 1)
        {
            buffer.copyFrom (0, done, scratch, 0, 0, n);
            buffer.addFrom (0, done, scratch, 1, 0, n);
            buffer.applyGain (0, done, n, 0.5f);
        }
        else
            for (int c = 0; c < channels; ++c)
                buffer.copyFrom (c, done, scratch, c, 0, n);
        done += n;
    }
}
