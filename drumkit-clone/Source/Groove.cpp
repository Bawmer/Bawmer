#include "Groove.h"

namespace dkc
{
bool Groove::isEmpty() const
{
    for (auto& row : velocity)
        for (int s = 0; s < length; ++s)
            if (row[(size_t) s] > 0) return false;
    return true;
}

double Groove::stepStart (int step, float swing)
{
    const double push = (juce::jlimit (0.5f, 0.75f, swing) - 0.5) * 0.5;   // odd 16th delay, in quarter notes
    return step * 0.25 + ((step & 1) ? push : 0.0);
}

double Groove::stepLength (int step, float swing)
{
    const double push = (juce::jlimit (0.5f, 0.75f, swing) - 0.5) * 0.5;
    return (step & 1) ? 0.25 - push : 0.25 + push;
}

juce::String Groove::toString() const
{
    // "L:<len>;<pad>:<step>.<vel>.<roll>,..." - only the steps that are on
    juce::String s ("L:" + juce::String (length));
    for (int pad = 0; pad < kMaxPads; ++pad)
        for (int st = 0; st < length; ++st)
            if (isOn (pad, st))
                s << ";" << pad << ":" << st << "." << (int) velocity[(size_t) pad][(size_t) st] << "." << repeats (pad, st);
    return s;
}

Groove Groove::fromString (const juce::String& text)
{
    Groove g;
    for (auto& token : juce::StringArray::fromTokens (text, ";", {}))
    {
        if (token.startsWith ("L:"))
        {
            g.length = token.substring (2).getIntValue() == 32 ? 32 : 16;
            continue;
        }
        const int pad = token.upToFirstOccurrenceOf (":", false, false).getIntValue();
        auto parts = juce::StringArray::fromTokens (token.fromFirstOccurrenceOf (":", false, false), ".", {});
        if (parts.size() < 2) continue;
        const int st = parts[0].getIntValue();
        if (! juce::isPositiveAndBelow (pad, kMaxPads) || ! juce::isPositiveAndBelow (st, maxSteps)) continue;
        g.velocity[(size_t) pad][(size_t) st] = (uint8_t) juce::jlimit (0, 127, parts[1].getIntValue());
        g.roll[(size_t) pad][(size_t) st] = (uint8_t) juce::jlimit (1, 4, parts.size() > 2 ? parts[2].getIntValue() : 1);
    }
    return g;
}

//==============================================================================
Groove GrooveMaker::fromKit (const Kit& kit, double bpm, int length)
{
    Groove g;
    g.length = length == 32 ? 32 : 16;
    const double stepsPerSecond = juce::jlimit (20.0, 400.0, bpm) / 60.0 * 4.0;
    for (auto& h : kit.hits)
    {
        if (! juce::isPositiveAndBelow (h.pad, (int) kit.pads.size()))
            continue;
        const auto step = (juce::int64) std::llround (h.seconds * stepsPerSecond);
        if (step < 0 || step >= g.length)
            continue;       // the first bar(s) of the loop
        auto& v = g.velocity[(size_t) h.pad][(size_t) step];
        v = (uint8_t) juce::jmax ((int) v, juce::jlimit (1, 127, (int) std::lround (h.velocity * 127.0f)));
        g.roll[(size_t) h.pad][(size_t) step] = 1;
    }
    return g;
}

namespace
{
// how likely each 16th of a bar is to be played, per kind of drum
const float kKick[16]    = { 1.00f, 0.00f, 0.12f, 0.22f, 0.08f, 0.00f, 0.30f, 0.18f, 0.55f, 0.08f, 0.40f, 0.22f, 0.08f, 0.04f, 0.28f, 0.15f };
const float kSnare[16]   = { 0.00f, 0.06f, 0.08f, 0.10f, 1.00f, 0.06f, 0.10f, 0.14f, 0.02f, 0.10f, 0.08f, 0.14f, 1.00f, 0.08f, 0.12f, 0.20f };
const float kHat[16]     = { 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f, 0.95f, 0.40f };
const float kOpenHat[16] = { 0.00f, 0.00f, 0.30f, 0.00f, 0.00f, 0.00f, 0.15f, 0.00f, 0.00f, 0.00f, 0.30f, 0.00f, 0.00f, 0.00f, 0.25f, 0.05f };
const float kTom[16]     = { 0.00f, 0.00f, 0.02f, 0.00f, 0.00f, 0.00f, 0.03f, 0.00f, 0.00f, 0.00f, 0.03f, 0.00f, 0.20f, 0.25f, 0.30f, 0.35f };
const float kPerc[16]    = { 0.05f, 0.10f, 0.15f, 0.20f, 0.05f, 0.15f, 0.20f, 0.12f, 0.05f, 0.10f, 0.18f, 0.20f, 0.05f, 0.15f, 0.20f, 0.12f };
const float kCymbal[16]  = { 0.50f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f, 0.00f };

const float* weightsFor (int type)
{
    switch (type)
    {
        case Kick: return kKick;
        case Snare: case Clap: return kSnare;
        case Hat: return kHat;
        case OpenHat: return kOpenHat;
        case Tom: return kTom;
        case Cymbal: return kCymbal;
        default: return kPerc;
    }
}

bool isAnchor (int type, int stepInBar)
{
    if (type == Kick) return stepInBar == 0;
    if (type == Snare || type == Clap) return stepInBar == 4 || stepInBar == 12;
    return false;
}
} // namespace

Groove GrooveMaker::roll (const Kit& kit, const Groove& base, float variation, float rolls, juce::int64 seed)
{
    variation = juce::jlimit (0.0f, 1.0f, variation);
    rolls = juce::jlimit (0.0f, 1.0f, rolls);
    juce::Random rng (seed);
    Groove g;
    g.length = base.length;
    const int numPads = juce::jmin (kMaxPads, (int) kit.pads.size());
    const int bars = g.length / 16;

    // which pad is the main one of its kind (Kick 2 plays less than Kick 1)
    std::array<int, numPadTypes> seen {};
    for (int pad = 0; pad < numPads; ++pad)
    {
        const int type = kit.pads[(size_t) pad].type;
        const int rank = seen[(size_t) type]++;
        const float* w = weightsFor (type);

        // keep the source's density: busy hats stay busy, sparse percussion stays sparse
        float expected = 0.0f;
        int had = 0;
        for (int s = 0; s < g.length; ++s)
        {
            expected += w[s % 16];
            had += base.isOn (pad, s) ? 1 : 0;
        }
        const float density = had > 0 ? juce::jlimit (0.4f, 1.6f, (float) had / juce::jmax (0.5f, expected)) : (rank == 0 ? 0.7f : 0.3f);
        const float rankScale = rank == 0 ? 1.0f : 0.45f;

        for (int s = 0; s < g.length; ++s)
        {
            const int inBar = s % 16;
            const bool lastBar = s / 16 == bars - 1;
            const bool anchor = rank == 0 && isAnchor (type, inBar);
            const bool was = base.isOn (pad, s);
            float p = w[inBar] * density * rankScale;
            if ((type == Tom || type == Perc) && ! lastBar)
                p *= 0.5f;                                        // fills go at the end of the phrase
            if (type == Cymbal && s >= 16)
                p *= 0.1f;

            bool on;
            if (anchor)
                on = true;                                        // the backbone stays
            else if (was)
                on = rng.nextFloat() > variation * 0.75f;         // keep most of what was there
            else
                on = rng.nextFloat() < variation * juce::jmin (1.0f, p);

            if (! on) continue;

            int v;
            if (was && rng.nextFloat() > variation)
                v = base.velocity[(size_t) pad][(size_t) s];
            else
            {
                const bool onBeat = inBar % 4 == 0, onEighth = inBar % 2 == 0;
                if ((type == Snare || type == Clap) && ! anchor)
                    v = 28 + rng.nextInt (28);                     // ghost notes
                else if (onBeat)
                    v = 104 + rng.nextInt (20);
                else if (onEighth)
                    v = 84 + rng.nextInt (18);
                else
                    v = 60 + rng.nextInt (22);
            }
            g.velocity[(size_t) pad][(size_t) s] = (uint8_t) juce::jlimit (1, 127, v);
            g.roll[(size_t) pad][(size_t) s] = 1;
        }
    }

    // an open hat chokes the closed one on the same step
    for (int a = 0; a < numPads; ++a)
        if (kit.pads[(size_t) a].type == OpenHat)
            for (int b = 0; b < numPads; ++b)
                if (kit.pads[(size_t) b].type == Hat)
                    for (int s = 0; s < g.length; ++s)
                        if (g.isOn (a, s)) g.velocity[(size_t) b][(size_t) s] = 0;

    // drum rolls
    if (rolls > 0.0f)
    {
        for (int pad = 0; pad < numPads; ++pad)
        {
            const int type = kit.pads[(size_t) pad].type;
            if (type == Snare || type == Clap || type == Tom)
            {
                // a crescendo roll into the next loop
                if (rng.nextFloat() < rolls * (type == Tom ? 0.5f : 0.85f))
                {
                    const int span = 2 + rng.nextInt (3);          // last 2-4 steps
                    for (int i = 0; i < span; ++i)
                    {
                        const int s = g.length - span + i;
                        g.velocity[(size_t) pad][(size_t) s] = (uint8_t) juce::jlimit (1, 127, 60 + (60 * (i + 1)) / span);
                        g.roll[(size_t) pad][(size_t) s] = (uint8_t) juce::jlimit (2, 4, 2 + (i * 3) / span);
                    }
                }
            }
            else if (type == Hat)
            {
                for (int s = 0; s < g.length; ++s)
                    if (g.isOn (pad, s) && (s & 1) && rng.nextFloat() < rolls * 0.3f)
                        g.roll[(size_t) pad][(size_t) s] = (uint8_t) (rng.nextFloat() < 0.6f ? 2 : 3);
            }
            else if (type == Kick)
            {
                for (int s = 0; s < g.length; ++s)
                    if (g.isOn (pad, s) && s % 4 != 0 && rng.nextFloat() < rolls * 0.12f)
                        g.roll[(size_t) pad][(size_t) s] = 2;
            }
        }
    }
    return g;
}

//==============================================================================
juce::MidiMessageSequence GrooveMaker::padSequence (const Kit& kit, const Groove& groove, int pad, const MidiOptions& options)
{
    constexpr int ppq = MidiExport::ticksPerQuarter;
    const int note = MidiExport::noteFor (kit, pad, options.noteMap);
    std::vector<Groove::Hit> hits;
    groove.forEachHit (options.swing, [&] (const Groove::Hit& h) { if (h.pad == pad) hits.push_back (h); });
    std::sort (hits.begin(), hits.end(), [] (auto& a, auto& b) { return a.ppq < b.ppq; });

    juce::MidiMessageSequence seq;
    const int loopEnd = (int) std::lround (groove.loopLengthPpq() * ppq);
    for (size_t i = 0; i < hits.size(); ++i)
    {
        const int tick = (int) std::lround (hits[i].ppq * ppq);
        int length = ppq / 8;
        if (i + 1 < hits.size())
            length = juce::jmin (length, (int) std::lround (hits[i + 1].ppq * ppq) - tick - 1);
        length = juce::jmax (1, juce::jmin (length, loopEnd - tick - 1));     // notes end inside the loop
        seq.addEvent (juce::MidiMessage::noteOn (10, note, (juce::uint8) juce::jlimit (1, 127, (int) std::lround (hits[i].velocity * 127.0f))), tick);
        seq.addEvent (juce::MidiMessage::noteOff (10, note), tick + length);
    }
    seq.updateMatchedPairs();
    return seq;
}

juce::StringArray GrooveMaker::writeForDrag (const Kit& kit, const Groove& groove, const MidiOptions& options, const juce::File& folder)
{
    juce::StringArray written;
    if (kit.pads.empty() || ! folder.createDirectory())
        return written;

    auto header = [&] (const juce::String& name)
    {
        juce::MidiMessageSequence seq;
        seq.addEvent (juce::MidiMessage::textMetaEvent (3, name), 0.0);
        seq.addEvent (juce::MidiMessage::tempoMetaEvent ((int) std::lround (60.0e6 / juce::jlimit (20.0, 400.0, options.bpm))), 0.0);
        seq.addEvent (juce::MidiMessage::timeSignatureMetaEvent (4, 4), 0.0);
        return seq;
    };
    // the loop ends exactly at its length, so DAWs loop it cleanly
    auto endMarker = [&] (juce::MidiMessageSequence& seq)
    {
        seq.addEvent (juce::MidiMessage::endOfTrack(), groove.loopLengthPpq() * MidiExport::ticksPerQuarter);
    };

    if (options.layout == MidiOptions::multiTrackFile)
    {
        juce::MidiFile file;
        file.setTicksPerQuarterNote (MidiExport::ticksPerQuarter);
        auto conductor = header ("Groove");
        endMarker (conductor);
        file.addTrack (conductor);
        for (int pad = 0; pad < (int) kit.pads.size(); ++pad)
        {
            juce::MidiMessageSequence track;
            track.addEvent (juce::MidiMessage::textMetaEvent (3, kit.pads[(size_t) pad].name), 0.0);
            track.addSequence (padSequence (kit, groove, pad, options), 0.0);
            endMarker (track);
            track.updateMatchedPairs();
            file.addTrack (track);
        }
        const auto f = folder.getChildFile ("Groove.mid");
        if (MidiExport::write (file, f))
            written.add (f.getFullPathName());
        return written;
    }

    for (int pad = 0; pad < (int) kit.pads.size(); ++pad)
    {
        auto seq = padSequence (kit, groove, pad, options);
        if (seq.getNumEvents() == 0)
            continue;       // drums the groove doesn't use don't get an empty track
        juce::MidiFile file;
        file.setTicksPerQuarterNote (MidiExport::ticksPerQuarter);
        auto track = header (kit.pads[(size_t) pad].name);
        track.addSequence (seq, 0.0);
        endMarker (track);
        track.updateMatchedPairs();
        file.addTrack (track);
        const auto f = folder.getChildFile (juce::File::createLegalFileName (kit.pads[(size_t) pad].name) + ".mid");
        if (! MidiExport::write (file, f))
            return {};
        written.add (f.getFullPathName());
    }
    return written;
}
}
