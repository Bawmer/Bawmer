// HarmonyForge — small real-time DSP building blocks (no allocation after prepare()).
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <vector>

namespace hf {

constexpr double kPi = 3.14159265358979323846;
constexpr double kTwoPi = 2.0 * kPi;

inline float dbToGain (float db) { return std::pow (10.0f, db * 0.05f); }
inline float gainToDb (float g) { return g > 1e-9f ? 20.0f * std::log10 (g) : -180.0f; }
// fader law: the bottom of a level range is silence
inline float faderGain (float db, float minDb = -60.0f) { return db <= minDb + 1e-4f ? 0.0f : dbToGain (db); }
inline double midiToHz (double m) { return 440.0 * std::pow (2.0, (m - 69.0) / 12.0); }
inline double hzToMidi (double hz) { return 69.0 + 12.0 * std::log2 (hz / 440.0); }
inline float flushDenormal (float x) { return std::abs (x) < 1e-20f ? 0.0f : x; }

inline uint32_t nextPow2 (uint32_t v)
{
    uint32_t p = 1;
    while (p < v)
        p <<= 1;
    return p;
}

// ---- one-pole exponential parameter smoother ------------------------------------------------
class Smoother
{
public:
    void setup (double sampleRate, double timeMs)
    {
        coeff = timeMs <= 0.0 ? 0.0 : std::exp (-1.0 / (sampleRate * timeMs * 0.001));
    }
    void setTarget (float t) { target = t; }
    void snap (float v) { current = target = v; }
    // double precision state: a float state stalls short of the target once the per-sample
    // change drops below half an ULP
    float next ()
    {
        if (current == target)
            return float (current);
        current = target + coeff * (current - target);
        if (std::abs (current - target) < 1e-9)
            current = target;
        return float (current);
    }
    // advance n samples at once (for control-rate smoothing)
    float advance (int n)
    {
        current = target + std::pow (coeff, double (n)) * (current - target);
        if (std::abs (current - target) < 1e-9)
            current = target;
        return float (current);
    }
    float value () const { return float (current); }
    float getTarget () const { return float (target); }
    bool settled () const { return current == target; }

private:
    double coeff = 0.0, current = 0.0, target = 0.0;
};

// ---- deterministic PRNG (xorshift32 + splitmix seeding) -------------------------------------
class Rng
{
public:
    explicit Rng (uint32_t seed = 1u) { reseed (seed); }
    void reseed (uint32_t seed)
    {
        uint64_t z = uint64_t (seed) + 0x9E3779B97F4A7C15ull;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
        state = uint32_t (z ^ (z >> 31));
        if (state == 0)
            state = 0x6D2B79F5u;
    }
    uint32_t nextU32 ()
    {
        uint32_t x = state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        return state = x;
    }
    float uniform () { return float (nextU32 () >> 8) * (1.0f / 16777216.0f); } // [0,1)
    float bipolar () { return uniform () * 2.0f - 1.0f; }                      // [-1,1)

private:
    uint32_t state = 1;
};

inline uint32_t hashCombine (uint32_t a, uint32_t b)
{
    uint32_t h = a ^ (b + 0x9E3779B9u + (a << 6) + (a >> 2));
    h ^= h >> 16;
    h *= 0x7FEB352Du;
    h ^= h >> 15;
    h *= 0x846CA68Bu;
    h ^= h >> 16;
    return h;
}

// ---- TPT state-variable filter (stable under fast modulation) --------------------------------
class Svf
{
public:
    enum class Type { LowPass, HighPass, BandPass };

