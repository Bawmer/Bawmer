#pragma once
#include "InferenceEngine.h"

/** ONNX Runtime backend. Compiled only when the USE_ONNX_GPU CMake option is on. */
namespace voxmorph::onnx
{
struct GpuProbe { bool ready = false; juce::String detail; };

/** Loads the runtime and runs a tiny model with CPU fallback forbidden. Cached per process. */
GpuProbe probeGpu();

/** Generic waveform-to-waveform model; the contract is in README.md. Throws std::exception. */
std::unique_ptr<InferenceBackend> createWaveformBackend (const juce::File&);
} // namespace voxmorph::onnx
