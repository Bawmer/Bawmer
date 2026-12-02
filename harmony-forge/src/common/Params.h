// HarmonyForge — parameter definitions shared by the DSP engine, the VST3 processor/controller,
// the GUI and the tests. This header has no SDK dependency.
//
// Parameter IDs are part of the saved-state format and of host automation data: never renumber
// or reuse an ID. Add new parameters with new IDs only.
#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

namespace hf {

constexpr int kNumVoices = 4;

// ---- global parameter IDs (stable) -------------------------------------------------------
enum GlobalParamId : uint32_t
{
    kBypass = 0,
    kDryLevel = 1,
    kWetLevel = 2,
    kMasterTrim = 3,
    kMix = 4,
    kDryHpf = 5,
    kWetLowCut = 6,
    kWetHighCut = 7,
    kDeEssFreq = 8,
    kDeEssThresh = 9,
    kWidth = 10,
    kRevAmount = 11,
    kRevDecay = 12,
    kRevPredelay = 13,
    kRevTone = 14,
    kAutoKey = 15,
    kKeyRoot = 16,
    kScale = 17,
    kHumanizeAll = 18,
    kTight = 19,
    kQuality = 20,
    kChordPreset = 21,
    kTrackSmooth = 22,
    kRouting = 23,
    kFormantPreserve = 24,
    kMidiMode = 25,
    kMidiChannel = 26,
    kVelSens = 27,
    kEnsemble = 28,
    kProgram = 29,
};

// ---- per-voice parameter IDs: kVoiceBase + voice * kVoiceStride + offset -----------------
constexpr uint32_t kVoiceBase = 100;
constexpr uint32_t kVoiceStride = 20;

enum VoiceParamOffset : uint32_t
{
    kVEnable = 0,
    kVMute = 1,
    kVSolo = 2,
    kVLevel = 3,
    kVPan = 4,
    kVMode = 5,
    kVSemis = 6,
    kVDegree = 7,
    kVOctave = 8,
    kVDetune = 9,
    kVFormant = 10,
    kVVibRate = 11,
    kVVibDepth = 12,
    kVVibFollow = 13,
    kVDelay = 14,
    kVHumanize = 15,
    kVNumParams = 16,
};

constexpr uint32_t voiceParam (int voice, uint32_t offset)
{
    return kVoiceBase + uint32_t (voice) * kVoiceStride + offset;
}
inline bool isVoiceParam (uint32_t id)
{
    return id >= kVoiceBase && id < kVoiceBase + kNumVoices * kVoiceStride &&
           (id - kVoiceBase) % kVoiceStride < kVNumParams;
}
inline int voiceOf (uint32_t id) { return int ((id - kVoiceBase) / kVoiceStride); }
inline uint32_t offsetOf (uint32_t id) { return (id - kVoiceBase) % kVoiceStride; }

// ---- enums used as list parameters ---------------------------------------------------------
enum class Quality : int { Fast = 0, Balanced = 1, High = 2 };
enum class IntervalMode : int { Semitone = 0, Diatonic = 1, Chord = 2 };
enum class MidiMode : int { Off = 0, ChordFollow = 1, FixedNotes = 2 };
enum class Routing : int { StereoBus = 0, SplitLR = 1 };
enum class ScaleType : int
{
    Major = 0,
    NaturalMinor,
    HarmonicMinor,
    Dorian,
    Mixolydian,
    PentatonicMajor,
    PentatonicMinor,
    Count
};

enum class Unit { None, Decibel, Percent, Hertz, Milliseconds, Seconds, Semitones, Cents, Octaves };
enum class Curve { Linear, Log };
enum class Kind { Float, Int, Bool, List };

enum ParamFlags : uint32_t
{
    kFlagAutomatable = 1u << 0,
    kFlagBypass = 1u << 1,
    kFlagProgramChange = 1u << 2,
};

struct ParamDef
{
    uint32_t id;
    std::string name;      // full name shown to the host
    std::string shortName; // compact label for the GUI
    Kind kind;
    Unit unit;
    double minValue;
    double maxValue;
    double defValue;
    Curve curve;
    std::vector<std::string> items; // list parameters
    uint32_t flags;

