cmake_minimum_required(VERSION 3.24)
project(VoxMorph VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set_property(GLOBAL PROPERTY USE_FOLDERS ON)

if(WIN32 AND NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "VoxMorph is x64 only: configure with -A x64")
endif()

# --- options --------------------------------------------------------------------------------
# There is no JUCE 9.7: 9.0.7 is the newest release. The tag can be changed without editing this file.
set(VOXMORPH_JUCE_TAG "9.0.7" CACHE STRING "JUCE git tag, branch or commit")
option(VOXMORPH_BUILD_TESTS "Build the headless tests" ON)
option(USE_ONNX_GPU "Build the ONNX Runtime backend (CUDA, with CPU fallback). OFF = stub only" OFF)
option(VOXMORPH_TENSORRT "Try the TensorRT execution provider before CUDA" OFF)
option(VOXMORPH_LINK_CUDA "Link the CUDA Toolkit's static runtime, to show the GPU name in the UI" OFF)
set(VOXMORPH_CUDA_MAJOR "12" CACHE STRING "CUDA major version of the ONNX Runtime download")
set_property(CACHE VOXMORPH_CUDA_MAJOR PROPERTY STRINGS 12 13)
set(ONNXRUNTIME_ROOT "" CACHE PATH "Unpacked ONNX Runtime package (include/ and lib/). Empty = download")

# --- JUCE -----------------------------------------------------------------------------------
# Offline or custom checkout: -DFETCHCONTENT_SOURCE_DIR_JUCE=C:/path/to/JUCE
include(FetchContent)
FetchContent_Declare(JUCE
    GIT_REPOSITORY https://github.com/juce-framework/JUCE.git
    GIT_TAG ${VOXMORPH_JUCE_TAG}
    GIT_SHALLOW ON
    GIT_PROGRESS ON)
FetchContent_MakeAvailable(JUCE)

# --- ONNX Runtime ---------------------------------------------------------------------------
# Only the headers are used at build time. The DLL is loaded at run time from the plugin's own
# folder (see OnnxBackend.cpp), so onnxruntime.lib is deliberately not linked.
if(USE_ONNX_GPU)
    if(NOT ONNXRUNTIME_ROOT)
        if(NOT WIN32)
            message(FATAL_ERROR "USE_ONNX_GPU downloads the Windows package. Elsewhere, set ONNXRUNTIME_ROOT")
        endif()
        set(ort_version 1.32.0)
        set(ort_sha_12 11b2ee6bc3c25b559503ec52eca14515d6e38dc4c532cc3017644b0f01d83a39)
        set(ort_sha_13 caa79b622b24861cfd8f0ad91d3e17eedad7dfc1bb9b23f6bdff70fa5a0f2351)
        if(NOT DEFINED ort_sha_${VOXMORPH_CUDA_MAJOR})
            message(FATAL_ERROR "VOXMORPH_CUDA_MAJOR must be 12 or 13")
        endif()
        message(STATUS "Fetching ONNX Runtime ${ort_version} for CUDA ${VOXMORPH_CUDA_MAJOR} (about 460 MB)")
        FetchContent_Declare(onnxruntime_gpu
            URL https://github.com/microsoft/onnxruntime/releases/download/v${ort_version}/onnxruntime-win-x64-gpu_cuda${VOXMORPH_CUDA_MAJOR}-${ort_version}.zip
            URL_HASH SHA256=${ort_sha_${VOXMORPH_CUDA_MAJOR}}
            DOWNLOAD_EXTRACT_TIMESTAMP ON)
        FetchContent_MakeAvailable(onnxruntime_gpu)
        set(ort_root "${onnxruntime_gpu_SOURCE_DIR}")
    else()
        file(TO_CMAKE_PATH "${ONNXRUNTIME_ROOT}" ort_root)
    endif()
    if(NOT EXISTS "${ort_root}/include/onnxruntime_cxx_api.h")
        message(FATAL_ERROR "No include/onnxruntime_cxx_api.h in ${ort_root}")
    endif()

    if(WIN32)
        file(GLOB ort_runtime_files "${ort_root}/lib/onnxruntime*.dll")
    else()
        file(GLOB ort_runtime_files "${ort_root}/lib/libonnxruntime.so.1" "${ort_root}/lib/libonnxruntime_providers_*.so")
    endif()
    if(NOT ort_runtime_files)
        message(FATAL_ERROR "No ONNX Runtime libraries in ${ort_root}/lib")
    endif()

    if(VOXMORPH_LINK_CUDA)
        # Static on purpose: a linked cudart64_*.dll would stop the plugin loading without CUDA.
        find_package(CUDAToolkit ${VOXMORPH_CUDA_MAJOR} REQUIRED)
    endif()
endif()

# --- shared sources and settings ------------------------------------------------------------
set(voxmorph_sources
    Source/InferenceEngine.cpp   Source/InferenceEngine.h
    Source/StubBackend.cpp       Source/StubBackend.h
    Source/OnnxBackend.cpp       Source/OnnxBackend.h
    Source/PluginProcessor.cpp   Source/PluginProcessor.h
    Source/PluginEditor.cpp      Source/PluginEditor.h
    Source/OfflineDsp.h          Source/PlaybackDsp.h      Source/Take.h)

function(voxmorph_configure target)
    target_sources(${target} PRIVATE ${voxmorph_sources})
    target_include_directories(${target} PRIVATE Source)
    target_compile_definitions(${target} PUBLIC
        JUCE_WEB_BROWSER=0
        JUCE_USE_CURL=0
        JUCE_VST3_CAN_REPLACE_VST2=0)
    target_link_libraries(${target}
        PRIVATE juce::juce_audio_utils
        PUBLIC juce::juce_recommended_config_flags juce::juce_recommended_warning_flags)
    if(NOT MSVC)
        target_compile_options(${target} PRIVATE -Wno-float-equal) # exact comparisons are intentional
    endif()
    if(USE_ONNX_GPU)
        target_include_directories(${target} SYSTEM PRIVATE "${ort_root}/include")
        target_compile_definitions(${target} PRIVATE USE_ONNX_GPU=1
            VOXMORPH_TENSORRT=$<BOOL:${VOXMORPH_TENSORRT}>)
        if(VOXMORPH_LINK_CUDA)
            target_compile_definitions(${target} PRIVATE VOXMORPH_LINK_CUDA=1)
            target_link_libraries(${target} PRIVATE CUDA::cudart_static)
        endif()
    else()
        target_compile_definitions(${target} PRIVATE USE_ONNX_GPU=0)
    endif()
    target_link_libraries(${target} PRIVATE ${CMAKE_DL_LIBS})
endfunction()

# Puts the ONNX Runtime libraries next to a built binary.
function(voxmorph_deploy_runtime target)
    if(USE_ONNX_GPU)
        add_custom_command(TARGET ${target} POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ort_runtime_files} "$<TARGET_FILE_DIR:${target}>"
            VERBATIM)
    endif()
