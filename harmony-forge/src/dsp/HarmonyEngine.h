// HarmonyForge — the complete signal chain (SDK-independent, real-time safe).
//
//  input ─┬─ dry delay (= latency) ─ HPF ─ dry gain ─────────────────────────┐
//         └─ mono source ─ pitch tracker ─ key detector                       ├─ mix ─ trim ─ bypass ─ out
//                       └─ pitch marks ─ 4 × (PSOLA voice ─ delay ─ gain/pan) ┘
//                                         wet bus: low/high cut ─ de-ess ─ width ─ reverb
//
// All memory is allocated in prepare(). process() never allocates, locks or does I/O.
#pragma once

#include "../analysis/KeyDetector.h"
#include "../analysis/PitchTracker.h"
#include "../common/Params.h"
#include "DspCommon.h"
#include "MusicTheory.h"
#include "Psola.h"
#include "WetBus.h"

#include <array>
#include <atomic>
#include <cstring>

namespace hf {

struct DisplayPoint
{
    float lead = 0.0f;                    // MIDI pitch of the lead, 0 = unvoiced
    std::array<float, kNumVoices> voice {}; // MIDI pitch of each sounding voice, 0 = silent
};

// Snapshot sent to the GUI (trivially copyable, fixed size).
struct DisplayData
{
    static constexpr int kMaxPoints = 48;
    uint32_t numPoints = 0;
    float pointIntervalSec = 0.005f;
    DisplayPoint points[kMaxPoints];
    float dryPeak = 0, dryRms = 0;
    float wetPeak = 0, wetRms = 0;
    float outPeakL = 0, outPeakR = 0;
    float voicePeak[kNumVoices] {};
    float leadMidi = 0;
    float leadConf = 0;
    int32_t voiced = 0;
    int32_t detectedRoot = -1;   // -1 = nothing detected yet
    int32_t detectedMinor = 0;
    float keyConfidence = 0;
    int32_t effectiveRoot = 0;   // key in use for diatonic intervals
    int32_t effectiveScale = 0;
    float deEssGr = 0;
    float cpuLoad = 0;           // filled in by the processor
    int32_t latencySamples = 0;
    float sampleRate = 48000;
    int32_t quality = 1;
};

class HarmonyEngine
{
public:
    static constexpr int kCtrl = 16; // control-rate interval in samples

    HarmonyEngine () = default;

    // ---- setup ------------------------------------------------------------------------
    void prepare (double sampleRate, int /*maxBlock*/)
    {
        sr = sampleRate;
        tracker.prepare (sr, 64.0);
        analysis.prepare (sr);
        for (auto& v : voices)
        {
            v.psola.prepare (sr);
            v.delay.prepare (int (sr * 0.1) + 8);
        }
        for (auto& d : dryDelay)
            d.prepare (int (sr * 0.2) + 8);
        for (auto& f : dryHpf)
            f.setup (sr, Svf::Type::HighPass);
        for (auto& f : wetHpf)
            f.setup (sr, Svf::Type::HighPass);
        for (auto& f : wetLpf)
            f.setup (sr, Svf::Type::LowPass);
        deEsser.prepare (sr);
        reverb.prepare (sr);
        for (auto& m : voiceMeter)
            m.setup (sr);
        dryMeter.setup (sr);
        wetMeter.setup (sr);
        outMeterL.setup (sr);
        outMeterR.setup (sr);
        prepared = true;
        applyQuality (Quality (int (params.get (kQuality))));
        reset ();
    }

