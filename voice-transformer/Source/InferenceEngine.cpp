#include "InferenceEngine.h"
#include "OnnxBackend.h"
#include "StubBackend.h"

namespace voxmorph
{
InferenceEngine::InferenceEngine() : stub (std::make_unique<StubBackend>())
{
   #if ! USE_ONNX_GPU
    status.probed = true;
    status.gpuDetail = "Built without USE_ONNX_GPU: models are remembered but not run";
   #endif
}

InferenceEngine::~InferenceEngine() = default;

InferenceEngine::Status InferenceEngine::getStatus() const
{
    const juce::ScopedLock sl (statusLock);
    return status;
}

void InferenceEngine::setError (const juce::String& message)
{
    const juce::ScopedLock sl (statusLock);
    status.error = message;
}

void InferenceEngine::probeHardware()
{
   #if USE_ONNX_GPU
    const auto result = onnx::probeGpu();
    const juce::ScopedLock sl (statusLock);
    status.probed = true;
    status.gpuReady = result.ready;
    status.gpuDetail = result.detail;
   #endif
}

void InferenceEngine::unloadModel()
{
    model.reset();
    modelFile = juce::File();
    const juce::ScopedLock sl (statusLock);
    status.device = Device::stub;
    status.model.clear();
    status.error.clear();
}

bool InferenceEngine::loadModel (const juce::File& file)
{
    if (model != nullptr && file == modelFile)
        return true;

    unloadModel();

   #if USE_ONNX_GPU
    if (! file.existsAsFile())
    {
        setError ("Model file not found: " + file.getFullPathName());
        return false;
    }
    try
    {
        // Real pipelines plug in here: look at the file (or a sidecar .json) and return another
        // InferenceBackend subclass for RVC, So-VITS-SVC, DDSP...
        model = onnx::createWaveformBackend (file);
        modelFile = file;
        const juce::ScopedLock sl (statusLock);
        status.device = model->getDevice();
        status.model = file.getFileName();
        return true;
    }
    catch (const std::exception& e)
    {
        setError ("Could not load " + file.getFileName() + ": " + juce::String::fromUTF8 (e.what()));
    }
   #else
    setError (file.getFileName() + " is stored in this slot but inactive: this build only has the stub");
   #endif
    return false;
}

InferenceEngine::Outcome InferenceEngine::runBackend (InferenceBackend& backend, const std::vector<float>& in, double sampleRate,
                                                      int preset, std::vector<float>& out, const ProgressFn& progress)
{
    const double wanted = backend.getRequiredSampleRate();
    const double rate = wanted > 0.0 ? wanted : sampleRate;
    const bool converts = std::abs (rate - sampleRate) > 1.0e-6;
    const auto part = [&] (float from, float to) -> ProgressFn
    {
        return [&progress, from, to] (float p) { return ! progress || progress (from + (to - from) * p); };
    };

    const auto source = resample (in, sampleRate, rate, part (0.0f, 0.1f));
    if (source.empty() && ! in.empty())
        return Outcome::cancelled;

    std::vector<float> processed;
    if (! backend.process (source, processed, rate, preset, part (converts ? 0.1f : 0.0f, converts ? 0.9f : 1.0f)))
        return Outcome::cancelled;

    out = resample (processed, rate, sampleRate, part (0.9f, 1.0f));
    if (out.empty() && ! in.empty())
        return Outcome::cancelled;

    out.resize (in.size(), 0.0f);
    for (auto& s : out) // a broken model must never send NaN or full-scale garbage to the DAW
        s = std::isfinite (s) ? juce::jlimit (-4.0f, 4.0f, s) : 0.0f;
    return Outcome::ok;
}

InferenceEngine::Outcome InferenceEngine::runInference (const std::vector<float>& in, double sampleRate, int preset,
                                                        std::vector<float>& out, juce::String& usedBackend,
                                                        const ProgressFn& progress)
{
    if (model != nullptr)
    {
        try
        {
            usedBackend = model->getDescription();
            return runBackend (*model, in, sampleRate, preset, out, progress);
        }
        catch (const std::exception& e)
        {
            setError ("Model failed, used the stub instead: " + juce::String::fromUTF8 (e.what()));
        }
    }
    try
    {
        usedBackend = stub->getDescription();
        return runBackend (*stub, in, sampleRate, preset, out, progress);
    }
    catch (const std::exception& e) // out of memory on a huge take
    {
        setError ("Processing failed: " + juce::String::fromUTF8 (e.what()));
    }
    return Outcome::failed;
}
} // namespace voxmorph
