cmake_minimum_required(VERSION 3.22)
project(StemStudioPlugin VERSION 1.2.1 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
# No Visual C++ redistributable needed on the user's machine
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

include(FetchContent)
# Use a local checkout with -DFETCHCONTENT_SOURCE_DIR_JUCE=/path/to/JUCE to avoid downloading.
FetchContent_Declare(JUCE
    GIT_REPOSITORY https://github.com/juce-framework/JUCE.git
    GIT_TAG 8.0.4
    GIT_SHALLOW ON)
FetchContent_MakeAvailable(JUCE)

set(SOURCES Source/Engine.cpp Source/Session.cpp Source/Processor.cpp Source/Editor.cpp)
set(DEFINITIONS JUCE_WEB_BROWSER=0 JUCE_USE_CURL=0 JUCE_VST3_CAN_REPLACE_VST2=0)

juce_add_plugin(StemStudio
    COMPANY_NAME "Bawmer"
    BUNDLE_ID com.bawmer.stemstudio
    PLUGIN_MANUFACTURER_CODE Bawm
    PLUGIN_CODE Stm1
    PRODUCT_NAME "Stem Studio"
    FORMATS VST3
    COPY_PLUGIN_AFTER_BUILD FALSE
    VST3_CATEGORIES Fx Tools)
target_sources(StemStudio PRIVATE ${SOURCES})
target_compile_definitions(StemStudio PUBLIC ${DEFINITIONS})
target_link_libraries(StemStudio
    PRIVATE juce::juce_audio_utils
    PUBLIC juce::juce_recommended_config_flags juce::juce_recommended_lto_flags juce::juce_recommended_warning_flags)

enable_testing()
juce_add_console_app(plugin_tests PRODUCT_NAME "plugin_tests")
target_sources(plugin_tests PRIVATE tests/PluginTests.cpp ${SOURCES})
target_include_directories(plugin_tests PRIVATE Source)
target_compile_definitions(plugin_tests PRIVATE ${DEFINITIONS}
    JucePlugin_Name="Stem Studio" JUCE_MODAL_LOOPS_PERMITTED=1)
target_link_libraries(plugin_tests PRIVATE juce::juce_audio_utils juce::juce_recommended_config_flags)
add_test(NAME plugin_tests COMMAND plugin_tests)
set_tests_properties(plugin_tests PROPERTIES ENVIRONMENT "STEMSTUDIO_RECORDINGS=${CMAKE_BINARY_DIR}/test-recordings;STEMSTUDIO_HOME=${CMAKE_BINARY_DIR}/test-home")