endfunction()

# --- plugin ---------------------------------------------------------------------------------
juce_add_plugin(VoxMorph
    COMPANY_NAME "Bawmer"
    BUNDLE_ID com.bawmer.voxmorph
    PLUGIN_MANUFACTURER_CODE Bawm
    PLUGIN_CODE VxMf
    PRODUCT_NAME "VoxMorph"
    FORMATS VST3 Standalone
    IS_SYNTH FALSE
    NEEDS_MIDI_INPUT FALSE
    NEEDS_MIDI_OUTPUT FALSE
    IS_MIDI_EFFECT FALSE
    MICROPHONE_PERMISSION_ENABLED TRUE
    COPY_PLUGIN_AFTER_BUILD FALSE
    VST3_CATEGORIES Fx Vocals)
voxmorph_configure(VoxMorph)
target_link_libraries(VoxMorph PUBLIC juce::juce_recommended_lto_flags)
voxmorph_deploy_runtime(VoxMorph_VST3)
voxmorph_deploy_runtime(VoxMorph_Standalone)

# --- tests ----------------------------------------------------------------------------------
if(VOXMORPH_BUILD_TESTS)
    enable_testing()
    juce_add_console_app(voxmorph_tests PRODUCT_NAME "voxmorph_tests")
    voxmorph_configure(voxmorph_tests)
    target_sources(voxmorph_tests PRIVATE tests/Tests.cpp)
    target_compile_definitions(voxmorph_tests PRIVATE
        JucePlugin_Name="VoxMorph"
        JUCE_MODAL_LOOPS_PERMITTED=1
        VOXMORPH_TEST_MODELS="${CMAKE_CURRENT_SOURCE_DIR}/tests/models")
    voxmorph_deploy_runtime(voxmorph_tests)
    add_test(NAME voxmorph_tests COMMAND voxmorph_tests)
    set_tests_properties(voxmorph_tests PROPERTIES
        ENVIRONMENT "VOXMORPH_TAKE_DIR=${CMAKE_CURRENT_BINARY_DIR}/test-takes" TIMEOUT 300)
endif()
