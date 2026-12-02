// HarmonyForge — factory presets and the text preset format (.hfp).
#pragma once

#include "Params.h"

#include <sstream>
#include <utility>

namespace hf {

struct FactoryPreset
{
    std::string name;
    std::vector<std::pair<uint32_t, double>> values; // overrides on top of the defaults
};

namespace detail {
// helpers for readable preset definitions
inline std::pair<uint32_t, double> V (int voice, uint32_t off, double v) { return {voiceParam (voice, off), v}; }
inline double semis (int s) { return double (s + 12); } // list index of a semitone interval
inline double steps (int s) { return double (s + 7); }  // list index of a diatonic interval
} // namespace detail

inline const std::vector<FactoryPreset>& factoryPresets ()
{
    using namespace detail;
    static const std::vector<FactoryPreset> p = {
        {"Init - Thirds Above & Below", {}},
        {"Pop Upper Thirds",
         {V (0, kVEnable, 1), V (0, kVMode, 1), V (0, kVDegree, steps (2)), V (0, kVPan, -35), V (0, kVLevel, -5),
          V (1, kVEnable, 1), V (1, kVMode, 1), V (1, kVDegree, steps (4)), V (1, kVPan, 35), V (1, kVLevel, -8),
          V (0, kVHumanize, 20), V (1, kVHumanize, 20), V (1, kVDelay, 6), {kRevAmount, 18}, {kWidth, 120}}},
        {"Rock Lower Thirds",
         {V (0, kVEnable, 1), V (0, kVMode, 1), V (0, kVDegree, steps (-2)), V (0, kVPan, -30), V (0, kVLevel, -4),
          V (1, kVEnable, 1), V (1, kVMode, 1), V (1, kVDegree, steps (-4)), V (1, kVPan, 30), V (1, kVLevel, -7),
          V (0, kVHumanize, 25), V (1, kVHumanize, 25), {kRevAmount, 10}, {kWidth, 130}, {kWetLowCut, 140}}},
        {"Gospel Stack (3 voices)",
         {V (0, kVEnable, 1), V (0, kVMode, 1), V (0, kVDegree, steps (2)), V (0, kVPan, -45), V (0, kVLevel, -5),
          V (1, kVEnable, 1), V (1, kVMode, 1), V (1, kVDegree, steps (4)), V (1, kVPan, 45), V (1, kVLevel, -6),
          V (2, kVEnable, 1), V (2, kVMode, 1), V (2, kVDegree, steps (-3)), V (2, kVPan, 0), V (2, kVLevel, -7),
          V (0, kVHumanize, 30), V (1, kVHumanize, 30), V (2, kVHumanize, 30), V (1, kVDelay, 9), V (2, kVDelay, 15),
          {kRevAmount, 25}, {kRevDecay, 2.2}, {kEnsemble, 20}, {kWidth, 140}}},
        {"Ballad Octave Doubles",
         {V (0, kVEnable, 1), V (0, kVMode, 0), V (0, kVSemis, semis (12)), V (0, kVPan, -20), V (0, kVLevel, -10),
          V (0, kVFormant, -0.5), V (1, kVEnable, 1), V (1, kVMode, 0), V (1, kVSemis, semis (-12)), V (1, kVPan, 20),
          V (1, kVLevel, -8), V (1, kVFormant, 0.4), V (0, kVHumanize, 15), V (1, kVHumanize, 15), {kRevAmount, 30},
          {kRevDecay, 2.6}, {kRevPredelay, 35}}},
        {"Tight Pop Doubles x2",
         {V (0, kVEnable, 1), V (0, kVMode, 0), V (0, kVSemis, semis (0)), V (0, kVDetune, 7), V (0, kVDelay, 12),
          V (0, kVPan, -85), V (0, kVLevel, -4), V (0, kVFormant, 0.3), V (1, kVEnable, 1), V (1, kVMode, 0),
          V (1, kVSemis, semis (0)), V (1, kVDetune, -7), V (1, kVDelay, 19), V (1, kVPan, 85), V (1, kVLevel, -4),
          V (1, kVFormant, -0.3), {kTight, 1}, {kRevAmount, 8}, {kWidth, 150}}},
        {"Ethereal High Fifth",
         {V (0, kVEnable, 1), V (0, kVMode, 0), V (0, kVSemis, semis (7)), V (0, kVPan, -50), V (0, kVLevel, -7),
          V (0, kVFormant, 1.0), V (0, kVVibDepth, 12), V (0, kVVibRate, 4.8), V (1, kVEnable, 1), V (1, kVMode, 0),
          V (1, kVSemis, semis (12)), V (1, kVPan, 50), V (1, kVLevel, -12), V (1, kVFormant, 1.5),
          V (1, kVVibDepth, 10), V (1, kVDelay, 25), {kRevAmount, 55}, {kRevDecay, 3.6}, {kRevPredelay, 40},
          {kRevTone, 70}, {kWidth, 160}, {kEnsemble, 35}}},
        {"Lo-fi Vocal Stack",
         {V (0, kVEnable, 1), V (0, kVMode, 1), V (0, kVDegree, steps (2)), V (0, kVPan, -60), V (0, kVFormant, -1),
          V (1, kVEnable, 1), V (1, kVMode, 1), V (1, kVDegree, steps (-2)), V (1, kVPan, 60), V (1, kVFormant, -1),
          V (2, kVEnable, 1), V (2, kVMode, 0), V (2, kVSemis, semis (0)), V (2, kVDetune, 15), V (2, kVDelay, 30),
          V (2, kVLevel, -8), {kHumanizeAll, 45}, {kWetHighCut, 6000}, {kWetLowCut, 200}, {kRevAmount, 10},
          {kRevTone, 20}}},
        {"MIDI Chord Mode",
         {{kMidiMode, 1}, V (0, kVEnable, 1), V (1, kVEnable, 1), V (2, kVEnable, 1), V (0, kVPan, -50),
          V (1, kVPan, 50), V (2, kVPan, 0), V (2, kVLevel, -7), V (0, kVHumanize, 20), V (1, kVHumanize, 20),
          V (2, kVHumanize, 20), {kRevAmount, 20}}},
        {"Major Triad Chord",
         {{kChordPreset, 2}, V (0, kVEnable, 1), V (0, kVMode, 2), V (1, kVEnable, 1), V (1, kVMode, 2),
          V (2, kVEnable, 1), V (2, kVMode, 2), V (2, kVLevel, -9), V (0, kVPan, -40), V (1, kVPan, 40),
          V (2, kVPan, 0), {kRevAmount, 20}}},
        {"Wide Unison Doubles",
         {{kChordPreset, 1}, V (0, kVEnable, 1), V (0, kVMode, 2), V (0, kVPan, -100), V (0, kVDelay, 15),
          V (1, kVEnable, 1), V (1, kVMode, 2), V (1, kVPan, 100), V (1, kVDelay, 22), V (0, kVHumanize, 35),
          V (1, kVHumanize, 35), {kWidth, 170}, {kEnsemble, 25}}},
    };
    return p;
}

inline const std::vector<std::string>& factoryPresetNames ()
{
    static const std::vector<std::string> names = [] {
        std::vector<std::string> n;
        for (const auto& p : factoryPresets ())
            n.push_back (p.name);
        return n;
    }();
    return names;
}

// Builds the full snapshot for a factory preset. The program parameter itself is not changed.
inline ParamSnapshot factorySnapshot (size_t index, const ParamSnapshot* keepFrom = nullptr)
{
    ParamSnapshot s;
    if (index < factoryPresets ().size ())
        for (const auto& [id, v] : factoryPresets ()[index].values)
            s.set (id, v);
    // global settings that belong to the session, not the sound, are kept on preset change
    if (keepFrom)
    {
        for (uint32_t id : {uint32_t (kBypass), uint32_t (kQuality), uint32_t (kKeyRoot), uint32_t (kScale),
                            uint32_t (kAutoKey), uint32_t (kMidiChannel), uint32_t (kProgram)})
            s.values[id] = keepFrom->values[id];
    }
    s.values[kProgram] = double (std::min (index, factoryPresets ().size () - 1));
    return s;
}

// ---- .hfp text preset format ------------------------------------------------------------
// HarmonyForgePreset 1
// name=Pop Upper Thirds
// seed=1212567601
// 101=1          # V1 Interval Mode     (lines are "<parameter id>=<plain value>", '#' starts a comment)
constexpr const char* kPresetMagic = "HarmonyForgePreset";
constexpr int kPresetFormatVersion = 1;

inline std::string presetToText (const ParamSnapshot& s, const std::string& name, uint32_t seed)
{
    std::ostringstream os;
    os << kPresetMagic << " " << kPresetFormatVersion << "\n";
    os << "name=" << name << "\n";
    os << "seed=" << seed << "\n";
    char buf[96];
    for (const auto& d : paramTable ())
    {
        if (d.flags & (kFlagBypass | kFlagProgramChange))
            continue;
        std::snprintf (buf, sizeof buf, "%u=%.9g", d.id, s.get (d.id));
        os << buf << "  # " << d.name << "\n";
    }
    return os.str ();
}

// Parses text into `s` (unmentioned parameters keep the values already in `s`).
inline bool presetFromText (const std::string& text, ParamSnapshot& s, std::string& name, uint32_t& seed)
{
    std::istringstream is (text);
    std::string line;
    if (!std::getline (is, line) || line.rfind (kPresetMagic, 0) != 0)
        return false;
    while (std::getline (is, line))
    {
        if (!line.empty () && line.back () == '\r')
            line.pop_back ();
        auto hash = line.find ('#');
        std::string body = hash == std::string::npos ? line : line.substr (0, hash);
        auto eq = body.find ('=');
        if (eq == std::string::npos)
            continue;
        std::string key = body.substr (0, eq);
        std::string val = body.substr (eq + 1);
        while (!val.empty () && (val.back () == ' ' || val.back () == '\t'))
            val.pop_back ();
        if (key == "name")
            name = val;
        else if (key == "seed")
            seed = uint32_t (std::strtoul (val.c_str (), nullptr, 10));
        else
        {
            char* end = nullptr;
            unsigned long id = std::strtoul (key.c_str (), &end, 10);
            if (end == key.c_str ())
                continue;
            auto* d = findParam (uint32_t (id));
            if (!d || (d->flags & (kFlagBypass | kFlagProgramChange)))
                continue;
            s.set (uint32_t (id), std::strtod (val.c_str (), nullptr));
        }
    }
    return true;
}

} // namespace hf
