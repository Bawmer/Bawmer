#pragma once
#include <juce_audio_utils/juce_audio_utils.h>

/** A finished split on disk, as described by its session.json. */
struct Session
{
    struct Track
    {
        juce::String label;
        juce::Colour colour;
        juce::File audio, midi; // midi may be File()
        int notes = 0;
        bool silent = false;
        std::vector<juce::Range<float>> peaks;
    };

    struct Chord
    {
        double start = 0.0, end = 0.0;
        juce::String name;
    };

    juce::File folder;
    juce::String title, key; // key is empty in sessions made before chord detection existed
    std::vector<Chord> chords;
    juce::StringArray warnings; // extras that failed, the stems themselves are complete
    juce::File chordMidi; // may be File()
    double bpm = 0.0, seconds = 0.0, sampleRate = 0.0;
    std::vector<Track> tracks;

    /** nullptr with a reason if the folder was moved, deleted or never was a session. */
    static std::shared_ptr<const Session> load (const juce::File& folder, juce::String& error);
};

/** Plays the stems of a session from disk with solo and mute. */
class StemPlayer
{
public:
    StemPlayer();
    ~StemPlayer();

    void prepare (double sampleRate, int blockSize);
    void setSession (std::shared_ptr<const Session>);
    /** Audio thread. Overwrites the buffer while the stems play, otherwise leaves it alone. */
    void process (juce::AudioBuffer<float>&, bool offline);

    void play();
    void stop();
    bool isPlaying() const { return transport.isPlaying(); }
    double position() const { return transport.getCurrentPosition(); }
    void setPosition (double seconds) { transport.setPosition (seconds); }
    void setAudible (int track, bool);

private:
    class Mix;
    juce::AudioFormatManager formats;
    juce::TimeSliceThread disk { "Stem Studio disk" };
    std::unique_ptr<Mix> mix; // outlives its use by the transport, see setSession
    juce::AudioTransportSource transport;
    juce::AudioBuffer<float> scratch;
    std::atomic<bool> offline { false }; // a render may wait for the disk, live playback may not
    bool wasPlaying = false;
};
