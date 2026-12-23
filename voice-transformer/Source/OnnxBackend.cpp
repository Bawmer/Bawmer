#include "OnnxBackend.h"

#if USE_ONNX_GPU

// The runtime is loaded by full path from the plugin's own folder instead of being linked. Windows 11
// has its own, usually older, onnxruntime.dll in System32, and a DAW may already have loaded
// another plugin's copy; the import library could bind to either. It also means that the plugin
// still opens, in stub mode, when the DLLs are missing.
#define ORT_API_MANUAL_INIT
#include <onnxruntime_cxx_api.h>
#include <onnxruntime_session_options_config_keys.h>

#if JUCE_WINDOWS
 #define WIN32_LEAN_AND_MEAN
 #define NOMINMAX
 #include <windows.h>
#else
 #include <dlfcn.h>
#endif

#if VOXMORPH_LINK_CUDA
 #include <cuda_runtime_api.h>
#endif

#ifndef VOXMORPH_TENSORRT
 #define VOXMORPH_TENSORRT 0
#endif

namespace voxmorph::onnx
{
namespace
{
void* loadRuntimeLibrary (const juce::File& folder)
{
   #if JUCE_WINDOWS
    const auto file = folder.getChildFile ("onnxruntime.dll");
    if (auto module = LoadLibraryExW (file.getFullPathName().toWideCharPointer(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH))
        return reinterpret_cast<void*> (GetProcAddress (module, "OrtGetApiBase"));
   #else
    const auto file = folder.getChildFile ("libonnxruntime.so.1");
    if (auto* module = dlopen (file.getFullPathName().toRawUTF8(), RTLD_NOW | RTLD_LOCAL))
        return dlsym (module, "OrtGetApiBase");
   #endif
    return nullptr;
}

/** Process-wide environment. Deliberately never unloaded: tearing CUDA down while a host unloads
    plugins is a well-known way to crash it. Throws if the runtime is unavailable. */
Ort::Env& environment()
{
    static Ort::Env* env = []
    {
        const auto folder = juce::File::getSpecialLocation (juce::File::currentExecutableFile).getParentDirectory();
        using GetApiBase = const OrtApiBase* (ORT_API_CALL*)();
        const auto getBase = reinterpret_cast<GetApiBase> (loadRuntimeLibrary (folder));
        if (getBase == nullptr)
            throw std::runtime_error (("ONNX Runtime could not be loaded from " + folder.getFullPathName()).toStdString());

        const auto* api = getBase()->GetApi (ORT_API_VERSION);
        if (api == nullptr)
            throw std::runtime_error (std::string ("ONNX Runtime is too old: ") + getBase()->GetVersionString());

        Ort::InitApi (api);
        return new Ort::Env (ORT_LOGGING_LEVEL_ERROR, "VoxMorph");
    }();
    return *env;
}

void appendCuda (Ort::SessionOptions& options)
{
    OrtCUDAProviderOptions cuda;
    cuda.device_id = 0;
    cuda.arena_extend_strategy = 1; // grow only as needed: the DAW shares this GPU
    cuda.cudnn_conv_algo_search = OrtCudnnConvAlgoSearchHeuristic; // exhaustive stalls the first run
    options.AppendExecutionProvider_CUDA (cuda);
}

void appendTensorRt (Ort::SessionOptions& options)
{
    // Hook: needs TensorRT installed. The first load of a model compiles an engine and can take minutes.
    OrtTensorRTProviderOptions trt {};
    trt.trt_max_partition_iterations = 3;
    trt.trt_min_subgraph_size = 5;
    trt.trt_max_workspace_size = (size_t) 2 << 30;
    trt.trt_fp16_enable = 1;
    options.AppendExecutionProvider_TensorRT (trt);
}

Ort::SessionOptions baseOptions()
{
    Ort::SessionOptions options;
    options.SetGraphOptimizationLevel (ORT_ENABLE_ALL);
    options.SetIntraOpNumThreads (juce::jmax (1, juce::SystemStats::getNumPhysicalCpus() / 2)); // leave cores to the DAW
    return options;
}

juce::String gpuName()
{
   #if VOXMORPH_LINK_CUDA
    cudaDeviceProp properties {};
    if (cudaGetDeviceProperties (&properties, 0) == cudaSuccess)
        return juce::String (properties.name) + ", " + juce::String ((int) (properties.totalGlobalMem >> 20)) + " MB";
   #endif
    return "CUDA device 0";
}

Ort::Session openSession (const juce::File& file, const Ort::SessionOptions& options)
{
   #if JUCE_WINDOWS
    return Ort::Session (environment(), file.getFullPathName().toWideCharPointer(), options);
   #else
    return Ort::Session (environment(), file.getFullPathName().toRawUTF8(), options);
   #endif
}

//==============================================================================
class WaveformBackend final : public InferenceBackend
{
public:
    explicit WaveformBackend (const juce::File& file) : name (file.getFileName())
    {
        environment(); // must come first: it initialises the API used below
        open (file);

        if (session.GetInputCount() != 1)
            throw std::runtime_error ("expected one waveform input, found " + std::to_string (session.GetInputCount())
                                      + ". This model needs its own InferenceBackend");
        const auto info = session.GetInputTypeInfo (0);
        if (info.GetONNXType() != ONNX_TYPE_TENSOR)
            throw std::runtime_error ("the input is not a tensor");
        const auto tensor = info.GetTensorTypeAndShapeInfo();
        if (tensor.GetElementType() != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT)
            throw std::runtime_error ("the input is not float32");

        shape = tensor.GetShape();
        if (shape.empty() || shape.size() > 3)
            throw std::runtime_error ("the input must be [N], [1,N] or [1,1,N]");
        for (size_t i = 0; i + 1 < shape.size(); ++i)
        {
            if (shape[i] > 1)
                throw std::runtime_error ("the input must be [N], [1,N] or [1,1,N]: it looks like a feature model");
            shape[i] = 1;
        }

        Ort::AllocatorWithDefaultOptions allocator;
        inputName  = session.GetInputNameAllocated (0, allocator).get();
        outputName = session.GetOutputNameAllocated (0, allocator).get();

        sampleRate = juce::jlimit (8000.0, 192000.0, metadata ("sample_rate", 48000.0));
        chunk = shape.back() > 0 ? (int) juce::jmin (shape.back(), (int64_t) 1 << 26)
                                 : (int) juce::jlimit (256.0, 120.0 * sampleRate, metadata ("chunk_samples", 2.0 * sampleRate));
        overlap = (int) juce::jlimit (0.0, chunk / 2.0, metadata ("overlap_samples", chunk / 8.0));
        shape.back() = chunk;
    }

    double getRequiredSampleRate() const override { return sampleRate; }
    Device getDevice() const override { return device; }
    juce::String getDescription() const override
    {
        return name + (device == Device::tensorRt ? " (TensorRT)" : device == Device::cuda ? " (CUDA)" : " (CPU)");
    }

    bool process (const std::vector<float>& in, std::vector<float>& out, double, int, const ProgressFn& progress) override
    {
        const auto memory = Ort::MemoryInfo::CreateCpu (OrtArenaAllocator, OrtMemTypeDefault);
        const char* inputs[] { inputName.c_str() };
        const char* outputs[] { outputName.c_str() };

        return overlapAdd (in, out, chunk, overlap, [&] (const float* chunkIn, float* chunkOut)
        {
            auto input = Ort::Value::CreateTensor<float> (memory, const_cast<float*> (chunkIn), (size_t) chunk, shape.data(), shape.size());
            auto result = session.Run (Ort::RunOptions { nullptr }, inputs, &input, 1, outputs, 1);
            const auto info = result.front().GetTensorTypeAndShapeInfo();
            if (info.GetElementType() != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT || info.GetElementCount() != (size_t) chunk)
                throw std::runtime_error ("the output must be float32 and as long as the input");
            std::copy_n (result.front().GetTensorData<float>(), chunk, chunkOut);
        }, progress);
    }

private:
    void open (const juce::File& file)
    {
        const auto attempt = [&] (Device target)
        {
            try
            {
                auto options = baseOptions();
                if (target == Device::tensorRt) appendTensorRt (options);
                if (target != Device::cpu)      appendCuda (options);
                session = openSession (file, options);
                device = target;
                return true;
            }
            catch (const std::exception&)
            {
                if (target == Device::cpu)
                    throw; // the model itself is the problem
                return false;
            }
        };

        if (probeGpu().ready && ((VOXMORPH_TENSORRT && attempt (Device::tensorRt)) || attempt (Device::cuda)))
            return;
        attempt (Device::cpu);
    }

    double metadata (const char* key, double fallback)
    {
        Ort::AllocatorWithDefaultOptions allocator;
        const auto value = session.GetModelMetadata().LookupCustomMetadataMapAllocated (key, allocator);
        const double number = value != nullptr ? juce::String (value.get()).getDoubleValue() : 0.0;
        return number > 0.0 ? number : fallback;
    }

    juce::String name;
    Ort::Session session { nullptr };
    Device device = Device::cpu;
    std::vector<int64_t> shape;
    std::string inputName, outputName;
    double sampleRate = 48000.0;
    int chunk = 0, overlap = 0;
};
} // namespace

GpuProbe probeGpu()
{
    static const GpuProbe result = []
    {
        // y = Conv (x, 2), float[1,1,8]: a convolution, so that cuDNN is tested too. Written by tests/make_test_models.py --probe.
        static constexpr unsigned char tinyModel[] {
#include "ProbeModel.inc"
        };
        try
        {
            auto& env = environment();
           #if JUCE_WINDOWS
            // The CUDA provider delay-loads cuDNN: without it, the first convolution would raise a
            // structured exception that C++ cannot catch, and take the DAW down.
            if (LoadLibraryW (L"cudnn64_9.dll") == nullptr)
                return GpuProbe { false, "cuDNN 9 (cudnn64_9.dll) is not on the PATH" };
           #endif
            Ort::SessionOptions options;
            appendCuda (options); // fails here if the CUDA or cuDNN DLLs are not on the PATH
            options.AddConfigEntry (kOrtSessionOptionsDisableCPUEPFallback, "1");
            Ort::Session session (env, tinyModel, sizeof (tinyModel), options);

            float x[8] { 1.0f, 2.0f, 3.0f, 4.0f, 5.0f, 6.0f, 7.0f, 8.0f };
            const int64_t shape[] { 1, 1, 8 };
            const auto memory = Ort::MemoryInfo::CreateCpu (OrtArenaAllocator, OrtMemTypeDefault);
            auto input = Ort::Value::CreateTensor<float> (memory, x, 8, shape, 3);
            const char* in[] { "x" };
            const char* out[] { "y" };
            auto y = session.Run (Ort::RunOptions { nullptr }, in, &input, 1, out, 1);
            if (y.front().GetTensorData<float>()[7] == 16.0f)
                return GpuProbe { true, gpuName() };
            return GpuProbe { false, "The GPU test inference returned a wrong result" };
        }
        catch (const std::exception& e)
        {
            return GpuProbe { false, juce::String::fromUTF8 (e.what()) };
        }
    }();
    return result;
}

std::unique_ptr<InferenceBackend> createWaveformBackend (const juce::File& file)
{
    return std::make_unique<WaveformBackend> (file);
}
} // namespace voxmorph::onnx

#endif // USE_ONNX_GPU