    void reset ()
    {
        tracker.reset ();
        analysis.reset ();
        keyDet.reset ();
        for (auto& d : dryDelay)
            d.reset ();
        for (auto& f : dryHpf)
            f.reset ();
        for (auto& f : wetHpf)
            f.reset ();
        for (auto& f : wetLpf)
            f.reset ();
        deEsser.reset ();
        reverb.reset ();
        held.clear ();
        n = 0;
        ctrlCount = 0;
        prevVoiced = false;
        voicedCtrl = false;
        noteIndex = 0;
        leadSlow = leadRaw = 60.0;
        scaleTrk.reset ();
        chromTrk = 60;
        inputPhaseLeft = 0.0f;
        midEnv = sideEnv = 0.0f;
        for (int i = 0; i < kNumVoices; ++i)
            resetVoice (i);
        dryMeter.reset ();
        wetMeter.reset ();
        outMeterL.reset ();
        outMeterR.reset ();
        display = DisplayData {};
        pointAcc = 0;
        fade = 1.0f;
        fadeState = FadeState::Idle;
        snapSmoothers ();
    }

    void setSeed (uint32_t s) { seed = s; }
    uint32_t getSeed () const { return seed; }

    // ---- parameters (plain values) ------------------------------------------------------
    void setParam (uint32_t id, double plain)
    {
        params.set (id, plain);
        if (id == kQuality && prepared)
        {
            Quality q = Quality (int (params.get (kQuality)));
            if (q != activeQuality)
            {
                pendingQuality = q;
                fadeState = FadeState::Out;
            }
        }
    }
    void setAll (const ParamSnapshot& s)
    {
        for (const auto& d : paramTable ())
            setParam (d.id, s.get (d.id));
    }
    const ParamSnapshot& getParams () const { return params; }

    // Latency for the quality mode currently stored in the parameters.
    int latencySamples () const { return latencyFor (Quality (int (params.get (kQuality))), sr); }
    int activeLatency () const { return D; }

    // Switch quality immediately (used when the host (re)activates the processor).
    void applyQuality (Quality q)
    {
        activeQuality = q;
        pendingQuality = q;
        QualityConfig c = qualityConfig (q);
        TrackerConfig tc;
        tc.minF0 = c.minF0;
        tc.windowMs = c.windowMs;
        tracker.configure (tc);
        analysis.setRange (c.minF0);
        D = latencyFor (q, sr);
        LhMax = int (c.lhMaxMs * 0.001 * sr);
        for (auto& v : voices)
            v.psola.configure (D, LhMax, c.cubic);
    }

    // ---- MIDI / transport ----------------------------------------------------------------
    void noteOn (int channel, int note, int velocity)
    {
        if (acceptsChannel (channel))
            held.noteOn (note, velocity);
    }
    void noteOff (int channel, int note)
    {
        if (acceptsChannel (channel))
            held.noteOff (note);
    }
    void allNotesOff () { held.clear (); }
    // Called when the host transport starts so humanisation repeats identically per render.
    void transportStarted ()
    {
        noteIndex = 0;
        for (int i = 0; i < kNumVoices; ++i)
            voices[size_t (i)].rng.reseed (hashCombine (seed, uint32_t (i)));
    }

    // ---- processing -------------------------------------------------------------------
    template <typename Sample>
    void process (const Sample* const* in, int numIn, Sample* const* out, int numOut, int numSamples)
    {
        for (int i = 0; i < numSamples; ++i)
        {
            float l = numIn > 0 && in[0] ? float (in[0][i]) : 0.0f;
            float r = numIn > 1 && in[1] ? float (in[1][i]) : l;
            float oL, oR;
            tick (l, r, numIn > 1, oL, oR);
            if (numOut == 1)
                out[0][i] = Sample (0.5f * (oL + oR));
            else if (numOut >= 2)
            {
                out[0][i] = Sample (oL);
                out[1][i] = Sample (oR);
                for (int c = 2; c < numOut; ++c)
                    out[c][i] = Sample (0);
            }
        }
    }

