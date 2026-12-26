#pragma once
#include "InferenceEngine.h"

namespace voxmorph
{
/** Placeholder DSP so the whole plugin works before any model exists: pitch shift, saturation and
    fixed filters per preset. It hints at the target; it is not a voice or instrument conversion. */
class StubBackend final : public InferenceBackend
{
public:
    Device getDevice() const override { return Device::stub; }
    juce::String getDescription() const override { return "Stub DSP"; }
    bool process (const std::vector<float>& in, std::vector<float>& out,
                  double sampleRate, int preset, const ProgressFn& progress) override;
};
} // namespace voxmorph
