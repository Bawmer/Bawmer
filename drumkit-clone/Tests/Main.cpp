// Self-test: synthesises drum material, runs the analyser and the processor, and
// optionally renders the editor to a PNG (pass an output path as the first argument).
#include "PluginProcessor.h"
#include "PluginEditor.h"
#include "MidiExport.h"
#include "DrumSeparator.h"
#include "TimeStretch.h"
#include "Groove.h"
#include <iostream>

using namespace dkc;

static int failures = 0;
#define CHECK(cond, msg) do { if (! (cond)) { ++failures; std::cout << "  FAIL: " << msg << "\n"; } } while (false)

struct Synth
{
    double sr = 44100.0;
    juce::Random rng { 42 };
    juce::AudioBuffer<float> buffer;

    explicit Synth (double seconds) { buffer.setSize (2, (int) (seconds * sr)); buffer.clear(); }

    void add (int at, int len, const std::function<float (int)>& fn, float gain)
    {
        for (int i = 0; i < len && at + i < buffer.getNumSamples(); ++i)
        {
            const float v = fn (i) * gain;
            buffer.addSample (0, at + i, v);
            buffer.addSample (1, at + i, v);
        }
    }

    void kick (double t, float g = 0.9f)
    {
        double phase = 0.0;
        add ((int) (t * sr), (int) (0.35 * sr), [&] (int i)
        {
            const double s = i / sr;
            phase += juce::MathConstants<double>::twoPi * (48.0 + 110.0 * std::exp (-s * 35.0)) / sr;
            return (float) (std::sin (phase) * std::exp (-s * 11.0));
        }, g);
    }

    void snare (double t, float g = 0.7f)
    {
        float lp = 0.0f;
        add ((int) (t * sr), (int) (0.22 * sr), [&] (int i)
        {
            const double s = i / sr;
            const float noise = rng.nextFloat() * 2.0f - 1.0f;
            lp += 0.35f * (noise - lp);
            return (float) (0.7 * (noise - 0.5f * lp) * std::exp (-s * 24.0)
                            + 0.6 * std::sin (juce::MathConstants<double>::twoPi * 195.0 * s) * std::exp (-s * 30.0));
        }, g);
    }

    void hat (double t, float g = 0.4f)
    {
        float prev = 0.0f;
        add ((int) (t * sr), (int) (0.06 * sr), [&] (int i)
        {
            const float noise = rng.nextFloat() * 2.0f - 1.0f;
            const float hp = noise - prev;      // crude high-pass
            prev = noise;
            return (float) (hp * std::exp (-(i / sr) * 90.0));
        }, g);
    }

    void bass (double t, double len, double freq, float g)
    {
        add ((int) (t * sr), (int) (len * sr), [&] (int i)
        {
            const double s = i / sr;
            const double env = juce::jmin (1.0, s / 0.08) * juce::jmin (1.0, (len - s) / 0.08);
            return (float) (env * (std::sin (juce::MathConstants<double>::twoPi * freq * s)
                                   + 0.4 * std::sin (juce::MathConstants<double>::twoPi * freq * 3.0 * s)));
        }, g);
    }
};

static void describe (const Kit& kit)
{
    std::cout << "  " << kit.totalHits << " hits -> " << kit.pads.size() << " pads:";
    for (auto& p : kit.pads)
        std::cout << "  [" << p.name << " x" << p.hitCount << ", " << juce::String (p.audio.getNumSamples() / p.sampleRate, 3) << "s]";
    std::cout << "\n";
}

static int countType (const Kit& kit, int type)
{
    int n = 0;
    for (auto& p : kit.pads) n += p.type == type ? 1 : 0;
    return n;
}

static int hitsOfType (const Kit& kit, int type)
{
    int n = 0;
    for (auto& p : kit.pads) n += p.type == type ? p.hitCount : 0;
    return n;
}

static Synth makeLoop (int bars, bool withBass, double bpm = 120.0, double tail = 0.5)
{
    const double beat = 60.0 / bpm;
    Synth s (bars * 4 * beat + tail);
    juce::Random level (7);
    for (int bar = 0; bar < bars; ++bar)
    {
        const double t0 = bar * 4 * beat;
        // kick on 1 and the "and" of 2... kept clear of snares/hats so the expected counts are exact
        s.kick (t0 + 0.0 * beat, 0.8f + 0.1f * level.nextFloat());
        s.kick (t0 + 2.5 * beat, 0.8f + 0.1f * level.nextFloat());
        s.snare (t0 + 1.0 * beat, 0.6f + 0.1f * level.nextFloat());
        s.snare (t0 + 3.0 * beat, 0.6f + 0.1f * level.nextFloat());
        for (double h : { 0.5, 1.5, 2.0, 3.5 })
            s.hat (t0 + h * beat, 0.3f + 0.1f * level.nextFloat());
        if (withBass)
        {
            static const double notes[] = { 55.0, 65.4, 73.4, 82.4, 49.0, 61.7 };
            // legato notes that change between the drum hits, a different one under each hit
            for (int n = 0; n < 4; ++n)
                s.bass (t0 + n * beat + 0.3 * beat, beat * 1.16, notes[(bar * 4 + n * 5 + bar * n) % 6] * 2.0, 0.1f);
        }
    }
    return s;
}