    int stepCount () const
    {
        if (kind == Kind::Float)
            return 0;
        return int (std::lround (maxValue - minValue));
    }

    double toNormalized (double plain) const
    {
        plain = std::clamp (plain, minValue, maxValue);
        if (maxValue <= minValue)
            return 0.0;
        if (curve == Curve::Log && minValue > 0.0)
            return std::log (plain / minValue) / std::log (maxValue / minValue);
        return (plain - minValue) / (maxValue - minValue);
    }

    double toPlain (double norm) const
    {
        norm = std::clamp (norm, 0.0, 1.0);
        if (kind != Kind::Float)
            return minValue + std::floor (norm * (maxValue - minValue) + 0.5);
        if (curve == Curve::Log && minValue > 0.0)
            return minValue * std::pow (maxValue / minValue, norm);
        return minValue + norm * (maxValue - minValue);
    }

    double clampPlain (double plain) const
    {
        plain = std::clamp (plain, minValue, maxValue);
        if (kind != Kind::Float)
            plain = std::round (plain);
        return plain;
    }

    double defaultNormalized () const { return toNormalized (defValue); }

    std::string unitString () const
    {
        switch (unit)
        {
            case Unit::Decibel: return "dB";
            case Unit::Percent: return "%";
            case Unit::Hertz: return "Hz";
            case Unit::Milliseconds: return "ms";
            case Unit::Seconds: return "s";
            case Unit::Semitones: return "st";
            case Unit::Cents: return "ct";
            case Unit::Octaves: return "oct";
            default: return "";
        }
    }

    // Value text without the unit suffix (VST3 hosts show units separately), e.g. "-6.0".
    std::string format (double plain, bool withUnit = false) const
    {
        char buf[64];
        plain = clampPlain (plain);
        if (kind == Kind::List)
        {
            auto idx = size_t (std::lround (plain - minValue));
            return idx < items.size () ? items[idx] : std::string ("?");
        }
        if (kind == Kind::Bool)
            return plain >= 0.5 ? "On" : "Off";
        if (std::abs (plain) < 1e-6)
            plain = 0.0; // avoid "-0.0"
        std::string u = withUnit ? unitString () : std::string ();
        auto sfx = [&] (const char* s) { return u.empty () ? std::string (s) : std::string (s) + " " + u; };
        switch (unit)
        {
            case Unit::Decibel:
                if (id == kDeEssThresh || plain > minValue + 1e-9)
                    std::snprintf (buf, sizeof buf, "%.1f", plain);
                else
                    std::snprintf (buf, sizeof buf, "-inf");
                return sfx (buf);
            case Unit::Hertz:
                if (plain >= 1000.0)
                {
                    std::snprintf (buf, sizeof buf, "%.2f", plain / 1000.0);
                    return withUnit ? std::string (buf) + " kHz" : std::string (buf) + "k";
                }
                std::snprintf (buf, sizeof buf, plain < 20.0 ? "%.1f" : "%.0f", plain);
                return sfx (buf);
            case Unit::Seconds: std::snprintf (buf, sizeof buf, "%.2f", plain); return sfx (buf);
            case Unit::Semitones:
                if (kind == Kind::Float)
                    std::snprintf (buf, sizeof buf, "%+.2f", plain);
                else
                    std::snprintf (buf, sizeof buf, "%+d", int (std::lround (plain)));
                return sfx (buf);
            case Unit::Cents: std::snprintf (buf, sizeof buf, "%+.0f", plain); return sfx (buf);
            case Unit::Octaves: std::snprintf (buf, sizeof buf, "%+d", int (std::lround (plain))); return sfx (buf);
            case Unit::Percent:
            case Unit::Milliseconds:
                if (id == kMidiChannel)
                    break;
                std::snprintf (buf, sizeof buf, "%.0f", plain);
                return sfx (buf);
            default: break;
        }
        if (kind == Kind::Int)
            std::snprintf (buf, sizeof buf, "%d", int (std::lround (plain)));
        else
            std::snprintf (buf, sizeof buf, "%.2f", plain);
        return sfx (buf);
    }

