// HarmonyForge — wet-bus processors: low/high cut, de-esser, stereo width and a small
// algorithmic reverb (parallel combs + series all-passes, no impulse responses).
#pragma once

#include "DspCommon.h"

#include <array>

namespace hf {

// Split-band de-esser: the high band above `freq` is turned down when the sidechain
// (high-passed mono sum) exceeds the threshold. Out = x - hp * (1 - g), so with no gain
// reduction the signal passes bit-exact.
class DeEsser
{
public:
    void prepare (double sampleRate)
    {
        sr = sampleRate;
        sc.setup (sr, Svf::Type::HighPass);
        for (auto& f : split)
            f.setup (sr, Svf::Type::HighPass);
        env.setup (sr, 0.8, 70.0);
        setFrequency (6500.0);
        reset ();
    }
    void setFrequency (double f)
    {
        sc.set (f, 0.9);
        for (auto& s : split)
            s.set (f, 0.7071);
    }
    void setThreshold (float db)
    {
        threshDb = db;
        threshLin = dbToGain (db) / 1.414f;
    }
    void reset ()
    {
        sc.reset ();
        for (auto& f : split)
            f.reset ();
        env.reset ();
        grDb = 0.0f;
    }
    void process (float& l, float& r)
    {
        const float s = sc.process (0.5f * (l + r));
        const float e = env.process (s);
        const float hl = split[0].process (l), hr = split[1].process (r);
        if (e <= threshLin)
        {
            grDb = 0.0f; // below threshold: no gain computer work (the common case)
            return;
        }
        const float over = gainToDb (e * 1.414f) - threshDb;
        const float gr = std::min (over * 0.75f, 18.0f); // 4:1 above threshold
        grDb = gr;
        const float g = dbToGain (-gr);
        l -= hl * (1.0f - g);
        r -= hr * (1.0f - g);
    }
    float gainReductionDb () const { return grDb; }

private:
    double sr = 48000.0;
    Svf sc;
    std::array<Svf, 2> split;
    EnvFollower env;
    float threshDb = -24.0f, threshLin = 0.0447f, grDb = 0.0f;
};

class Reverb
{
public:
    void prepare (double sampleRate)
    {
        sr = sampleRate;
        const double scale = sr / 44100.0;
        static const int combT[kCombs] = {1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617};
        static const int apT[kAps] = {556, 441, 341, 225};
        size_t total = 0;
        for (int c = 0; c < 2; ++c)
        {
            const int spread = c == 0 ? 0 : 23;
            for (int i = 0; i < kCombs; ++i)
                total += size_t (combs[c][i].len = std::max (1, int ((combT[i] + spread) * scale)));
            for (int i = 0; i < kAps; ++i)
                total += size_t (aps[c][i].len = std::max (1, int ((apT[i] + spread) * scale)));
        }
        memory.assign (total, 0.0f);
        float* p = memory.data ();
        for (int c = 0; c < 2; ++c)
        {
            for (auto& cb : combs[c])
                cb.buf = p, p += cb.len;
            for (auto& ap : aps[c])
                ap.buf = p, p += ap.len;
        }
        pre.prepare (int (sr * 0.105) + 4);
        setParams (1.6f, 0.5f, 20.0f);
        reset ();
    }
    void reset ()
    {
        std::fill (memory.begin (), memory.end (), 0.0f);
        for (int c = 0; c < 2; ++c)
        {
            for (auto& cb : combs[c])
                cb.pos = 0, cb.filt = 0.0f;
            for (auto& ap : aps[c])
                ap.pos = 0;
        }
        pre.reset ();
        silentSamples = 0;
    }
    void setParams (float decaySec, float tone, float predelayMs)
    {
        for (int c = 0; c < 2; ++c)
            for (auto& cb : combs[c])
                cb.fb = float (std::pow (10.0, -3.0 * (cb.len / sr) / std::max (0.1f, decaySec)));
        damp = 0.05f + 0.55f * (1.0f - std::clamp (tone, 0.0f, 1.0f));
        preSamples = float (std::clamp (predelayMs, 0.0f, 100.0f) * 0.001 * sr);
        tailSamples = int (sr * (decaySec * 1.2 + 0.2));
    }
    // returns false (and zero output) once the tail has fully decayed with silent input
    bool process (float inL, float inR, float& outL, float& outR)
    {
        const float in = (inL + inR) * 0.5f;
        if (in == 0.0f)
        {
            if (silentSamples > tailSamples)
            {
                pre.push (0.0f);
                outL = outR = 0.0f;
                return false;
            }
            ++silentSamples;
        }
        else
            silentSamples = 0;
        pre.push (in);
        const float x = pre.read (preSamples) * 0.03f;
        const float d0 = 1.0f - damp, d1 = damp;
        float o[2];
        for (int c = 0; c < 2; ++c)
        {
            float acc = 0.0f;
            for (auto& cb : combs[c])
            {
                const float y = cb.buf[cb.pos];
                cb.filt = flushDenormal (y * d0 + cb.filt * d1);
                cb.buf[cb.pos] = x + cb.filt * cb.fb;
                if (++cb.pos >= cb.len)
                    cb.pos = 0;
                acc += y;
            }
            for (auto& ap : aps[c])
            {
                const float b = ap.buf[ap.pos];
                ap.buf[ap.pos] = flushDenormal (acc + b * 0.5f);
                if (++ap.pos >= ap.len)
                    ap.pos = 0;
                acc = b - acc;
            }
            o[c] = acc;
        }
        outL = o[0];
        outR = o[1];
        return true;
    }

private:
    static constexpr int kCombs = 8, kAps = 4;
    struct Comb
    {
        float* buf = nullptr;
        int len = 1, pos = 0;
        float fb = 0.0f, filt = 0.0f;
    };
    struct AllPass
    {
        float* buf = nullptr;
        int len = 1, pos = 0;
    };
    double sr = 48000.0;
    std::vector<float> memory;
    Comb combs[2][kCombs];
    AllPass aps[2][kAps];
    float damp = 0.3f, preSamples = 0.0f;
    int tailSamples = 0, silentSamples = 0;
    DelayLine pre;
};

} // namespace hf