    void setup (double sampleRate, Type t) { sr = sampleRate, type = t; }
    void set (double freq, double q)
    {
        freq = std::clamp (freq, 5.0, sr * 0.49);
        g = std::tan (kPi * freq / sr);
        k = 1.0 / q;
        a1 = 1.0 / (1.0 + g * (g + k));
        a2 = g * a1;
        a3 = g * a2;
    }
    void reset () { ic1 = ic2 = 0.0; }
    float process (float x)
    {
        double v3 = double (x) - ic2;
        double v1 = a1 * ic1 + a2 * v3;
        double v2 = ic2 + a2 * ic1 + a3 * v3;
        ic1 = 2.0 * v1 - ic1;
        ic2 = 2.0 * v2 - ic2;
        if (std::abs (ic1) < 1e-25)
            ic1 = 0.0;
        if (std::abs (ic2) < 1e-25)
            ic2 = 0.0;
        switch (type)
        {
            case Type::LowPass: return float (v2);
            case Type::BandPass: return float (v1);
            default: return float (double (x) - k * v1 - v2);
        }
    }

private:
    double sr = 48000.0, g = 0.0, k = 1.0, a1 = 0.0, a2 = 0.0, a3 = 0.0, ic1 = 0.0, ic2 = 0.0;
    Type type = Type::LowPass;
};

// ---- fractional delay line (power-of-two ring, cubic Hermite read) ---------------------------
class DelayLine
{
public:
    void prepare (int maxDelaySamples)
    {
        size = nextPow2 (uint32_t (maxDelaySamples + 8));
        mask = size - 1;
        buf.assign (size, 0.0f);
        pos = 0;
    }
    void reset () { std::fill (buf.begin (), buf.end (), 0.0f), pos = 0; }
    void push (float x)
    {
        buf[pos] = x;
        pos = (pos + 1) & mask;
    }
    // delay in samples (>= 1 for a read after push of the current sample is 0-latency at d=0)
    float read (float d) const
    {
        if (d <= 0.0f)
            return buf[size_t ((pos - 1 + int (size)) & int (mask))];
        d = std::min (d, float (size - 4));
        int di = int (d);
        float f = d - float (di);
        auto at = [&] (int k) { return buf[(pos - 1 - k + int (size)) & int (mask)]; };
        float ym1 = at (di - 1 < 0 ? 0 : di - 1), y0 = at (di), y1 = at (di + 1), y2 = at (di + 2);
        float c1 = 0.5f * (y1 - ym1);
        float c2 = ym1 - 2.5f * y0 + 2.0f * y1 - 0.5f * y2;
        float c3 = 0.5f * (y2 - ym1) + 1.5f * (y0 - y1);
        return ((c3 * f + c2) * f + c1) * f + y0;
    }
    float readInt (int d) const { return buf[(pos - 1 - d + int (size) * 2) & int (mask)]; }

private:
    std::vector<float> buf;
    uint32_t size = 0, mask = 0;
    int pos = 0;
};

// ---- envelope follower ---------------------------------------------------------------------
class EnvFollower
{
public:
    void setup (double sr, double attackMs, double releaseMs)
    {
        att = float (std::exp (-1.0 / (sr * attackMs * 0.001)));
        rel = float (std::exp (-1.0 / (sr * releaseMs * 0.001)));
    }
    float process (float x)
    {
        x = std::abs (x);
        env = x > env ? x + att * (env - x) : x + rel * (env - x);
        return env;
    }
    void reset () { env = 0.0f; }
    float value () const { return env; }

private:
    float att = 0.0f, rel = 0.0f, env = 0.0f;
};

// Peak + RMS meter with ballistics, read by the GUI.
struct LevelMeter
{
    float peak = 0.0f;
    float ms = 0.0f;
    float rmsCoeff = 0.999f, peakDecay = 0.9995f;
    void setup (double sr)
    {
        rmsCoeff = float (std::exp (-1.0 / (sr * 0.3)));
        peakDecay = float (std::exp (-1.0 / (sr * 0.25)));
    }
    void push (float x)
    {
        float a = std::abs (x);
        peak = a > peak ? a : peak * peakDecay;
        ms = x * x + rmsCoeff * (ms - x * x);
    }
    float rms () const { return std::sqrt (std::max (ms, 0.0f)); }
    void reset () { peak = ms = 0.0f; }
};

} // namespace hf
