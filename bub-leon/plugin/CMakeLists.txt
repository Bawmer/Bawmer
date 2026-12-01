cmake_minimum_required(VERSION 3.22)
project(BubLeonLink VERSION 1.0.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

option(BUBLEON_BUILD_PLUGIN "Build the BUB LEON Link VST3 plugin (downloads JUCE)" ON)
option(BUBLEON_BUILD_TESTS "Build the meter DSP tests" ON)

add_library(bubleon_dsp INTERFACE)
target_include_directories(bubleon_dsp INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/dsp/include)
target_compile_features(bubleon_dsp INTERFACE cxx_std_20)

if(BUBLEON_BUILD_TESTS)
    enable_testing()
    add_executable(bubleon_meter_tests tests/MeterTests.cpp)
    target_link_libraries(bubleon_meter_tests PRIVATE bubleon_dsp)
    if(MSVC)
        target_compile_options(bubleon_meter_tests PRIVATE /W4 /O2)
    else()
        target_compile_options(bubleon_meter_tests PRIVATE -Wall -Wextra -O2)
    endif()
    add_test(NAME bubleon_meter_tests COMMAND bubleon_meter_tests)
endif()

if(BUBLEON_BUILD_PLUGIN)
    include(FetchContent)
    # Offline builds: -DFETCHCONTENT_SOURCE_DIR_JUCE=C:/path/to/JUCE
    FetchContent_Declare(JUCE GIT_REPOSITORY https://github.com/juce-framework/JUCE.git GIT_TAG 8.0.4 GIT_SHALLOW ON)
    FetchContent_MakeAvailable(JUCE)

    juce_add_plugin(BubLeonLink
        COMPANY_NAME "BUB LEON"
        BUNDLE_ID com.bubleon.link
        PLUGIN_MANUFACTURER_CODE BbLn
        PLUGIN_CODE BLnk
        PRODUCT_NAME "BUB LEON Link"
        FORMATS VST3
        IS_SYNTH FALSE
        NEEDS_MIDI_INPUT FALSE
        NEEDS_MIDI_OUTPUT FALSE
        IS_MIDI_EFFECT FALSE
        COPY_PLUGIN_AFTER_BUILD FALSE
        VST3_CATEGORIES Fx Analyzer)

    juce_generate_juce_header(BubLeonLink)
    target_sources(BubLeonLink PRIVATE
        source/PluginProcessor.cpp source/PluginEditor.cpp source/LinkService.cpp)
    target_compile_definitions(BubLeonLink PUBLIC
        JUCE_WEB_BROWSER=0 JUCE_USE_CURL=0 JUCE_VST3_CAN_REPLACE_VST2=0 JUCE_DISPLAY_SPLASH_SCREEN=0)
    target_link_libraries(BubLeonLink
        PRIVATE bubleon_dsp juce::juce_audio_utils juce::juce_audio_formats
        PUBLIC juce::juce_recommended_config_flags juce::juce_recommended_lto_flags juce::juce_recommended_warning_flags)
endif()
