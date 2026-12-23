cmake_minimum_required(VERSION 3.22)

# Link the static MSVC runtime so the plugin loads on machines without the VC++ redistributable.
# This has to be set before any target (including JUCE's own) is created.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>" CACHE STRING "MSVC runtime")

project(VoxDynEQ VERSION 1.0.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set_property(GLOBAL PROPERTY USE_FOLDERS ON)

# Offline builds: pass -DFETCHCONTENT_SOURCE_DIR_JUCE=<path to a JUCE 8.0.4 checkout>
include(FetchContent)
FetchContent_Declare(JUCE
    GIT_REPOSITORY https://github.com/juce-framework/JUCE.git
    GIT_TAG        8.0.4
    GIT_SHALLOW    ON
    GIT_PROGRESS   ON)
FetchContent_MakeAvailable(JUCE)

set(VOXDYN_FORMATS VST3 Standalone)

# JUCE bundles the AAX SDK. Pro Tools only exists for Windows and macOS.
if(WIN32 OR APPLE)
    list(APPEND VOXDYN_FORMATS AAX)
endif()

juce_add_plugin(VoxDynEQ
    PRODUCT_NAME                "VoxDyn EQ"
    COMPANY_NAME                "BUB LEON"
    DESCRIPTION                 "Six-band dynamic vocal EQ with resonance suppression"
    BUNDLE_ID                   com.bubleon.voxdyneq
    PLUGIN_MANUFACTURER_CODE    Bubl
    PLUGIN_CODE                 VxDn
    FORMATS                     ${VOXDYN_FORMATS}
    VST3_CATEGORIES             Fx EQ Dynamics
    AAX_IDENTIFIER              com.bubleon.voxdyneq
    AAX_CATEGORY                AAX_ePlugInCategory_EQ
    IS_SYNTH                    FALSE
    NEEDS_MIDI_INPUT            FALSE
    NEEDS_MIDI_OUTPUT           FALSE
    IS_MIDI_EFFECT              FALSE
    EDITOR_WANTS_KEYBOARD_FOCUS FALSE
    MICROPHONE_PERMISSION_ENABLED TRUE
    # On Windows this installs to C:\Program Files\Common Files (VST3 and Avid\Audio\Plug-Ins),
    # which needs an elevated shell.
    COPY_PLUGIN_AFTER_BUILD     TRUE)

target_sources(VoxDynEQ PRIVATE
    Source/PluginProcessor.h
    Source/PluginProcessor.cpp
    Source/PluginEditor.h
    Source/PluginEditor.cpp)

target_compile_definitions(VoxDynEQ PUBLIC
    JUCE_WEB_BROWSER=0
    JUCE_USE_CURL=0
    JUCE_VST3_CAN_REPLACE_VST2=0)

target_link_libraries(VoxDynEQ
    PRIVATE
        juce::juce_audio_utils
        juce::juce_dsp
    PUBLIC
        juce::juce_recommended_config_flags
        juce::juce_recommended_lto_flags
        juce::juce_recommended_warning_flags)