    // Copies the pending display data (points since the last call) and clears the points.
    void takeDisplay (DisplayData& d)
    {
        display.dryPeak = dryMeter.peak;
        display.dryRms = dryMeter.rms ();
        display.wetPeak = wetMeter.peak;
        display.wetRms = wetMeter.rms ();
        display.outPeakL = outMeterL.peak;
        display.outPeakR = outMeterR.peak;
        for (int v = 0; v < kNumVoices; ++v)
            display.voicePeak[v] = voiceMeter[size_t (v)].peak;
        const KeyResult& k = keyDet.current ();
        display.detectedRoot = k.valid ? k.root : -1;
        display.detectedMinor = k.minor ? 1 : 0;
        display.keyConfidence = k.confidence;
        display.effectiveRoot = effRoot;
        display.effectiveScale = effScale;
        display.deEssGr = deEsser.gainReductionDb ();
        display.latencySamples = D;
        display.sampleRate = float (sr);
        display.quality = int (activeQuality);
        display.pointIntervalSec = float (pointInterval () / sr);
        d = display;
        display.numPoints = 0;
    }

    // test / introspection helpers
    const PitchTracker& pitchTracker () const { return tracker; }
    const KeyDetector& keyDetector () const { return keyDet; }
    float voiceSemitones (int v) const { return voices[size_t (v)].semisNow; }
    float voiceGain (int v) const { return voices[size_t (v)].gain.value (); }
    int effectiveRootNow () const { return effRoot; }
    int effectiveScaleNow () const { return effScale; }
    int64_t samplesProcessed () const { return n; }

private:
    enum class FadeState { Idle, Out, In };

    struct Voice
    {
        PsolaVoice psola;
        DelayLine delay;
        Smoother gain, panL, panR, delayMs, semis, formant, levelVar;
        Rng rng;
        float vibPhase = 0.0f, vibEnv = 0.0f, ensPhase = 0.0f;
        float driftTarget = 0.0f, drift = 0.0f, driftTimer = 0.0f;
        float jitterTarget = 0.0f, jitter = 0.0f;
        float formantVar = 0.0f;
        float voicedMix = 0.0f;
        float semisNow = 0.0f;
        bool hasTarget = false;
        bool running = false;
        float ratio = 1.0f, fmt = 1.0f;
        float glideMs = -1.0f;
    };

    bool acceptsChannel (int ch) const
    {
        int sel = int (params.get (kMidiChannel)); // 0 = omni, 1..16
        return sel == 0 || sel == ch + 1;
    }

    int pointInterval () const { return std::max (16, int (sr * 0.005)); }

    void resetVoice (int i)
    {
        Voice& v = voices[size_t (i)];
        v.psola.reset (n);
        v.delay.reset ();
        v.rng.reseed (hashCombine (seed, uint32_t (i)));
        v.vibPhase = 0.25f * float (i);
        v.ensPhase = 0.37f * float (i);
        v.vibEnv = 0.0f;
        v.drift = v.driftTarget = v.driftTimer = 0.0f;
        v.jitter = v.jitterTarget = 0.0f;
        v.formantVar = 0.0f;
        v.voicedMix = 0.0f;
        v.hasTarget = false;
        v.running = false;
        voiceMeter[size_t (i)].reset ();
    }

