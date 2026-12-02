// HarmonyForge — binary state format shared by processor (component state) and controller.
//
// little endian: char[4] "HFS1", int32 version, uint32 seed, int32 count, count x {uint32 id,
// double plain}. Unknown IDs are skipped and missing IDs keep their defaults, so older and
// newer versions load each other's states.
#pragma once

#include "../common/Params.h"
#include "base/source/fstreamer.h"
#include "pluginterfaces/base/ibstream.h"

namespace hf {

constexpr Steinberg::int32 kStateVersion = 1;

inline bool writeState (Steinberg::IBStream* stream, const ParamSnapshot& s, uint32_t seed)
{
    if (!stream)
        return false;
    Steinberg::IBStreamer w (stream, kLittleEndian);
    const char magic[4] = {'H', 'F', 'S', '1'};
    if (w.writeRaw (magic, 4) != 4)
        return false;
    w.writeInt32 (kStateVersion);
    w.writeInt32u (seed);
    int32_t count = 0;
    for (const auto& d : paramTable ())
        if (!(d.flags & kFlagProgramChange))
            ++count;
    w.writeInt32 (count);
    for (const auto& d : paramTable ())
    {
        if (d.flags & kFlagProgramChange)
            continue;
        w.writeInt32u (d.id);
        if (!w.writeDouble (s.get (d.id)))
            return false;
    }
    return true;
}

inline bool readState (Steinberg::IBStream* stream, ParamSnapshot& s, uint32_t& seed)
{
    if (!stream)
        return false;
    Steinberg::IBStreamer r (stream, kLittleEndian);
    char magic[4] {};
    if (r.readRaw (magic, 4) != 4 || magic[0] != 'H' || magic[1] != 'F' || magic[2] != 'S' || magic[3] != '1')
        return false;
    Steinberg::int32 version = 0, count = 0;
    Steinberg::uint32 sd = 0;
    if (!r.readInt32 (version) || version < 1 || !r.readInt32u (sd) || !r.readInt32 (count))
        return false;
    if (count < 0 || count > 4096)
        return false;
    ParamSnapshot tmp; // defaults for anything not in the stream
    for (Steinberg::int32 i = 0; i < count; ++i)
    {
        Steinberg::uint32 id = 0;
        double v = 0.0;
        if (!r.readInt32u (id) || !r.readDouble (v))
            return false;
        if (findParam (id) && std::isfinite (v))
            tmp.set (id, v);
    }
    tmp.values[kProgram] = s.values[kProgram];
    s = tmp;
    seed = sd;
    return true;
}

} // namespace hf