    // Parses user text (with or without units / "k" suffix). Returns false if unparsable.
    bool parse (const std::string& text, double& plainOut) const
    {
        if (kind == Kind::List)
        {
            for (size_t i = 0; i < items.size (); ++i)
                if (items[i] == text)
                {
                    plainOut = minValue + double (i);
                    return true;
                }
        }
        if (kind == Kind::Bool)
        {
            if (text == "On" || text == "on" || text == "1")
            {
                plainOut = 1;
                return true;
            }
            if (text == "Off" || text == "off" || text == "0")
            {
                plainOut = 0;
                return true;
            }
        }
        if (text == "-inf" || text == "-inf dB")
        {
            plainOut = minValue;
            return true;
        }
        char* end = nullptr;
        double v = std::strtod (text.c_str (), &end);
        if (end == text.c_str ())
            return false;
        while (*end == ' ')
            ++end;
        if (*end == 'k' || *end == 'K')
            v *= 1000.0;
        plainOut = clampPlain (v);
        return true;
    }
};

// ---- the parameter table -------------------------------------------------------------------
inline const std::vector<std::string>& noteNames ()
{
    static const std::vector<std::string> n {"C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"};
    return n;
}

inline const std::vector<std::string>& scaleNames ()
{
    static const std::vector<std::string> n {"Major",      "Natural Minor",     "Harmonic Minor",   "Dorian",
                                             "Mixolydian", "Pentatonic Major", "Pentatonic Minor"};
    return n;
}

inline const std::vector<std::string>& chordPresetNames ()
{
    static const std::vector<std::string> n {"Octave Doubling", "Unison Doubles", "Major Triad",   "Minor Triad",
                                             "Major 7th",       "Minor 7th",      "Dominant 7th",  "9th",
                                             "Suspended 2nd",   "Suspended 4th",  "Lower Thirds",  "Upper Thirds"};
    return n;
}

inline std::vector<std::string> degreeNames ()
{
    static const char* ord[] = {"Unison", "2nd", "3rd", "4th", "5th", "6th", "7th", "8th"};
    std::vector<std::string> v;
    for (int s = -7; s <= 7; ++s)
    {
        if (s == 0)
            v.push_back ("Unison");
        else
            v.push_back (std::string (ord[std::abs (s)]) + (s > 0 ? " Above" : " Below"));
    }
    return v;
}

inline std::vector<std::string> semitoneNames ()
{
    static const char* nm[] = {"Unison", "Min 2nd", "Maj 2nd", "Min 3rd", "Maj 3rd", "4th", "Tritone",
                               "5th",    "Min 6th", "Maj 6th", "Min 7th", "Maj 7th", "Octave"};
    std::vector<std::string> v;
    for (int s = -12; s <= 12; ++s)
    {
        char buf[48];
        if (s == 0)
            std::snprintf (buf, sizeof buf, "0 Unison");
        else
            std::snprintf (buf, sizeof buf, "%+d %s", s, nm[std::abs (s)]);
        v.push_back (buf);
    }
    return v;
}

inline std::vector<std::string> midiChannelNames ()
{
    std::vector<std::string> v {"Omni"};
    for (int c = 1; c <= 16; ++c)
        v.push_back (std::to_string (c));
    return v;
}

// Factory program names (index = program number). Kept here so processor and controller agree.
inline const std::vector<std::string>& factoryPresetNames ();

inline const std::vector<ParamDef>& paramTable ()
{
    static const std::vector<ParamDef> table = [] {
        std::vector<ParamDef> t;
        const uint32_t A = kFlagAutomatable;
        auto F = [&] (uint32_t id, const char* n, const char* s, Unit u, double mn, double mx, double df,
                      Curve c = Curve::Linear) {
            t.push_back ({id, n, s, Kind::Float, u, mn, mx, df, c, {}, A});
        };
        auto B = [&] (uint32_t id, const char* n, const char* s, bool df, uint32_t extra = 0) {
            t.push_back ({id, n, s, Kind::Bool, Unit::None, 0, 1, df ? 1.0 : 0.0, Curve::Linear, {}, A | extra});
        };
        auto L = [&] (uint32_t id, const char* n, const char* s, std::vector<std::string> items, int df,
                      uint32_t flags = kFlagAutomatable) {
            double mx = double (items.size ()) - 1.0;
            t.push_back ({id, n, s, Kind::List, Unit::None, 0, mx, double (df), Curve::Linear, std::move (items), flags});
        };

        B (kBypass, "Bypass", "Bypass", false, kFlagBypass);
        F (kDryLevel, "Dry Level", "Dry", Unit::Decibel, -60, 12, 0);
        F (kWetLevel, "Wet Level", "Wet", Unit::Decibel, -60, 12, 0);
        F (kMasterTrim, "Master Trim", "Master", Unit::Decibel, -60, 12, 0);
        F (kMix, "Dry/Wet Mix", "Mix", Unit::Percent, 0, 100, 50);
        F (kDryHpf, "Dry HPF Freq", "Dry HPF", Unit::Hertz, 20, 400, 40, Curve::Log);
        F (kWetLowCut, "Wet Low Cut", "Low Cut", Unit::Hertz, 20, 200, 110, Curve::Log);
        F (kWetHighCut, "Wet High Cut", "High Cut", Unit::Hertz, 5000, 16000, 14000, Curve::Log);
        F (kDeEssFreq, "De-ess Freq", "De-ess", Unit::Hertz, 4000, 9000, 6500, Curve::Log);
        F (kDeEssThresh, "De-ess Threshold", "Thresh", Unit::Decibel, -40, 0, -24);
        F (kWidth, "Wet Width", "Width", Unit::Percent, 0, 200, 100);
        F (kRevAmount, "Reverb Amount", "Reverb", Unit::Percent, 0, 100, 15);
        F (kRevDecay, "Reverb Decay", "Decay", Unit::Seconds, 0.3, 4.0, 1.6, Curve::Log);
        F (kRevPredelay, "Reverb Pre-delay", "Pre-dly", Unit::Milliseconds, 0, 100, 20);
        F (kRevTone, "Reverb Tone", "Tone", Unit::Percent, 0, 100, 50);
        B (kAutoKey, "Auto Key Detect", "Auto Key", true);
        L (kKeyRoot, "Key Root", "Root", noteNames (), 0);
        L (kScale, "Scale", "Scale", scaleNames (), 0);
        F (kHumanizeAll, "Humanize All", "Humanize", Unit::Percent, 0, 100, 0);
        B (kTight, "Tight Mode", "Tight", false);
        L (kQuality, "Quality Mode", "Quality", {"Fast", "Balanced", "High"}, 1);
        L (kChordPreset, "Chord Preset", "Chord", chordPresetNames (), 2);
        F (kTrackSmooth, "Tracker Smoothing", "Smooth", Unit::Percent, 0, 100, 35);
        L (kRouting, "Voice Routing", "Routing", {"Stereo Bus", "V1/V2 Split L/R"}, 0);
        B (kFormantPreserve, "Formant Preservation", "Formant Lock", true);
        L (kMidiMode, "MIDI Mode", "MIDI", {"Off", "Chord Follow", "Fixed Notes"}, 0);
        L (kMidiChannel, "MIDI Channel", "Channel", midiChannelNames (), 0);
        F (kVelSens, "Velocity Sensitivity", "Velocity", Unit::Percent, 0, 100, 0);
        F (kEnsemble, "Ensemble", "Ensemble", Unit::Percent, 0, 100, 0);
        L (kProgram, "Program", "Program", factoryPresetNames (), 0, kFlagProgramChange);

        // default voicing: V1 a diatonic third above (left), V2 a diatonic third below (right)
        const double defEnable[] = {1, 1, 0, 0};
        const double defPan[] = {-40, 40, -70, 70};
        const double defDegree[] = {2, -2, 4, -4};
        const double defSemis[] = {4, -3, 7, -5};
        const double defDelay[] = {0, 0, 0, 0};
        for (int v = 0; v < kNumVoices; ++v)
        {
            std::string p = "V" + std::to_string (v + 1) + " ";
            auto nm = [&] (const char* s) { return p + s; };
            auto add = [&] (uint32_t off, ParamDef d) {
                d.id = voiceParam (v, off);
                t.push_back (std::move (d));
            };
            add (kVEnable, {0, nm ("Enable"), "On", Kind::Bool, Unit::None, 0, 1, defEnable[v], Curve::Linear, {}, A});
            add (kVMute, {0, nm ("Mute"), "M", Kind::Bool, Unit::None, 0, 1, 0, Curve::Linear, {}, A});
            add (kVSolo, {0, nm ("Solo"), "S", Kind::Bool, Unit::None, 0, 1, 0, Curve::Linear, {}, A});
            add (kVLevel, {0, nm ("Level"), "Level", Kind::Float, Unit::Decibel, -60, 12, -4, Curve::Linear, {}, A});
            add (kVPan, {0, nm ("Pan"), "Pan", Kind::Float, Unit::Percent, -100, 100, defPan[v], Curve::Linear, {}, A});
            add (kVMode, {0, nm ("Interval Mode"), "Mode", Kind::List, Unit::None, 0, 2, 1, Curve::Linear,
                          {"Semitone", "Diatonic", "Chord"}, A});
            add (kVSemis, {0, nm ("Semitone Interval"), "Interval", Kind::List, Unit::None, 0, 24, defSemis[v] + 12,
                           Curve::Linear, semitoneNames (), A});
            add (kVDegree, {0, nm ("Diatonic Interval"), "Interval", Kind::List, Unit::None, 0, 14, defDegree[v] + 7,
                            Curve::Linear, degreeNames (), A});
            add (kVOctave, {0, nm ("Octave Offset"), "Octave", Kind::Int, Unit::Octaves, -2, 2, 0, Curve::Linear, {}, A});
            add (kVDetune, {0, nm ("Detune"), "Detune", Kind::Float, Unit::Cents, -50, 50, 0, Curve::Linear, {}, A});
            add (kVFormant, {0, nm ("Formant Shift"), "Formant", Kind::Float, Unit::Semitones, -4, 4, 0, Curve::Linear, {}, A});
            add (kVVibRate, {0, nm ("Vibrato Rate"), "Vib Rate", Kind::Float, Unit::Hertz, 2, 8, 5.2, Curve::Linear, {}, A});
            add (kVVibDepth, {0, nm ("Vibrato Depth"), "Vib Depth", Kind::Float, Unit::Cents, 0, 100, 0, Curve::Linear, {}, A});
            add (kVVibFollow, {0, nm ("Vibrato Follow"), "Follow", Kind::Float, Unit::Percent, 0, 100, 100, Curve::Linear, {}, A});
            add (kVDelay, {0, nm ("Delay"), "Delay", Kind::Float, Unit::Milliseconds, 0, 80, defDelay[v], Curve::Linear, {}, A});
            add (kVHumanize, {0, nm ("Humanize"), "Humanize", Kind::Float, Unit::Percent, 0, 100, 15, Curve::Linear, {}, A});
        }
        return t;
    }();
    return table;
}

inline const ParamDef* findParam (uint32_t id)
{
    static const auto index = [] {
        std::vector<int> idx (kVoiceBase + kNumVoices * kVoiceStride, -1);
        const auto& t = paramTable ();
        for (size_t i = 0; i < t.size (); ++i)
            idx[t[i].id] = int (i);
        return idx;
    }();
    if (id >= index.size () || index[id] < 0)
        return nullptr;
    return &paramTable ()[size_t (index[id])];
}

// Plain-value parameter snapshot (indexed by ID). Used for state, presets, undo and A/B.
struct ParamSnapshot
{
    static constexpr size_t kSize = kVoiceBase + kNumVoices * kVoiceStride;
    std::array<double, kSize> values {};

    ParamSnapshot () { setDefaults (); }
    void setDefaults ()
    {
        values.fill (0.0);
        for (const auto& d : paramTable ())
            values[d.id] = d.defValue;
    }
    double get (uint32_t id) const { return id < kSize ? values[id] : 0.0; }
    void set (uint32_t id, double plain)
    {
        if (auto* d = findParam (id))
            values[id] = d->clampPlain (plain);
    }
    // compares the sound-defining parameters (the program-change index is not part of it)
    bool operator== (const ParamSnapshot& o) const
    {
        for (const auto& d : paramTable ())
            if (!(d.flags & kFlagProgramChange) && std::abs (values[d.id] - o.values[d.id]) > 1e-9)
                return false;
        return true;
    }
    bool operator!= (const ParamSnapshot& o) const { return !(*this == o); }
};

} // namespace hf

#include "Presets.h"