    void snapSmoothers ()
    {
        const double ctrlRate = sr / kCtrl;
        gDry.setup (sr, 20.0);
        gWet.setup (sr, 20.0);
        gMaster.setup (sr, 20.0);
        gBypass.setup (sr, 15.0);
        widthSm.setup (sr, 30.0);
        revAmtSm.setup (sr, 30.0);
        dryHpfSm.setup (ctrlRate, 40.0);
        wetLcSm.setup (ctrlRate, 40.0);
        wetHcSm.setup (ctrlRate, 40.0);
        deEssFreqSm.setup (ctrlRate, 40.0);
        computeTargets ();
        gDry.snap (gDry.getTarget ());
        gWet.snap (gWet.getTarget ());
        gMaster.snap (gMaster.getTarget ());
        gBypass.snap (gBypass.getTarget ());
        widthSm.snap (widthSm.getTarget ());
        revAmtSm.snap (revAmtSm.getTarget ());
        dryHpfSm.snap (dryHpfSm.getTarget ());
        wetLcSm.snap (wetLcSm.getTarget ());
        wetHcSm.snap (wetHcSm.getTarget ());
        deEssFreqSm.snap (deEssFreqSm.getTarget ());
        updateFilters (true);
        for (int i = 0; i < kNumVoices; ++i)
        {
            Voice& v = voices[size_t (i)];
            v.gain.setup (sr, 25.0);
            v.panL.setup (sr, 25.0);
            v.panR.setup (sr, 25.0);
            v.delayMs.setup (sr, 60.0);
            v.semis.setup (ctrlRate, 10.0);
            v.glideMs = -1.0f;
            v.formant.setup (ctrlRate, 30.0);
            v.levelVar.setup (ctrlRate, 60.0);
            v.gain.snap (0.0f);
            v.delayMs.snap (float (params.get (voiceParam (i, kVDelay))));
            v.semis.snap (0.0f);
            v.formant.snap (0.0f);
            v.levelVar.snap (0.0f);
        }
    }

    // Global smoother targets from parameters (cheap; called every control tick).
    void computeTargets ()
    {
        float mix = float (params.get (kMix)) * 0.01f;
        float dryMix = std::min (1.0f, 2.0f * (1.0f - mix));
        float wetMix = std::min (1.0f, 2.0f * mix);
        gDry.setTarget (faderGain (float (params.get (kDryLevel))) * dryMix);
        gWet.setTarget (faderGain (float (params.get (kWetLevel))) * wetMix);
        gMaster.setTarget (faderGain (float (params.get (kMasterTrim))));
        gBypass.setTarget (params.get (kBypass) >= 0.5 ? 1.0f : 0.0f);
        widthSm.setTarget (float (params.get (kWidth)) * 0.01f);
        revAmtSm.setTarget (float (params.get (kRevAmount)) * 0.01f);
        dryHpfSm.setTarget (std::log (float (params.get (kDryHpf))));
        wetLcSm.setTarget (std::log (float (params.get (kWetLowCut))));
        wetHcSm.setTarget (std::log (float (params.get (kWetHighCut))));
        deEssFreqSm.setTarget (std::log (float (params.get (kDeEssFreq))));
    }

    void updateFilters (bool force)
    {
        float a = dryHpfSm.advance (1), b = wetLcSm.advance (1), c = wetHcSm.advance (1), d = deEssFreqSm.advance (1);
        if (force || a != lastF[0])
            for (auto& f : dryHpf)
                f.set (std::exp (a), 0.7071);
        if (force || b != lastF[1])
            for (auto& f : wetHpf)
                f.set (std::exp (b), 0.7071);
        if (force || c != lastF[2])
            for (auto& f : wetLpf)
                f.set (std::exp (c), 0.7071);
        if (force || d != lastF[3])
            deEsser.setFrequency (std::exp (d));
        lastF = {a, b, c, d};
        deEsser.setThreshold (float (params.get (kDeEssThresh)));
        reverb.setParams (float (params.get (kRevDecay)), float (params.get (kRevTone)) * 0.01f,
                          float (params.get (kRevPredelay)));
    }

