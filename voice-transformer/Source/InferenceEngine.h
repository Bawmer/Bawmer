#pragma once
#include "OfflineDsp.h"
#include <juce_core/juce_core.h>
#include <atomic>
#include <memory>

namespace voxmorph
{
/** Selectable targets. Each is also a model slot that can hold a path to an .onnx file. */
inline const juce::StringArray& presetNames()
{
    static const juce::StringArray names { "Studio Vocalist", "Warm Alto", "Trumpet", "Acoustic Guitar" };
    return names;
}
constexpr int kNumPresets = 4;

enum class Device { stub, cpu, cuda, tensorRt };

//==============================================================================
/** One loaded model (or the stub). This is THE extension point for real models: it knows nothing
    about RVC, So-VITS-SVC or DDSP. A pipeline that needs more than waveform-in/waveform-out
    (f0, content features, speaker ids...) becomes another subclass, returned from
    InferenceEngine::loadModel().

    Worker thread only. Blocking, allocating and throwing std::exception are all allowed. */
class InferenceBackend
{
public:
    virtual ~InferenceBackend() = default;

    /** Rate the backend wants to run at; 0 = whatever the take was recorded at. */
    virtual double getRequiredSampleRate() const { return 0.0; }
    virtual Device getDevice() const = 0;
    virtual juce::String getDescription() const = 0;

    /** out gets the same length as in, time-aligned. Returns false if progress cancelled it. */
    virtual bool process (const std::vector<float>& in, std::vector<float>& out,
                          double sampleRate, int preset, const ProgressFn& progress) = 0;
};

//==============================================================================
class InferenceEngine
{
public:
    enum class Outcome { ok, cancelled, failed };

    struct Status
    {
        bool probed = false;      ///< hardware check finished
        bool gpuReady = false;    ///< a test inference has actually run on the GPU
        juce::String gpuDetail;   ///< device name, or why there is no GPU
        Device device = Device::stub;
        juce::String model;       ///< loaded model file name, empty = stub
        juce::String error;       ///< last model or inference problem
    };

    InferenceEngine();
    ~InferenceEngine();

    // --- worker thread only ---------------------------------------------------------------------
    /** Runs a tiny CUDA inference to find out whether the GPU really works (once per process). */
    void probeHardware();

    /** Loads an .onnx model: TensorRT (if enabled), then CUDA, then CPU. On failure the stub stays
        active and getStatus().error says why. */
    bool loadModel (const juce::File& onnxFile);
    void unloadModel();

    /** Resamples to the model's rate, runs it in overlapping chunks and resamples back.
        If the model fails at run time the stub takes over; `usedBackend` says what produced the audio. */
    Outcome runInference (const std::vector<float>& in, double sampleRate, int preset,
                          std::vector<float>& out, juce::String& usedBackend, const ProgressFn& progress);

    // --- any non-realtime thread ----------------------------------------------------------------
    Status getStatus() const;

private:
    Outcome runBackend (InferenceBackend&, const std::vector<float>&, double, int, std::vector<float>&, const ProgressFn&);
    void setError (const juce::String&);

    std::unique_ptr<InferenceBackend> stub, model;
    juce::File modelFile;
    mutable juce::CriticalSection statusLock;
    Status status;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (InferenceEngine)
};
} // namespace voxmorph
