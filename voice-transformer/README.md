# VoxMorph: capture-and-process voice transformer

A Windows 11 x64 VST3 and Standalone plugin, in C++17 with JUCE 9. It captures a dry vocal, transforms
it on a background thread, and plays the result back locked to the DAW's timeline.

![VoxMorph with a processed take](docs/screenshot.png)

> **There is no AI in it yet.** The presets are placeholder DSP (pitch shift, saturation and filters) so
> that the whole workflow can be used today. Real conversion starts when you load a model.

## Layout

```
voice-transformer/
├── CMakeLists.txt
├── Source/
│   ├── InferenceEngine.h/.cpp   loadModel / runInference, resampling, stub fallback; InferenceBackend interface
│   ├── OnnxBackend.h/.cpp       ONNX Runtime: TensorRT -> CUDA -> CPU, GPU self-test
│   ├── ProbeModel.inc           the 1-node model that the GPU self-test runs
│   ├── StubBackend.h/.cpp       placeholder DSP for the four presets
│   ├── OfflineDsp.h             sinc resampler, overlap-add chunking (worker thread)
│   ├── PlaybackDsp.h            pitch shifter, tilt filter, doubler (audio thread)
│   ├── Take.h                   captured audio, disk storage, lock-free hand-over to the audio thread
│   ├── PluginProcessor.h/.cpp   state machine, capture, timeline playback, parameters, project state
│   └── PluginEditor.h/.cpp      UI
└── tests/                       headless tests and tiny ONNX fixtures
```

## Build on Windows 11 x64

You need Visual Studio 2022 with "Desktop development with C++" (CMake is included) and Git. Run these
from a *Developer PowerShell for VS 2022*, in this folder.

**Stub build. Start here; no NVIDIA software needed:**

```powershell
cmake -S . -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release --parallel
ctest --test-dir build -C Release --output-on-failure
```

**Install for your DAW** (an elevated PowerShell), then rescan plugins:

```powershell
Copy-Item -Recurse -Force "build\VoxMorph_artefacts\Release\VST3\VoxMorph.vst3" "$env:CommonProgramFiles\VST3\"
```

The Standalone app is `build\VoxMorph_artefacts\Release\Standalone\VoxMorph.exe`.

**GPU build:**

```powershell
cmake -S . -B build-gpu -G "Visual Studio 17 2022" -A x64 -DUSE_ONNX_GPU=ON
cmake --build build-gpu --config Release --parallel
```

This downloads ONNX Runtime 1.32.0 (about 460 MB) and puts its DLLs next to the plugin binary. At run
time CUDA also needs an NVIDIA driver, the CUDA 12 toolkit and cuDNN 9, with their `bin` folders on the
`PATH`. Restart the DAW after changing the `PATH`. If something is missing, the plugin still runs, and
models fall back to the CPU.

| CMake option | Default | Meaning |
|---|---|---|
| `VOXMORPH_JUCE_TAG` | `9.0.7` | JUCE tag, branch or commit |
| `USE_ONNX_GPU` | `OFF` | Build the ONNX Runtime backend |
| `VOXMORPH_CUDA_MAJOR` | `12` | Which ONNX Runtime package to download: `12` or `13` |
| `ONNXRUNTIME_ROOT` | empty | Use an unpacked ONNX Runtime package instead of downloading |
| `VOXMORPH_TENSORRT` | `OFF` | Try TensorRT before CUDA (TensorRT must be installed) |
| `VOXMORPH_LINK_CUDA` | `OFF` | Link the CUDA Toolkit's static runtime, to read the GPU's name |
| `VOXMORPH_BUILD_TESTS` | `ON` | Build the headless tests |

To use a local JUCE checkout, add `-DFETCHCONTENT_SOURCE_DIR_JUCE=C:/path/to/JUCE`.

## Using it

1. Put VoxMorph on the vocal track and press **Capture**. Recording starts when the DAW plays, and the
   vocal passes through unchanged. It ends when you press **Stop**, the DAW stops, or the timeline
   jumps (a loop, for example). The limit is 10 minutes.
2. Pick a preset and press **Process**.
3. Play the DAW. Inside the captured range you hear the take; outside it, the live input.
   Transpose, Tone, Mix, Gain and Doubler all work in real time.

**Preview** plays the take while the DAW is stopped, and is how the Standalone app plays it. Changing
the preset takes effect at the next Process. "Tone" is a spectral tilt, not a formant shift.

When you save the project, the take is written to `%APPDATA%\VoxMorph\Takes` and the project stores a
reference to it. **To move a project to another computer, copy that folder too.** Set the
`VOXMORPH_TAKE_DIR` environment variable to use another folder. Old takes are never deleted
automatically, because an older version of a project may still need them.

## Threads

| Thread | Does | Never does |
|---|---|---|
| Audio (`processBlock`) | Pushes mono input to a FIFO; renders playback from an immutable take | Allocate, lock, touch files or the GPU |
| Worker (one per instance) | Drains the FIFO, loads models, runs inference, saves takes | - |
| Message | UI; posts jobs to the worker | Wait for inference |

State is one `std::atomic`: `Idle -> Recording -> Idle -> Processing -> Ready`. Finished takes reach the
audio thread through a hazard pointer (`TakeExchange`), and replaced takes are freed on other threads.

## Adding real models

**Waveform models** work without new code. Load the file with the button in the header; it applies to
the selected preset. Requirements:

* one `float32` input shaped `[N]`, `[1,N]` or `[1,1,N]`, with N fixed or dynamic
* the first output is `float32` with the same number of samples
* optional ONNX metadata: `sample_rate` (default 48000), `chunk_samples` (2 s), `overlap_samples` (1/8 chunk)

The engine does the resampling and the cross-faded chunks. Compensate for any delay inside the model
itself, or the result will play late.

**RVC, So-VITS-SVC and DDSP** exports normally take features (content embeddings, f0, speaker id)
rather than a waveform, and are rejected with a message. Each needs a subclass of `InferenceBackend`
(`InferenceEngine.h`) that runs its feature extractors and its model in `process()`. Return it from
`InferenceEngine::loadModel()`; nothing else has to change.