    void control ()
    {
        computeTargets ();
        updateFilters (false);

        // ---- lead pitch at the analysis time that is being synthesised now
        const PitchFrame fr = tracker.at (n - D);
        const bool voiced = fr.voiced && fr.f0 > 0.0f;
        const float smooth = float (params.get (kTrackSmooth)) * 0.01f;
        const double ctrlSec = double (kCtrl) / sr;
        if (voiced)
        {
            leadRaw = hzToMidi (fr.f0);
            if (!prevVoiced)
            {
                leadSlow = leadRaw;
                ++noteIndex;
                onNoteStart ();
            }
            else
            {
                double tc = 0.08 + 0.22 * smooth;
                leadSlow += (leadRaw - leadSlow) * (1.0 - std::exp (-ctrlSec / tc));
            }
        }
        prevVoiced = voiced;
        voicedCtrl = voiced;

        // ---- effective key
        effRoot = int (params.get (kKeyRoot));
        effScale = int (params.get (kScale));
        if (params.get (kAutoKey) >= 0.5)
        {
            const KeyResult& k = keyDet.current ();
            if (k.valid && k.confidence >= 0.12f)
            {
                effRoot = k.root;
                effScale = int (k.minor ? ScaleType::NaturalMinor : ScaleType::Major);
            }
        }
        const Scale scale = scaleFor (ScaleType (effScale));
        const int leadIdx = scaleTrk.update (leadSlow, effRoot, scale);
        // chromatic nearest note with hysteresis (for MIDI chord follow)
        if (std::abs (leadSlow - chromTrk) > 0.7)
            chromTrk = int (std::lround (leadSlow));

        // ---- per-voice targets
        bool anySolo = false;
        for (int i = 0; i < kNumVoices; ++i)
            anySolo |= params.get (voiceParam (i, kVSolo)) >= 0.5 && params.get (voiceParam (i, kVEnable)) >= 0.5;
        const MidiMode midi = MidiMode (int (params.get (kMidiMode)));
        const float velSens = float (params.get (kVelSens)) * 0.01f;
        const bool tight = params.get (kTight) >= 0.5;
        const float humAll = float (params.get (kHumanizeAll)) * 0.01f;
        const float ens = float (params.get (kEnsemble)) * 0.01f;
        const bool preserve = params.get (kFormantPreserve) >= 0.5;
        const bool split = int (params.get (kRouting)) == int (Routing::SplitLR);
        const float glideMs = 4.0f + 50.0f * smooth;
        const double dev = std::clamp (leadRaw - leadSlow, -2.0, 2.0);

        for (int i = 0; i < kNumVoices; ++i)
        {
            Voice& v = voices[size_t (i)];
            auto P = [&] (uint32_t off) { return params.get (voiceParam (i, off)); };
            const bool enabled = P (kVEnable) >= 0.5;
            const bool audible = enabled && P (kVMute) < 0.5 && (!anySolo || P (kVSolo) >= 0.5);

            // interval relative to the lead's (slow) pitch, in semitones
            double rel = 0.0;
            bool has = true;
            float vel = 1.0f;
            const int octave = int (P (kVOctave));
            const double detune = P (kVDetune) * 0.01;
            if (midi == MidiMode::ChordFollow)
            {
                int t = chordFollowTarget (held.pitchClassMask (), chromTrk, i);
                has = t >= 0;
                if (has)
                    rel = double (t - chromTrk);
                vel = held.maxVelocity ();
            }
            else if (midi == MidiMode::FixedNotes)
            {
                int note = held.sorted (i);
                has = note >= 0;
                if (has)
                {
                    rel = double (note) - leadSlow;
                    vel = float (held.vel[size_t (note)]) / 127.0f;
                }
            }
            else
            {
                const IntervalMode mode = IntervalMode (int (P (kVMode)));
                if (mode == IntervalMode::Semitone)
                    rel = P (kVSemis) - 12.0;
                else if (mode == IntervalMode::Diatonic)
                    rel = diatonicOffset (leadIdx, int (P (kVDegree)) - 7, effRoot, scale);
                else
                {
                    const VoiceInterval& vi = chordVoicing (int (params.get (kChordPreset)))[size_t (i)];
                    rel = vi.diatonic ? diatonicOffset (leadIdx, vi.value, effRoot, scale) : double (vi.value);
                    rel += vi.detune * 0.01;
                }
            }
            rel += 12.0 * octave + detune;

            // vibrato (own), fading in over ~350 ms after each note start
            const float vibRate = float (P (kVVibRate));
            const float vibDepth = float (P (kVVibDepth)) * 0.01f;
            v.vibEnv += (1.0f - v.vibEnv) * float (1.0 - std::exp (-ctrlSec / 0.35));
            v.vibPhase += float (vibRate * ctrlSec);
            v.vibPhase -= std::floor (v.vibPhase);
            const double vib = vibDepth * v.vibEnv * std::sin (kTwoPi * v.vibPhase);

            // humanisation
            const float hum = tight ? 0.0f : std::clamp (float (P (kVHumanize)) * 0.01f + humAll, 0.0f, 1.0f);
            v.driftTimer -= float (ctrlSec);
            if (v.driftTimer <= 0.0f)
            {
                v.driftTarget = v.rng.bipolar () * 0.12f * hum; // up to ±12 cents
                v.driftTimer = 0.3f + 0.5f * v.rng.uniform ();
            }
            v.drift += (v.driftTarget - v.drift) * float (1.0 - std::exp (-ctrlSec / 0.18));
            // slew-limited timing jitter (<= ~5 cents of pitch disturbance)
            const float maxStep = 0.003f * kCtrl / float (sr) * 1000.0f; // ms per control tick
            v.jitter += std::clamp (v.jitterTarget * hum - v.jitter, -maxStep, maxStep);

            // ensemble: slow detune LFO, phase-offset per voice
            v.ensPhase += float ((0.31 + 0.07 * i) * ctrlSec);
            v.ensPhase -= std::floor (v.ensPhase);
            const double ensDet = tight ? 0.0 : ens * 0.10 * std::sin (kTwoPi * v.ensPhase);

            const double semisTarget = rel - (1.0 - P (kVVibFollow) * 0.01) * dev;
            if (!v.hasTarget && has)
                v.semis.snap (float (semisTarget));
            if (glideMs != v.glideMs)
            {
                v.semis.setup (sr / kCtrl, glideMs);
                v.glideMs = glideMs;
            }
            v.semis.setTarget (float (semisTarget));
            v.hasTarget = has;
            const float semisNow = v.semis.advance (1) + float (vib + v.drift + ensDet);
            v.semisNow = semisNow;
            v.ratio = float (std::pow (2.0, semisNow / 12.0));

            v.formant.setTarget (float (P (kVFormant)) + v.formantVar * hum);
            float fmt = float (std::pow (2.0, v.formant.advance (1) / 12.0));
            if (!preserve)
                fmt *= v.ratio;
            v.fmt = std::clamp (fmt, 0.25f, 4.0f);

            v.levelVar.setTarget (0.0f);
            float g = audible && has ? faderGain (float (P (kVLevel))) : 0.0f;
            g *= dbToGain (v.levelVar.advance (1));
            if (midi != MidiMode::Off)
                g *= (1.0f - velSens) + velSens * vel;
            v.gain.setTarget (g);
            if (g > 0.0f && !v.running)
            {
                v.running = true;
                v.psola.reset (n);
                v.delay.reset ();
            }

            float pan = float (P (kVPan)) * 0.01f;
            if (split && i < 2)
                pan = i == 0 ? -1.0f : 1.0f;
            const float th = (pan + 1.0f) * float (kPi) * 0.25f;
            v.panL.setTarget (std::cos (th));
            v.panR.setTarget (std::sin (th));
            v.delayMs.setTarget (float (P (kVDelay)));
        }
    }

