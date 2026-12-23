#include "StubBackend.h"

namespace voxmorph
{
namespace
{
/** RBJ peaking EQ. */
struct Peak
{
    Peak (double sampleRate, double hz, double gainDb, double q)
    {
        const double a = std::pow (10.0, gainDb / 40.0), w = 2.0 * kPi * std::min (hz, sampleRate * 0.45) / sampleRate;
        const double alpha = std::sin (w) / (2.0 * q), a0 = 1.0 + alpha / a;
        b0 = (1.0 + alpha * a) / a0;
        b1 = -2.0 * std::cos (w) / a0;
        b2 = (1.0 - alpha * a) / a0;
        a2 = (1.0 - alpha / a) / a0;
    }
    double process (double x) noexcept
    {
        const double y = b0 * x + z1;
        z1 = b1 * (x - y) + z2;
        z2 = b2 * x - a2 * y;
        return y;
    }
    double b0, b1, b2, a2, z1 = 0.0, z2 = 0.0;
};

struct Flavour
{
    float semitones, drive, lowGain, highGain;
    float hz1, db1, hz2, db2;
    float body; // feedback of a short resonator
};

constexpr Flavour flavours[kNumPresets] {
    //  st    drive  low    high   formant 1      formant 2      body
    {  0.0f,  1.4f,  0.9f,  1.2f,  300.0f, -2.0f, 3500.0f, 3.0f, 0.0f  }, // Studio Vocalist
    { -3.0f,  1.6f,  1.3f,  0.7f,  450.0f,  4.0f, 2600.0f,-3.0f, 0.0f  }, // Warm Alto
    {  0.0f,  6.0f,  0.5f,  1.1f, 1200.0f,  9.0f, 2300.0f, 6.0f, 0.0f  }, // Trumpet
    {  0.0f,  1.2f,  0.8f,  1.1f,  110.0f,  5.0f, 2800.0f, 4.0f, 0.55f }, // Acoustic Guitar
};
} // namespace

bool StubBackend::process (const std::vector<float>& in, std::vector<float>& out,
                           double sampleRate, int preset, const ProgressFn& progress)
{
    const auto& f = flavours[juce::jlimit (0, kNumPresets - 1, preset)];
    TimelinePitchShifter shifter;
    shifter.prepare (sampleRate);
    TiltFilter tilt;
    tilt.prepare (sampleRate);
    Peak formant1 (sampleRate, f.hz1, f.db1, 1.2), formant2 (sampleRate, f.hz2, f.db2, 1.5);
    std::vector<float> body ((size_t) std::max (1.0, sampleRate / 196.0), 0.0f);

    const double pitch = std::pow (2.0, f.semitones / 12.0);
    const float driveTrim = 1.0f / std::sqrt (f.drive);
    const auto length = (int) in.size();
    out.resize (in.size());

    for (int i = 0; i < length; ++i)
    {
        if ((i & 0x3fff) == 0 && progress && ! progress ((float) i / (float) length))
            return false;

        float s = shifter.next (in.data(), length, (double) i, 1.0, pitch);
        s = std::tanh (s * f.drive) * driveTrim;
        s = tilt.process (s, f.lowGain, f.highGain);
        s = (float) formant2.process (formant1.process (s));

        auto& b = body[(size_t) i % body.size()];
        b = s + f.body * b;
        s += f.body * (b - s);
        out[(size_t) i] = std::tanh (0.8f * s);
    }
    return true;
}
} // namespace voxmorph
