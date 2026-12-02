// HarmonyForge — interval mapping, scale snapping, chord presets and MIDI chord mapping.
// Pure functions, real-time safe, unit-tested.
#pragma once

#include "../common/Params.h"

#include <array>
#include <cmath>
#include <cstdint>

namespace hf {

struct Scale
{
    std::array<int, 7> pcs {}; // semitone offsets from the root, ascending
    int size = 7;
};

inline Scale scaleFor (ScaleType t)
{
    switch (t)
    {
        case ScaleType::Major: return {{0, 2, 4, 5, 7, 9, 11}, 7};
        case ScaleType::NaturalMinor: return {{0, 2, 3, 5, 7, 8, 10}, 7};
        case ScaleType::HarmonicMinor: return {{0, 2, 3, 5, 7, 8, 11}, 7};
        case ScaleType::Dorian: return {{0, 2, 3, 5, 7, 9, 10}, 7};
        case ScaleType::Mixolydian: return {{0, 2, 4, 5, 7, 9, 10}, 7};
        case ScaleType::PentatonicMajor: return {{0, 2, 4, 7, 9, 0, 0}, 5};
        case ScaleType::PentatonicMinor: return {{0, 3, 5, 7, 10, 0, 0}, 5};
        default: return {{0, 2, 4, 5, 7, 9, 11}, 7};
    }
}

inline int floorDiv (int a, int b) { return a >= 0 ? a / b : -((-a + b - 1) / b); }
inline int posMod (int a, int b) { return ((a % b) + b) % b; }

// The scale tone `index` (any integer; 0 = root in octave of MIDI note 0 i.e. C-1 region).
inline int scaleToneMidi (int root, const Scale& s, int index)
{
    int oct = floorDiv (index, s.size);
    int deg = posMod (index, s.size);
    return root + 12 * oct + s.pcs[size_t (deg)];
}

// Index of the scale tone nearest to a (fractional) MIDI pitch. Ties resolve downwards.
inline int nearestScaleIndex (double midi, int root, const Scale& s)
{
    int approx = int (std::floor ((midi - root) / 12.0 * s.size));
    int best = approx;
    double bestDist = 1e9;
    for (int i = approx - s.size; i <= approx + s.size; ++i)
    {
        double d = std::abs (double (scaleToneMidi (root, s, i)) - midi);
        if (d < bestDist - 1e-9)
            bestDist = d, best = i;
    }
    return best;
}

// Hysteretic scale-tone tracker: keeps the current tone until the pitch is clearly nearer
// another tone, so a lead hovering between two notes does not make the harmony flip-flop.
struct ScaleTracker
{
    int index = 0;
    bool valid = false;
    int update (double midi, int root, const Scale& s, double hysteresis = 0.2)
    {
        int cand = nearestScaleIndex (midi, root, s);
        if (!valid)
        {
            index = cand, valid = true;
            return index;
        }
        if (cand != index)
        {
            double dCur = std::abs (double (scaleToneMidi (root, s, index)) - midi);
            double dNew = std::abs (double (scaleToneMidi (root, s, cand)) - midi);
            if (dNew + hysteresis < dCur || dCur > 1.5)
                index = cand;
        }
        return index;
    }
    void reset () { valid = false; }
};

// Semitone offset from the lead's scale tone to the tone `steps` scale degrees away.
inline int diatonicOffset (int leadIndex, int steps, int root, const Scale& s)
{
    return scaleToneMidi (root, s, leadIndex + steps) - scaleToneMidi (root, s, leadIndex);
}

// ---- chord presets: per-voice interval spec ------------------------------------------------
struct VoiceInterval
{
    bool diatonic;   // value is in scale steps (true) or semitones (false)
    int value;       // steps or semitones relative to the lead
    float detune;    // cents
};

using ChordVoicing = std::array<VoiceInterval, kNumVoices>;

inline const ChordVoicing& chordVoicing (int preset)
{
    static const std::array<ChordVoicing, 12> v = {{
        {{{false, 12, 0}, {false, -12, 0}, {false, 0, 9}, {false, 0, -9}}},   // Octave Doubling
        {{{false, 0, 8}, {false, 0, -8}, {false, 0, 14}, {false, 0, -14}}},   // Unison Doubles
        {{{false, 4, 0}, {false, 7, 0}, {false, 12, 0}, {false, -5, 0}}},     // Major Triad
        {{{false, 3, 0}, {false, 7, 0}, {false, 12, 0}, {false, -5, 0}}},     // Minor Triad
        {{{false, 4, 0}, {false, 7, 0}, {false, 11, 0}, {false, -12, 0}}},    // Major 7th
        {{{false, 3, 0}, {false, 7, 0}, {false, 10, 0}, {false, -12, 0}}},    // Minor 7th
        {{{false, 4, 0}, {false, 7, 0}, {false, 10, 0}, {false, -12, 0}}},    // Dominant 7th
        {{{false, 4, 0}, {false, 7, 0}, {false, 10, 0}, {false, 14, 0}}},     // 9th
        {{{false, 2, 0}, {false, 7, 0}, {false, 12, 0}, {false, -5, 0}}},     // Suspended 2nd
        {{{false, 5, 0}, {false, 7, 0}, {false, 12, 0}, {false, -5, 0}}},     // Suspended 4th
        {{{true, -2, 0}, {true, -4, 0}, {true, -7, 0}, {true, -9, 0}}},       // Lower Thirds
        {{{true, 2, 0}, {true, 4, 0}, {true, 7, 0}, {true, 9, 0}}},           // Upper Thirds
    }};
    return v[size_t (std::clamp (preset, 0, 11))];
}

// ---- MIDI chord mapping --------------------------------------------------------------------
struct HeldNotes
{
    std::array<uint8_t, 128> vel {};
    int count = 0;
    void noteOn (int n, int v)
    {
        if (n < 0 || n > 127)
            return;
        if (vel[size_t (n)] == 0 && v > 0)
            ++count;
        if (v <= 0)
            return noteOff (n);
        vel[size_t (n)] = uint8_t (std::clamp (v, 1, 127));
    }
    void noteOff (int n)
    {
        if (n < 0 || n > 127 || vel[size_t (n)] == 0)
            return;
        vel[size_t (n)] = 0;
        --count;
    }
    void clear () { vel.fill (0), count = 0; }
    // k-th held note from the bottom (0-based), or -1
    int sorted (int k) const
    {
        for (int n = 0; n < 128; ++n)
            if (vel[size_t (n)] && k-- == 0)
                return n;
        return -1;
    }
    int pitchClassMask () const
    {
        int m = 0;
        for (int n = 0; n < 128; ++n)
            if (vel[size_t (n)])
                m |= 1 << (n % 12);
        return m;
    }
    float maxVelocity () const
    {
        int mx = 0;
        for (auto v : vel)
            mx = std::max (mx, int (v));
        return float (mx) / 127.0f;
    }
};

// Chord Follow: voice 0 = nearest chord tone above the lead note, voice 1 = nearest below,
// voice 2 = second above, voice 3 = second below. Chord tones equal to the lead note's pitch
// class are skipped. Returns the absolute MIDI target or -1 if no chord is held.
inline int chordFollowTarget (int pcMask, int leadNote, int voice)
{
    if (pcMask == 0)
        return -1;
    bool above = (voice % 2) == 0;
    int rank = voice / 2; // 0 = nearest, 1 = second nearest
    int found = 0;
    for (int d = 1; d <= 36; ++d)
    {
        int n = above ? leadNote + d : leadNote - d;
        if (n < 0 || n > 127)
            break;
        if (posMod (n, 12) == posMod (leadNote, 12))
            continue;
        if (pcMask & (1 << posMod (n, 12)))
        {
            if (found == rank)
                return n;
            ++found;
        }
    }
    return -1;
}

} // namespace hf