    void onNoteStart ()
    {
        for (int i = 0; i < kNumVoices; ++i)
        {
            Voice& v = voices[size_t (i)];
            v.rng.reseed (hashCombine (hashCombine (seed, uint32_t (i) * 7919u), uint32_t (noteIndex)));
            v.jitterTarget = v.rng.uniform () * 6.0f; // 0..6 ms late, scaled by humanise amount
            v.formantVar = v.rng.bipolar () * 0.35f;
            v.levelVar.setTarget (0.0f);
            const float hum = std::clamp (float (params.get (voiceParam (i, kVHumanize))) * 0.01f +
                                              float (params.get (kHumanizeAll)) * 0.01f,
                                          0.0f, 1.0f) *
                              (params.get (kTight) >= 0.5 ? 0.0f : 1.0f);
            v.levelVar.snap (v.rng.bipolar () * 1.5f * hum);
            v.vibEnv = 0.0f;
            v.driftTimer = 0.0f;
        }
    }

    void tick (float inL, float inR, bool stereoIn, float& outL, float& outR)
    {
        // ---- analysis source: mid, or one side if the channels cancel
        float src = inL;
        if (stereoIn)
        {
            float mid = 0.5f * (inL + inR);
            midEnv += 0.0005f * (std::abs (mid) - midEnv);
            sideEnv += 0.0005f * (0.5f * (std::abs (inL) + std::abs (inR)) - sideEnv);
            float useLeft = midEnv < 0.3f * sideEnv ? 1.0f : 0.0f;
            inputPhaseLeft += 0.001f * (useLeft - inputPhaseLeft);
            src = mid + inputPhaseLeft * (inL - mid);
        }
        analysis.push (src);
        if (tracker.push (src))
        {
            const PitchFrame& f = tracker.latest ();
            const double frameSec = 0.004;
            if (f.voiced)
                keyDet.addFrame (hzToMidi (f.f0), frameSec * f.conf, frameSec);
            else
                keyDet.addSilence (frameSec);
        }
        if (ctrlCount == 0)
        {
            analysis.extendMarks (tracker);
            control ();
        }
        if (++ctrlCount >= kCtrl)
            ctrlCount = 0;

        // ---- dry path (delayed by the latency so it lines up with the harmonies)
        dryDelay[0].push (inL);
        dryDelay[1].push (inR);
        const float dL = dryDelay[0].readInt (D), dR = dryDelay[1].readInt (D);
        const float hL = dryHpf[0].process (dL), hR = dryHpf[1].process (dR);
        const float gd = gDry.next ();
        float dryOutL = hL * gd, dryOutR = hR * gd;
        dryMeter.push (0.5f * (hL + hR));

        // unvoiced passthrough source for the voices (consonants, breaths)
        const float srcDelayed = analysis.at (n - D);
        const bool voicedNow = voicedCtrl;

        // ---- harmony voices
        float busL = 0.0f, busR = 0.0f;
        for (int i = 0; i < kNumVoices; ++i)
        {
            Voice& v = voices[size_t (i)];
            const float g = v.gain.next ();
            const float pl = v.panL.next (), pr = v.panR.next ();
            const float dms = v.delayMs.next ();
            if (!v.running)
            {
                voiceMeter[size_t (i)].push (0.0f);
                continue;
            }
            float y = v.psola.tick (n, analysis, v.ratio, v.fmt);
            v.voicedMix += ((voicedNow ? 1.0f : 0.0f) - v.voicedMix) * 0.004f;
            y = v.voicedMix * y + (1.0f - v.voicedMix) * 0.7f * srcDelayed;
            v.delay.push (y);
            // jitter is always >= 0 so the voice never needs to run ahead of the latency budget
            float yd = v.delay.read (std::max (0.0f, (dms + v.jitter) * 0.001f * float (sr)));
            yd *= g;
            voiceMeter[size_t (i)].push (yd);
            busL += yd * pl;
            busR += yd * pr;
            if (g == 0.0f && v.gain.settled ())
                v.running = false;
        }

        // ---- wet bus
        busL = wetLpf[0].process (wetHpf[0].process (busL));
        busR = wetLpf[1].process (wetHpf[1].process (busR));
        deEsser.process (busL, busR);
        const float w = widthSm.next ();
        float m = 0.5f * (busL + busR), s = 0.5f * (busL - busR) * w;
        busL = m + s;
        busR = m - s;
        float rl = 0.0f, rr = 0.0f;
        const float ra = revAmtSm.next ();
        if (ra > 0.0f)
            reverb.process (busL, busR, rl, rr);
        busL += ra * rl;
        busR += ra * rr;
        const float gw = gWet.next ();
        busL *= gw;
        busR *= gw;
        wetMeter.push (0.5f * (busL + busR));

        // ---- mix, trim, bypass (latency-compensated), quality-switch fade
        const float gm = gMaster.next ();
        float oL = (dryOutL + busL) * gm, oR = (dryOutR + busR) * gm;
        const float b = gBypass.next ();
        oL = b * dL + (1.0f - b) * oL;
        oR = b * dR + (1.0f - b) * oR;
        updateFade ();
        oL *= fade;
        oR *= fade;
        outMeterL.push (oL);
        outMeterR.push (oR);
        outL = oL;
        outR = oR;

        // ---- display points
        if (++pointAcc >= pointInterval ())
        {
            pointAcc = 0;
            if (display.numPoints < uint32_t (DisplayData::kMaxPoints))
            {
                DisplayPoint& p = display.points[display.numPoints++];
                p.lead = voicedNow ? float (leadRaw) : 0.0f;
                for (int i = 0; i < kNumVoices; ++i)
                {
                    const Voice& v = voices[size_t (i)];
                    bool sounding = voicedNow && v.running && v.gain.value () > 0.001f;
                    p.voice[size_t (i)] = sounding ? float (leadRaw) + v.semisNow : 0.0f;
                }
                display.leadMidi = p.lead;
                display.voiced = voicedNow ? 1 : 0;
                display.leadConf = tracker.latest ().conf;
            }
        }
        ++n;
    }