int main (int argc, char** argv)
{
    juce::ScopedJuceInitialiser_GUI gui;
    AnalysisSettings settings;
    const auto noProgress = [] (float) { return true; };

    std::cout << "1. clean loop (4 bars: 8 kicks, 8 snares, 16 hats)\n";
    {
        auto s = makeLoop (4, false);
        auto kit = KitAnalyzer::analyse (s.buffer, s.sr, settings, noProgress);
        describe (*kit);
        CHECK (kit->totalHits == 32, "expected 32 hits, got " << kit->totalHits);
        CHECK (kit->pads.size() == 3, "expected 3 pads");
        CHECK (hitsOfType (*kit, Kick) == 8, "expected 8 kick hits, got " << hitsOfType (*kit, Kick));
        CHECK (hitsOfType (*kit, Snare) == 8, "expected 8 snare hits, got " << hitsOfType (*kit, Snare));
        CHECK (hitsOfType (*kit, Hat) == 16, "expected 16 hat hits, got " << hitsOfType (*kit, Hat));
        for (auto& p : kit->pads)
            CHECK (std::abs (p.audio.getMagnitude (0, p.audio.getNumSamples()) - 0.89f) < 0.01f, p.name << " not normalised");
    }

    std::cout << "2. loop with a bass line underneath (8 bars)\n";
    {
        auto s = makeLoop (8, true);
        auto kit = KitAnalyzer::analyse (s.buffer, s.sr, settings, noProgress);
        describe (*kit);
        CHECK (countType (*kit, Kick) >= 1 && countType (*kit, Snare) >= 1 && countType (*kit, Hat) >= 1, "kick/snare/hat should all be found");
        CHECK (hitsOfType (*kit, Kick) >= 14, "most kicks should be grouped, got " << hitsOfType (*kit, Kick));
        CHECK (hitsOfType (*kit, Hat) >= 28, "most hats should be grouped, got " << hitsOfType (*kit, Hat));
        CHECK (kit->pads.size() <= 8, "too many pads: " << kit->pads.size());

        // isolation: the hat one-shot should have lost the bass that played under it
        for (auto& p : kit->pads)
            if (p.type == Hat)
            {
                juce::AudioBuffer<float> copy (p.audio);
                juce::IIRFilter lp;
                lp.setCoefficients (juce::IIRCoefficients::makeLowPass (p.sampleRate, 400.0));
                lp.processSamples (copy.getWritePointer (0), copy.getNumSamples());
                const float lowDb = juce::Decibels::gainToDecibels (copy.getRMSLevel (0, 0, copy.getNumSamples()) / p.audio.getRMSLevel (0, 0, p.audio.getNumSamples()));
                std::cout << "  " << p.name << ": energy below 400 Hz " << juce::String (lowDb, 1) << " dB re. total\n";
                CHECK (lowDb < -18.0f, "bass leaked into " << p.name);
            }
    }

    std::cout << "3. single one-shot\n";
    {
        Synth s (1.0);
        s.snare (0.05);
        auto kit = KitAnalyzer::analyse (s.buffer, s.sr, settings, noProgress);
        describe (*kit);
        CHECK (kit->pads.size() == 1 && kit->totalHits == 1, "expected exactly one pad from one hit");
    }

    std::cout << "4. silence / tiny input\n";
    {
        juce::AudioBuffer<float> silent (2, 44100);
        silent.clear();
        auto kit = KitAnalyzer::analyse (silent, 44100.0, settings, noProgress);
        CHECK (kit != nullptr && kit->pads.empty(), "silence should give an empty kit");
        juce::AudioBuffer<float> tiny (1, 10);
        tiny.clear();
        CHECK (KitAnalyzer::analyse (tiny, 44100.0, settings, noProgress) != nullptr, "tiny input should not fail");
    }

    std::cout << "5. long input (3 minutes, 96 kHz) + cancel\n";
    {
        Synth s (180.0);
        s.sr = 96000.0;
        s.buffer.setSize (2, (int) (180.0 * 96000.0));
        s.buffer.clear();
        for (double t = 0.0; t < 179.0; t += 0.25)
        {
            const int step = (int) std::lround (t * 4.0) % 8;
            if (step == 0 || step == 5) s.kick (t); else if (step == 2 || step == 6) s.snare (t); else s.hat (t);
        }
        const auto startTime = juce::Time::getMillisecondCounterHiRes();
        auto kit = KitAnalyzer::analyse (s.buffer, s.sr, settings, noProgress);
        std::cout << "  analysed in " << juce::String ((juce::Time::getMillisecondCounterHiRes() - startTime) / 1000.0, 2) << " s\n";
        describe (*kit);
        CHECK (std::abs (kit->totalHits - 716) <= 4, "expected ~716 hits, got " << kit->totalHits);
        CHECK (kit->pads.size() >= 3 && kit->pads.size() <= 5, "expected 3-5 pads");
        CHECK (KitAnalyzer::analyse (s.buffer, s.sr, settings, [] (float p) { return p < 0.3f; }) == nullptr, "cancel should return null");
    }

    std::cout << "6. MIDI: tempo, one part per drum, timing, GM map, multi-track\n";
    {
        auto s = makeLoop (4, false);
        auto kit = KitAnalyzer::analyse (s.buffer, s.sr, settings, noProgress);
        std::cout << "  detected tempo: " << kit->bpm << " BPM\n";
        CHECK (std::abs (kit->bpm - 120.0) < 0.5, "expected ~120 BPM, got " << kit->bpm);

        auto exact = makeLoop (4, false, 97.0, 0.0);      // a loop cut to exactly 4 bars
        auto kit97 = KitAnalyzer::analyse (exact.buffer, exact.sr, settings, noProgress);
        std::cout << "  exact 4-bar loop at 97 BPM -> " << kit97->bpm << " BPM\n";
        CHECK (std::abs (kit97->bpm - 97.0) < 0.05, "expected 97 BPM, got " << kit97->bpm);

        MidiOptions o;
        o.bpm = kit->bpm;
        o.quantize = 4;
        const int q = MidiExport::ticksPerQuarter;
        auto ticksOf = [] (const juce::MidiMessageSequence& seq, int& note, std::vector<int>& vel)
        {
            std::vector<int> t;
            for (auto* e : seq)
                if (e->message.isNoteOn()) { t.push_back ((int) e->message.getTimeStamp()); note = e->message.getNoteNumber(); vel.push_back (e->message.getVelocity()); }
            return t;
        };
        auto padOfType = [&] (int type) { for (int i = 0; i < (int) kit->pads.size(); ++i) if (kit->pads[(size_t) i].type == type) return i; return -1; };

        const int kick = padOfType (Kick), snare = padOfType (Snare), hat = padOfType (Hat);
        CHECK (kick >= 0 && snare >= 0 && hat >= 0, "kick/snare/hat pads missing");
        if (kick >= 0 && snare >= 0 && hat >= 0)
        {
            std::vector<int> expKick, expSnare, expHat;
            for (int bar = 0; bar < 4; ++bar)
            {
                for (double b : { 0.0, 2.5 }) expKick.push_back ((int) std::lround ((bar * 4 + b) * q));
                for (double b : { 1.0, 3.0 }) expSnare.push_back ((int) std::lround ((bar * 4 + b) * q));
                for (double b : { 0.5, 1.5, 2.0, 3.5 }) expHat.push_back ((int) std::lround ((bar * 4 + b) * q));
            }
            int note = -1;
            std::vector<int> vel;
            CHECK (ticksOf (MidiExport::padSequence (*kit, kick, o), note, vel) == expKick, "kick MIDI timing wrong");
            CHECK (note == 36 + kick, "kick should use its pad note");
            CHECK (*std::max_element (vel.begin(), vel.end()) == 127 && *std::min_element (vel.begin(), vel.end()) > 90, "kick velocities off");
            CHECK (ticksOf (MidiExport::padSequence (*kit, snare, o), note, vel) == expSnare, "snare MIDI timing wrong");
            CHECK (ticksOf (MidiExport::padSequence (*kit, hat, o), note, vel) == expHat, "hat MIDI timing wrong");

            // unquantised timing should still land within ~2 ms of the grid
            o.quantize = 0;
            vel.clear();
            const auto raw = ticksOf (MidiExport::padSequence (*kit, snare, o), note, vel);
            int worst = 0;
            for (size_t i = 0; i < raw.size() && i < expSnare.size(); ++i) worst = juce::jmax (worst, std::abs (raw[i] - expSnare[i]));
            std::cout << "  unquantised snare: worst offset " << worst << " ticks (" << juce::String (worst * 0.5 / q * 1000.0, 2) << " ms)\n";
            CHECK (worst <= 4, "unquantised timing too far off");
            o.quantize = 4;

            o.noteMap = MidiOptions::generalMidi;
            CHECK (MidiExport::noteFor (*kit, kick, o.noteMap) == 36 && MidiExport::noteFor (*kit, snare, o.noteMap) == 38
                   && MidiExport::noteFor (*kit, hat, o.noteMap) == 42, "GM note map wrong");
        }

        auto folder = juce::File::createTempFile ("midi");
        o.layout = MidiOptions::filePerDrum;
        auto files = MidiExport::writeForDrag (*kit, o, folder);
        CHECK (files.size() == (int) kit->pads.size(), "expected one MIDI file per drum, got " << files.size());
        int totalNotes = 0;
        for (auto& f : files)
        {
            juce::FileInputStream in ((juce::File (f)));
            juce::MidiFile mf;
            CHECK (mf.readFrom (in), "can't read back " << f);
            CHECK (mf.getNumTracks() == 1 && mf.getTimeFormat() == q, "per-drum file layout wrong");
            juce::MidiMessageSequence tempos;
            mf.findAllTempoEvents (tempos);
            CHECK (tempos.getNumEvents() == 1 && std::abs (60.0 / tempos.getEventPointer (0)->message.getTempoSecondsPerQuarterNote() - kit->bpm) < 0.01, "tempo missing in " << f);
            for (auto* e : *mf.getTrack (0)) totalNotes += e->message.isNoteOn() ? 1 : 0;
        }
        std::cout << "  per-drum files: " << files.joinIntoString (", ").replace (folder.getFullPathName() + "/", "") << "\n";
        CHECK (totalNotes == 32, "expected 32 notes across the files, got " << totalNotes);

        o.layout = MidiOptions::multiTrackFile;
        auto multi = MidiExport::writeForDrag (*kit, o, folder);
        CHECK (multi.size() == 1, "multi-track should be a single file");
        if (multi.size() == 1)
        {
            juce::FileInputStream in ((juce::File (multi[0])));
            juce::MidiFile mf;
            mf.readFrom (in);
            CHECK (mf.getNumTracks() == (int) kit->pads.size() + 1, "multi-track should have a tempo track plus one per drum");
            bool named = false;
            for (auto* e : *mf.getTrack (1)) named |= e->message.isTrackNameEvent() && e->message.getTextFromTextMetaEvent() == kit->pads[0].name;
            CHECK (named, "tracks should be named after the drums");
        }
        CHECK (MidiExport::writeForDrag (*kit, o, folder, 1).size() == 1, "single-pad drag should write one file");
        folder.deleteRecursively();
    }

    std::cout << "7. processor: file load, MIDI playback, state round-trip\n";
    {
        auto s = makeLoop (4, true);
        auto wavFile = juce::File::createTempFile (".wav");
        {
            juce::WavAudioFormat wav;
            std::unique_ptr<juce::AudioFormatWriter> w (wav.createWriterFor (new juce::FileOutputStream (wavFile), s.sr, 2, 16, {}, 0));
            w->writeFromAudioSampleBuffer (s.buffer, 0, s.buffer.getNumSamples());
        }

        DrumkitCloneProcessor proc;
        proc.setPlayConfigDetails (0, 2, 48000.0, 256);
        proc.prepareToPlay (48000.0, 256);
        proc.loadFile (wavFile);
        for (int i = 0; i < 600 && (proc.isAnalysing() || proc.getKit() == nullptr); ++i)
            juce::MessageManager::getInstance()->runDispatchLoopUntil (50);

        auto kit = proc.getKit();
        CHECK (kit != nullptr && kit->pads.size() >= 3, "processor should have a kit after loading");
        if (kit != nullptr)
        {
            describe (*kit);
            auto renderNote = [&] (DrumkitCloneProcessor& p, int note)
            {
                juce::AudioBuffer<float> out (2, 256);
                juce::MidiBuffer midi;
                midi.addEvent (juce::MidiMessage::noteOn (10, note, (juce::uint8) 110), 17);
                p.processBlock (out, midi);
                for (int i = 0; i < 17; ++i)
                    CHECK (out.getSample (0, i) == 0.0f, "audio before the note-on offset");
                float peak = out.getMagnitude (0, 256);
                for (int b = 0; b < 300; ++b)
                {
                    midi.clear();
                    p.processBlock (out, midi);
                    peak = juce::jmax (peak, out.getMagnitude (0, 256));
                }
                return peak;
            };

            for (int i = 0; i < (int) kit->pads.size(); ++i)
                CHECK (renderNote (proc, 36 + i) > 0.1f, "pad " << i + 1 << " produced no sound");
            CHECK (renderNote (proc, 36 + (int) kit->pads.size()) == 0.0f, "empty pad should be silent");
            CHECK (renderNote (proc, 20) == 0.0f, "out-of-range note should be silent");

            proc.apvts.getParameter ("tune2")->setValueNotifyingHost (0.75f);
            proc.midiQuantize.store (4);
            proc.midiNoteMap.store (MidiOptions::generalMidi);
            juce::MemoryBlock state;
            proc.getStateInformation (state);
            std::cout << "  state size: " << state.getSize() / 1024 << " KiB\n";

            DrumkitCloneProcessor other;
            other.setPlayConfigDetails (0, 2, 44100.0, 256);
            other.prepareToPlay (44100.0, 256);
            other.setStateInformation (state.getData(), (int) state.getSize());
            auto restored = other.getKit();
            CHECK (restored != nullptr && restored->pads.size() == kit->pads.size(), "kit should survive a state round-trip");
            CHECK (restored != nullptr && restored->hits.size() == kit->hits.size(), "hit markers should survive");
            if (restored != nullptr && restored->pads.size() == kit->pads.size())
                for (size_t i = 0; i < kit->pads.size(); ++i)
                {
                    const auto& a = kit->pads[i].audio; const auto& b = restored->pads[i].audio;
                    CHECK (a.getNumSamples() == b.getNumSamples() && restored->pads[i].name == kit->pads[i].name, "pad " << i << " differs");
                    float maxDiff = 0.0f;
                    for (int n = 0; n < juce::jmin (a.getNumSamples(), b.getNumSamples()); ++n)
                        maxDiff = juce::jmax (maxDiff, std::abs (a.getSample (0, n) - b.getSample (0, n)));
                    CHECK (maxDiff < 1.0e-5f, "pad " << i << " audio changed by " << maxDiff);
                }
            CHECK (std::abs (other.apvts.getParameter ("tune2")->getValue() - 0.75f) < 1.0e-4f, "parameter should be restored");
            CHECK (restored != nullptr && std::abs (restored->bpm - kit->bpm) < 1.0e-9, "tempo should survive");
            if (restored != nullptr && restored->hits.size() == kit->hits.size())
                for (size_t i = 0; i < kit->hits.size(); ++i)
                    CHECK (restored->hits[i].seconds == kit->hits[i].seconds && restored->hits[i].velocity == kit->hits[i].velocity, "hit timing should survive");
            CHECK (other.midiQuantize.load() == 4 && other.midiNoteMap.load() == MidiOptions::generalMidi, "MIDI options should survive");
            CHECK (other.writeMidiForDrag().size() == (int) kit->pads.size(), "processor MIDI drag should write one file per drum");
            CHECK (renderNote (other, 36) > 0.1f, "restored kit should play");

            auto folder = juce::File::createTempFile ("kit");
            juce::String error;
            CHECK (other.exportKit (folder, error), "export failed: " << error);
            CHECK (folder.getNumberOfChildFiles (juce::File::findFiles, "*.wav") == (int) kit->pads.size(), "export should write one WAV per pad");
            CHECK (folder.getChildFile ("MIDI").getNumberOfChildFiles (juce::File::findFiles, "*.mid") == (int) kit->pads.size() + 1, "export should write the MIDI files");
            folder.deleteRecursively();

            if (argc > 1)
            {
                std::unique_ptr<juce::AudioProcessorEditor> editor (proc.createEditor());
                static_cast<DrumkitCloneEditor*> (editor.get())->padPressed (1);
                juce::MessageManager::getInstance()->runDispatchLoopUntil (100);
                auto image = editor->createComponentSnapshot (editor->getLocalBounds(), true, 2.0f);
                juce::File png (juce::File::getCurrentWorkingDirectory().getChildFile (argv[1]));
                png.deleteFile();
                juce::FileOutputStream os (png);
                juce::PNGImageFormat().writeImageToStream (image, os);
                std::cout << "  editor snapshot: " << png.getFullPathName() << "\n";

                // the sample editor, with a trim, fades and reverse applied
                SampleEdit e;
                e.start = 0.04f; e.end = 0.7f; e.fadeIn = 0.003f; e.fadeOut = 0.04f;
                proc.applyPadEdit (0, e);
                juce::MessageManager::getInstance()->runDispatchLoopUntil (50);
                static_cast<DrumkitCloneEditor*> (editor.get())->editPad (0);
                juce::MessageManager::getInstance()->runDispatchLoopUntil (100);
                auto editImage = editor->createComponentSnapshot (editor->getLocalBounds(), true, 2.0f);
                auto editPng = png.getSiblingFile (png.getFileNameWithoutExtension() + "-edit.png");
                editPng.deleteFile();
                juce::FileOutputStream eos (editPng);
                juce::PNGImageFormat().writeImageToStream (editImage, eos);
                std::cout << "  sample editor snapshot: " << editPng.getFullPathName() << "\n";

                // the groove view with a rolled groove, a bit of swing and the playhead running
                proc.grooveRolls.store (0.8f);
                proc.setGrooveLength (32);
                proc.rollNewGroove();
                proc.apvts.getParameter ("swing")->setValueNotifyingHost (0.32f);   // 58 %
                proc.setGroovePreview (true);
                {
                    juce::AudioBuffer<float> out (2, 512);
                    for (int b = 0; b < 140; ++b) { juce::MidiBuffer none; proc.processBlock (out, none); }
                }
                auto* ed = static_cast<DrumkitCloneEditor*> (editor.get());
                ed->showGroove (true);
                juce::MessageManager::getInstance()->runDispatchLoopUntil (150);
                auto grooveImage = editor->createComponentSnapshot (editor->getLocalBounds(), true, 2.0f);
                auto groovePng = png.getSiblingFile (png.getFileNameWithoutExtension() + "-groove.png");
                groovePng.deleteFile();
                juce::FileOutputStream gos (groovePng);
                juce::PNGImageFormat().writeImageToStream (grooveImage, gos);
                proc.setGroovePreview (false);
                std::cout << "  groove snapshot: " << groovePng.getFullPathName() << "\n";
            }
        }
        wavFile.deleteFile();
    }

    std::cout << "8. sample editing: trim, reverse, fades, save/restore, replace a pad\n";
    {
        auto loop = makeLoop (4, false);
        DrumkitCloneProcessor proc;
        proc.setPlayConfigDetails (0, 2, 44100.0, 256);
        proc.prepareToPlay (44100.0, 256);
        proc.setKit (KitAnalyzer::analyse (loop.buffer, loop.sr, settings, noProgress));
        auto kit = proc.getKit();
        const auto& orig = kit->pads[0].original;
        const int n = orig.getNumSamples();
        CHECK (n > 0 && kit->pads[0].audio.getNumSamples() == n, "analysis should keep the original");

        SampleEdit e;
        e.start = 0.1f; e.end = 0.6f; e.reverse = true; e.fadeOut = 0.002f;
        proc.applyPadEdit (0, e);
        auto edited = proc.getKit();
        CHECK (edited != kit, "an edit should swap in a new kit");
        const auto& pad = edited->pads[0];
        const int s0 = (int) std::lround (0.1f * n), s1 = (int) std::lround (0.6f * n);
        CHECK (pad.audio.getNumSamples() == s1 - s0, "trimmed length wrong: " << pad.audio.getNumSamples() << " vs " << s1 - s0);
        bool reversedOk = true;
        for (int i = 0; i < pad.audio.getNumSamples() / 2; ++i)
            reversedOk &= pad.audio.getSample (0, i) == orig.getSample (0, s1 - 1 - i);
        CHECK (reversedOk, "reverse should play the trimmed region backwards");
        CHECK (pad.audio.getSample (0, pad.audio.getNumSamples() - 1) == 0.0f, "fade out should end at silence");
        CHECK (kit->pads[0].audio.getNumSamples() == n, "the old kit must stay untouched (audio thread may still use it)");
        CHECK (edited->pads[1].audio.getNumSamples() == kit->pads[1].audio.getNumSamples(), "other pads unchanged");

        SampleEdit fi;
        fi.fadeIn = 0.01f;
        proc.applyPadEdit (1, fi);
        const auto& p1 = proc.getKit()->pads[1];
        CHECK (p1.audio.getSample (0, 0) == 0.0f && std::abs (p1.audio.getSample (0, 1000) - p1.original.getSample (0, 1000)) < 1.0e-6f, "fade-in shape wrong");

        juce::MemoryBlock state;
        proc.getStateInformation (state);
        DrumkitCloneProcessor other;
        other.setStateInformation (state.getData(), (int) state.getSize());
        auto restored = other.getKit();
        CHECK (restored != nullptr && restored->pads[0].edit == e, "edit settings should be saved");
        if (restored != nullptr)
        {
            CHECK (restored->pads[0].original.getNumSamples() == n, "original should be saved, not the edited audio");
            float diff = 0.0f;
            const auto& a = restored->pads[0].audio; const auto& b = proc.getKit()->pads[0].audio;
            CHECK (a.getNumSamples() == b.getNumSamples(), "restored edited length differs");
            for (int i = 0; i < juce::jmin (a.getNumSamples(), b.getNumSamples()); ++i) diff = juce::jmax (diff, std::abs (a.getSample (0, i) - b.getSample (0, i)));
            CHECK (diff < 1.0e-5f, "restored edited audio differs by " << diff);
        }

        proc.applyPadEdit (0, SampleEdit {});
        CHECK (proc.getKit()->pads[0].audio.getNumSamples() == n, "reset should bring the full sample back");

        // replace a pad with a file, and add one onto the next empty pad
        Synth clap (0.5);
        clap.add (2205, 4000, [&] (int i) { return (clap.rng.nextFloat() * 2.0f - 1.0f) * std::exp (-(float) i / 600.0f); }, 0.3f);
        auto wavFile = juce::File::createTempFile (".wav").getSiblingFile ("My Clap.wav");
        {
            juce::WavAudioFormat wav;
            std::unique_ptr<juce::AudioFormatWriter> w (wav.createWriterFor (new juce::FileOutputStream (wavFile), clap.sr, 2, 24, {}, 0));
            w->writeFromAudioSampleBuffer (clap.buffer, 0, clap.buffer.getNumSamples());
        }
        const int padsBefore = (int) proc.getKit()->pads.size();
        const int hitsBefore = proc.getKit()->pads[1].hitCount;
        juce::String error;
        CHECK (proc.replacePadSample (1, wavFile, error), "replace failed: " << error);
        auto replaced = proc.getKit();
        CHECK (replaced->pads[1].name == "My Clap" && (int) replaced->pads.size() == padsBefore, "replace should rename the pad and keep the pad count");
        CHECK (replaced->pads[1].hitCount == hitsBefore, "replace should keep the pad's hits/MIDI");
        CHECK (replaced->pads[1].audio.getNumSamples() < 3000 + 2205, "leading silence should be trimmed, got " << replaced->pads[1].audio.getNumSamples());
        CHECK (std::abs (replaced->pads[1].audio.getMagnitude (0, replaced->pads[1].audio.getNumSamples()) - 0.89f) < 0.01f, "replaced sample should be normalised");
        CHECK (proc.replacePadSample (12, wavFile, error) && (int) proc.getKit()->pads.size() == padsBefore + 1, "drop on an empty pad should add a pad");

        DrumkitCloneProcessor empty;
        CHECK (empty.replacePadSample (0, wavFile, error) && empty.getKit() != nullptr && empty.getKit()->pads.size() == 1, "a kit can be built from one-shots alone");
        wavFile.deleteFile();
    }

    auto mixFile = juce::File::getSpecialLocation (juce::File::tempDirectory).getChildFile ("dkc-test-mix.wav");
    std::cout << "9. AI drum isolation\n";
    {
        juce::String error;
        auto net = DrumSeparator::loadModel (error);
        mixFile.deleteFile();
        CHECK (net != nullptr, "model failed to load: " << error);

        // the network against TensorFlow's output for the same input (local check, needs the reference files)
        const auto refDir = juce::SystemStats::getEnvironmentVariable ("DKC_REF_DIR", {});
        if (net != nullptr && refDir.isNotEmpty())
        {
            juce::MemoryBlock inData, outData;
            juce::File (refDir).getChildFile ("ref-in.f32").loadFileAsData (inData);
            juce::File (refDir).getChildFile ("ref-out.f32").loadFileAsData (outData);
            const int T = 512, F = 1024;
            std::vector<float> mask ((size_t) T * F * 2);
            const auto t0 = juce::Time::getMillisecondCounterHiRes();
            DrumSeparator::runNet (*net, (const float*) inData.getData(), T, F, mask.data());
            const auto ms = juce::Time::getMillisecondCounterHiRes() - t0;
            const float* ref = (const float*) outData.getData();
            double maxDiff = 0.0, meanDiff = 0.0;
            for (size_t i = 0; i < mask.size(); ++i)
            {
                const double d = std::abs (mask[i] - ref[i]);
                maxDiff = juce::jmax (maxDiff, d);
                meanDiff += d;
            }
            meanDiff /= (double) mask.size();
            std::cout << "  vs TensorFlow: max diff " << maxDiff << ", mean diff " << meanDiff << " (" << juce::String (ms / 1000.0, 2) << " s per 512x1024 block)\n";
            CHECK (maxDiff < 0.05 && meanDiff < 1.0e-3, "network output differs from TensorFlow");   // float16 weights
        }

        // STFT path: an all-ones mask gives the input back
        {
            Synth s (3.0);
            for (double t = 0.1; t < 2.9; t += 0.25) s.snare (t);
            juce::AudioBuffer<float> out;
            DrumSeparator::processStft (s.buffer, out, [] (const float*, int T, int F, float* m) { std::fill (m, m + (size_t) T * F * 2, 1.0f); },
                                        [] (float) { return true; });
            float maxErr = 0.0f;
            for (int i = 0; i < s.buffer.getNumSamples(); ++i)
                maxErr = juce::jmax (maxErr, std::abs (out.getSample (0, i) - s.buffer.getSample (0, i)));
            std::cout << "  STFT round trip error: " << maxErr << "\n";
            CHECK (maxErr < 1.0e-4f, "STFT/ISTFT round trip is not transparent");
        }

        // separation quality on a synthetic mix: drums + bass + chords
        if (net != nullptr)
        {
            auto drumsOnly = makeLoop (4, false);
            Synth music (drumsOnly.buffer.getNumSamples() / drumsOnly.sr);
            for (int bar = 0; bar < 4; ++bar)
            {
                static const double roots[] = { 110.0, 87.3, 130.8, 98.0 };
                music.bass (bar * 2.0 + 0.02, 1.95, roots[bar] / 2.0, 0.25f);
                for (double interval : { 1.0, 1.26, 1.5, 2.0 })     // a sustained chord, saw-ish
                {
                    const double f = roots[bar] * 2.0 * interval;
                    music.add ((int) ((bar * 2.0) * music.sr), (int) (2.0 * music.sr), [f, &music] (int i)
                    {
                        const double ph = std::fmod (f * i / music.sr, 1.0);
                        const double env = juce::jmin (1.0, i / (0.05 * music.sr)) * juce::jmin (1.0, (2.0 * music.sr - i) / (0.05 * music.sr));
                        return (float) ((2.0 * ph - 1.0) * env);
                    }, 0.06f);
                }
            }
            juce::AudioBuffer<float> mix (drumsOnly.buffer);
            for (int ch = 0; ch < 2; ++ch) mix.addFrom (ch, 0, music.buffer, ch, 0, mix.getNumSamples());

            auto sdr = [&] (const juce::AudioBuffer<float>& est)
            {
                double sig = 0.0, err = 0.0;
                for (int i = 0; i < mix.getNumSamples(); ++i)
                {
                    const double d = drumsOnly.buffer.getSample (0, i);
                    sig += d * d;
                    err += (d - est.getSample (0, i)) * (d - est.getSample (0, i));
                }
                return 10.0 * std::log10 (sig / juce::jmax (1.0e-12, err));
            };
            std::cout << "  (mix as the estimate: " << juce::String (sdr (mix), 2) << " dB)\n";

            {
                juce::WavAudioFormat wav;
                std::unique_ptr<juce::AudioFormatWriter> w (wav.createWriterFor (new juce::FileOutputStream (mixFile), drumsOnly.sr, 2, 24, {}, 0));
                w->writeFromAudioSampleBuffer (mix, 0, mix.getNumSamples());
            }
            juce::AudioBuffer<float> stem;
            const auto t0 = juce::Time::getMillisecondCounterHiRes();
            CHECK (DrumSeparator::separate (mix, drumsOnly.sr, stem, [] (float) { return true; }, error), "separate failed: " << error);
            std::cout << "  separate(): " << juce::String (mix.getNumSamples() / drumsOnly.sr, 1) << " s of audio in "
                      << juce::String ((juce::Time::getMillisecondCounterHiRes() - t0) / 1000.0, 2) << " s, SDR " << juce::String (sdr (stem), 2) << " dB\n";
            CHECK (sdr (stem) > sdr (mix) + 3.0, "isolation should clearly improve on the mix");
        }

        // resampler: an impulse stays where it was through 48k -> 44.1k -> 48k
        {
            juce::AudioBuffer<float> imp (1, 48000);
            imp.clear();
            imp.setSample (0, 12000, 1.0f);
            auto there = DrumSeparator::resample (imp, 48000.0, 44100.0);
            auto back = DrumSeparator::resample (there, 44100.0, 48000.0);
            int peakAt = 0;
            for (int i = 0; i < back.getNumSamples(); ++i)
                if (std::abs (back.getSample (0, i)) > std::abs (back.getSample (0, peakAt))) peakAt = i;
            CHECK (std::abs (peakAt - 12000) <= 1 && there.getNumSamples() == 44100, "resampler shifts or changes length (peak at " << peakAt << ")");
        }
    }

    std::cout << "10. AI isolation in the analysis\n";
    if (mixFile.existsAsFile())
    {
        auto run = [&] (int mode)
        {
            AnalysisSettings st;
            st.aiIsolation = mode;
            juce::String err;
            auto kit = KitAnalyzer::analyseFile (mixFile, st, noProgress, err);
            if (kit != nullptr) describe (*kit);
            return kit;
        };
        std::cout << "  full mix, AI off:\n";
        auto plain = run (AnalysisSettings::aiOff);
        std::cout << "  full mix, AI auto:\n";
        auto isolated = run (AnalysisSettings::aiAuto);
        CHECK (isolated != nullptr && isolated->isolation == Isolation::isolated && isolated->drumStem != nullptr, "auto should isolate a full mix");
        if (isolated != nullptr && plain != nullptr)
        {
            CHECK (std::abs (isolated->totalHits - 32) <= 2, "isolated mix should give ~32 hits, got " << isolated->totalHits);
            CHECK (hitsOfType (*isolated, Kick) >= 7 && hitsOfType (*isolated, Snare) + hitsOfType (*isolated, Clap) >= 7, "kick/snare should be found in the isolated drums");
            std::cout << "  hits found: " << plain->totalHits << " without AI, " << isolated->totalHits << " with (32 drum hits in the mix)\n";
        }

        // a drum-only loop: Auto leaves it alone
        auto loopFile = mixFile.getSiblingFile ("dkc-test-loop.wav");
        {
            auto loop = makeLoop (4, false);
            juce::WavAudioFormat wav;
            std::unique_ptr<juce::AudioFormatWriter> w (wav.createWriterFor (new juce::FileOutputStream (loopFile), loop.sr, 2, 24, {}, 0));
            w->writeFromAudioSampleBuffer (loop.buffer, 0, loop.buffer.getNumSamples());
        }
        AnalysisSettings st;
        juce::String err;
        auto loopKit = KitAnalyzer::analyseFile (loopFile, st, noProgress, err);
        CHECK (loopKit != nullptr && loopKit->isolation == Isolation::drumsOnly && loopKit->totalHits == 32, "auto should skip isolation on a drum loop");
        loopFile.deleteFile();
        mixFile.deleteFile();
    }

    std::cout << "11. pitch shift and time stretch\n";
    {
        const double sr = 44100.0;
        juce::AudioBuffer<float> sine (1, 44100);
        for (int i = 0; i < sine.getNumSamples(); ++i)
            sine.setSample (0, i, 0.5f * (float) std::sin (juce::MathConstants<double>::twoPi * 440.0 * i / sr));
        auto freqOf = [sr] (const juce::AudioBuffer<float>& b)
        {
            // zero crossings over the middle half
            const int a = b.getNumSamples() / 4, e = 3 * b.getNumSamples() / 4;
            int first = -1, last = -1, count = 0;
            for (int i = a; i < e - 1; ++i)
                if (b.getSample (0, i) <= 0.0f && b.getSample (0, i + 1) > 0.0f)
                {
                    if (first < 0) first = i;
                    last = i;
                    ++count;
                }
            return count > 1 ? (count - 1) * sr / (last - first) : 0.0;
        };

        auto up = TimeStretch::process (sine, sr, 1.0f, 7.0f, false);
        std::cout << "  +7 st: " << juce::String (freqOf (up), 1) << " Hz (expect 659.3), length " << up.getNumSamples() << "\n";
        CHECK (std::abs (freqOf (up) - 659.26) < 4.0 && up.getNumSamples() == 44100, "pitch shift wrong");
        auto down = TimeStretch::process (sine, sr, 1.0f, -12.0f, false);
        CHECK (std::abs (freqOf (down) - 220.0) < 2.0 && down.getNumSamples() == 44100, "octave down wrong: " << freqOf (down));
        auto longer = TimeStretch::process (sine, sr, 2.0f, 0.0f, false);
        std::cout << "  stretch x2: " << juce::String (freqOf (longer), 1) << " Hz, length " << longer.getNumSamples() << "\n";
        CHECK (std::abs (freqOf (longer) - 440.0) < 3.0 && longer.getNumSamples() == 88200, "stretch should keep pitch and double the length");
        auto both = TimeStretch::process (sine, sr, 0.5f, 12.0f, false);
        CHECK (std::abs (freqOf (both) - 880.0) < 6.0 && both.getNumSamples() == 22050, "stretch + pitch together wrong: " << freqOf (both));
        // level should stay about the same
        CHECK (std::abs (longer.getRMSLevel (0, 11025, 66150) / sine.getRMSLevel (0, 11025, 22050) - 1.0f) < 0.1f, "stretch changes the level");

        // the attack of a drum hit is kept as it was
        Synth k (0.6);
        k.kick (0.0);
        auto stretched = TimeStretch::process (k.buffer, sr, 1.8f, 0.0f, true);
        bool attackKept = true;
        for (int i = 0; i < (int) (0.006 * sr); ++i)
            attackKept &= stretched.getSample (0, i) == k.buffer.getSample (0, i);
        CHECK (attackKept, "attack should be untouched by the stretch");
        CHECK (std::abs (stretched.getNumSamples() - (int) (k.buffer.getNumSamples() * 1.8)) <= 1, "stretched kick length wrong");

        // through the pad edit + project state
        auto loop = makeLoop (2, false);
        DrumkitCloneProcessor proc;
        proc.setKit (KitAnalyzer::analyse (loop.buffer, loop.sr, settings, noProgress));
        const int before = proc.getKit()->pads[0].audio.getNumSamples();
        SampleEdit e;
        e.pitch = -5.0f;
        e.stretch = 1.5f;
        proc.applyPadEdit (0, e);
        CHECK (std::abs (proc.getKit()->pads[0].audio.getNumSamples() - (int) std::lround (before * 1.5)) <= 1, "pad stretch length wrong");
        juce::MemoryBlock state;
        proc.getStateInformation (state);
        DrumkitCloneProcessor other;
        other.setStateInformation (state.getData(), (int) state.getSize());
        CHECK (other.getKit() != nullptr && other.getKit()->pads[0].edit == e
               && other.getKit()->pads[0].audio.getNumSamples() == proc.getKit()->pads[0].audio.getNumSamples(), "pitch/stretch should be saved");
    }

    std::cout << "12. groove: found groove, rolling, swing, rolls, playback, MIDI\n";
    {
        auto loop = makeLoop (4, false);
        auto kit = KitAnalyzer::analyse (loop.buffer, loop.sr, settings, noProgress);
        auto padOfType = [&] (int type) { for (int i = 0; i < (int) kit->pads.size(); ++i) if (kit->pads[(size_t) i].type == type) return i; return -1; };
        const int kick = padOfType (Kick), snare = padOfType (Snare), hat = padOfType (Hat);

        auto found = GrooveMaker::fromKit (*kit, kit->bpm, 16);
        auto stepsOf = [] (const Groove& g, int pad) { std::vector<int> v; for (int s = 0; s < g.length; ++s) if (g.isOn (pad, s)) v.push_back (s); return v; };
        CHECK (stepsOf (found, kick) == std::vector<int> ({ 0, 10 }), "kick steps wrong");
        CHECK (stepsOf (found, snare) == std::vector<int> ({ 4, 12 }), "snare steps wrong");
        CHECK (stepsOf (found, hat) == std::vector<int> ({ 2, 6, 8, 14 }), "hat steps wrong");
        CHECK (Groove::fromString (found.toString()) == found, "groove text round trip");

        // rolling
        CHECK (GrooveMaker::roll (*kit, found, 0.0f, 0.0f, 1) == found, "variation 0 keeps the groove");
        int differing = 0, withRolls = 0;
        for (int seed = 1; seed <= 20; ++seed)
        {
            auto g = GrooveMaker::roll (*kit, found, 0.8f, 1.0f, seed);
            CHECK (g.isOn (kick, 0) && g.isOn (snare, 4) && g.isOn (snare, 12), "the backbone (kick on 1, snare on 2 and 4) stays");
            differing += (g == found) ? 0 : 1;
            bool rolled = false;
            for (int pad = 0; pad < (int) kit->pads.size(); ++pad)
                for (int st = 0; st < 16; ++st)
                    rolled |= g.isOn (pad, st) && g.repeats (pad, st) > 1;
            withRolls += rolled ? 1 : 0;
        }
        CHECK (differing == 20 && withRolls >= 15, "rolls should give new grooves with drum rolls (" << differing << ", " << withRolls << ")");
        CHECK (! (GrooveMaker::roll (*kit, found, 0.8f, 0.5f, 7) == GrooveMaker::roll (*kit, found, 0.8f, 0.5f, 8)), "different seeds, different grooves");

        // swing and roll timing
        Groove t;
        t.velocity[0][1] = 100; t.roll[0][1] = 1;      // an odd 16th
        t.velocity[0][4] = 100; t.roll[0][4] = 3;      // a triplet roll on beat 2
        std::vector<double> times;
        t.forEachHit (0.75f, [&] (const Groove::Hit& h) { times.push_back (h.ppq); });
        std::sort (times.begin(), times.end());
        CHECK (times.size() == 4 && std::abs (times[0] - 0.375) < 1e-9 && std::abs (times[1] - 1.0) < 1e-9
               && std::abs (times[2] - 1.0 - 0.375 / 3) < 1e-9, "swing/roll timing wrong");   // an on-beat step lasts 0.375 under 75 % swing

        // swing in the loop MIDI export (quantised)
        MidiOptions mo;
        mo.bpm = kit->bpm; mo.quantize = 4; mo.swing = 0.6f;
        Groove odd;
        odd.velocity[(size_t) hat][3] = 90; odd.roll[(size_t) hat][3] = 1;
        auto seq = GrooveMaker::padSequence (*kit, odd, hat, mo);
        CHECK (seq.getNumEvents() == 2 && (int) seq.getEventPointer (0)->message.getTimeStamp() == 720 + 48, "groove MIDI swing tick wrong");

        // playback through the processor, driven by a fake DAW transport
        struct FakeHost : juce::AudioPlayHead
        {
            double ppq = 0.0, bpm = 120.0; bool playing = true;
            juce::Optional<PositionInfo> getPosition() const override
            {
                PositionInfo p; p.setPpqPosition (ppq); p.setBpm (bpm); p.setIsPlaying (playing); return p;
            }
        } host;
        DrumkitCloneProcessor proc;
        proc.setPlayConfigDetails (0, 2, 48000.0, 512);
        proc.prepareToPlay (48000.0, 512);
        proc.setKit (kit);
        Groove one;
        one.velocity[(size_t) kick][0] = 120; one.roll[(size_t) kick][0] = 1;
        proc.setGroove (one);
        proc.setPlayHead (&host);
        auto firstSound = [&] (double startPpq, int blocks)
        {
            proc.prepareToPlay (48000.0, 512);      // silence anything still ringing
            host.ppq = startPpq;
            juce::AudioBuffer<float> out (2, 512);
            for (int b = 0; b < blocks; ++b)
            {
                juce::MidiBuffer none;
                proc.processBlock (out, none);
                for (int i = 0; i < 512; ++i)
                    if (std::abs (out.getSample (0, i)) > 1.0e-4f) return b * 512 + i;
                host.ppq += 512 * host.bpm / 60.0 / 48000.0;
            }
            return -1;
        };
        // how long after its trigger a pad's sample becomes audible (the 2 ms lead-in fades from silence)
        auto latencyOf = [&] (int pad)
        {
            proc.prepareToPlay (48000.0, 512);
            const bool sync = proc.grooveSync.load();
            proc.grooveSync.store (false);
            juce::AudioBuffer<float> out (2, 512);
            juce::MidiBuffer m;
            m.addEvent (juce::MidiMessage::noteOn (10, DrumkitCloneProcessor::firstNote + pad, (juce::uint8) 120), 0);
            proc.processBlock (out, m);
            proc.grooveSync.store (sync);
            for (int i = 0; i < 512; ++i)
                if (std::abs (out.getSample (0, i)) > 1.0e-4f) return i;
            return -1;
        };
        CHECK (firstSound (3.75, 40) == -1, "groove must not play when sync is off");
        proc.grooveSync.store (true);
        // from 3.75 quarter notes the next bar starts 0.25 ppq later = 6000 samples at 120 bpm / 48 kHz
        const int at = firstSound (3.75, 40);
        const int kickLatency = latencyOf (kick);
        std::cout << "  synced to the DAW: kick at sample " << at - kickLatency << " (expected 6000)\n";
        CHECK (std::abs (at - kickLatency - 6000) <= 1, "groove not locked to the host's bars");
        host.playing = false;
        CHECK (firstSound (0.0, 40) == -1, "groove stops when the DAW stops");

        // preview with swing: a hat on step 1 at 75 % swing sits at 0.375 ppq = 9000 samples
        Groove sw;
        sw.velocity[(size_t) hat][1] = 120; sw.roll[(size_t) hat][1] = 1;
        proc.setGroove (sw);
        proc.apvts.getParameter ("swing")->setValueNotifyingHost (1.0f);    // 75 %
        proc.setPlayHead (nullptr);
        proc.grooveBpm.store (120.0);
        proc.setGroovePreview (true);
        const int hatLatency = latencyOf (hat);
        proc.setGroovePreview (false);
        proc.setGroovePreview (true);       // restart from the top
        const int swungAt = firstSound (0.0, 40) - hatLatency;
        std::cout << "  preview, 75 % swing: hat at sample " << swungAt << " (expected 9000)\n";
        CHECK (std::abs (swungAt - 9000) <= 1, "swing not applied in playback");
        proc.setGroovePreview (false);

        // state
        proc.grooveVariation.store (0.25f);
        juce::MemoryBlock state;
        proc.getStateInformation (state);
        DrumkitCloneProcessor other;
        other.setStateInformation (state.getData(), (int) state.getSize());
        CHECK (other.getGroove() == sw && other.grooveSync.load() && std::abs (other.getSwing() - 0.75f) < 1e-4f
               && std::abs (other.grooveVariation.load() - 0.25f) < 1e-6f, "groove settings should be saved");

        // every note of a groove with rolls on the last step stays inside the loop
        for (int seed = 1; seed <= 30; ++seed)
        {
            auto g = GrooveMaker::roll (*kit, found, 0.8f, 1.0f, seed);
            for (int pad = 0; pad < (int) kit->pads.size(); ++pad)
            {
                auto sq = GrooveMaker::padSequence (*kit, g, pad, mo);
                for (auto* ev : sq)
                    CHECK (ev->message.getTimeStamp() < 16 * 240, "a note runs past the end of the loop (seed " << seed << ")");
            }
        }

        // roll + drag MIDI through the processor
        proc.setGroove (found);
        proc.rollNewGroove();
        auto files = proc.writeGrooveMidiForDrag();
        CHECK (files.size() >= 3, "groove MIDI should have a file per drum used, got " << files.size());
        for (auto& f : files)
        {
            juce::FileInputStream in ((juce::File (f)));
            juce::MidiFile mf;
            CHECK (mf.readFrom (in) && mf.getLastTimestamp() <= 16 * 240, "groove MIDI should be one bar long");
        }
    }

    std::cout << (failures == 0 ? "ALL PASSED" : "FAILED") << " (" << failures << " failures)\n";
    return failures == 0 ? 0 : 1;
}