    void updateFade ()
    {
        const float step = float (1.0 / (0.006 * sr));
        if (fadeState == FadeState::Out)
        {
            fade -= step;
            if (fade <= 0.0f)
            {
                // restart analysis + synthesis with the new grain/latency settings; the key
                // estimate survives the switch
                applyQuality (pendingQuality);
                KeyDetector keep = keyDet;
                reset ();
                keyDet = keep;
                fade = 0.0f;
                fadeState = FadeState::In;
            }
        }
        else if (fadeState == FadeState::In)
        {
            fade += step;
            if (fade >= 1.0f)
            {
                fade = 1.0f;
                fadeState = FadeState::Idle;
            }
        }
    }

    // ---- state
    double sr = 48000.0;
    bool prepared = false;
    ParamSnapshot params;
    uint32_t seed = 0x48466F72u; // "HFor"
    Quality activeQuality = Quality::Balanced, pendingQuality = Quality::Balanced;
    int D = 2400, LhMax = 1200;

    PitchTracker tracker;
    KeyDetector keyDet;
    AnalysisBuffer analysis;
    std::array<Voice, kNumVoices> voices;
    std::array<DelayLine, 2> dryDelay;
    std::array<Svf, 2> dryHpf, wetHpf, wetLpf;
    DeEsser deEsser;
    Reverb reverb;
    HeldNotes held;
    ScaleTracker scaleTrk;
    int chromTrk = 60;

    Smoother gDry, gWet, gMaster, gBypass, widthSm, revAmtSm;
    Smoother dryHpfSm, wetLcSm, wetHcSm, deEssFreqSm;
    std::array<float, 4> lastF {};

    int64_t n = 0;
    int ctrlCount = 0;
    bool prevVoiced = false, voicedCtrl = false;
    uint32_t noteIndex = 0;
    double leadRaw = 60.0, leadSlow = 60.0;
    int effRoot = 0, effScale = 0;
    float midEnv = 0.0f, sideEnv = 0.0f, inputPhaseLeft = 0.0f;

    LevelMeter dryMeter, wetMeter, outMeterL, outMeterR;
    std::array<LevelMeter, kNumVoices> voiceMeter;
    DisplayData display;
    int pointAcc = 0;
    float fade = 1.0f;
    FadeState fadeState = FadeState::Idle;
};

} // namespace hf
