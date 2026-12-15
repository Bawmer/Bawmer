cmake_minimum_required(VERSION 3.25)

# ------------------------------------------------------------------------------------------
# HarmonyForge — vocal harmony VST3 plug-in
#
#   cmake -B build -DCMAKE_BUILD_TYPE=Release        (Windows: -G "Visual Studio 17 2022" -A x64)
#   cmake --build build --config Release --parallel
#   ctest --test-dir build -C Release --output-on-failure
# ------------------------------------------------------------------------------------------

option(HF_BUILD_PLUGIN "Build the VST3 plug-in (needs the VST3 SDK)" ON)
option(HF_BUILD_TESTS "Build the unit tests (GoogleTest)" ON)
option(HF_WARNINGS_AS_ERRORS "Treat compiler warnings in HarmonyForge sources as errors" ON)
set(HF_VST3SDK_DIR "" CACHE PATH "Path to a local VST3 SDK checkout (empty = download v3.8.0)")

if(HF_BUILD_PLUGIN)
    # VST3 SDK options must be set before the SDK is added
    set(SMTG_ENABLE_VST3_PLUGIN_EXAMPLES OFF CACHE BOOL "" FORCE)
    set(SMTG_ENABLE_VST3_HOSTING_EXAMPLES ON CACHE BOOL "" FORCE)  # provides the validator
    set(SMTG_ENABLE_VSTGUI_SUPPORT ON CACHE BOOL "" FORCE)
    set(SMTG_CREATE_PLUGIN_LINK OFF CACHE BOOL "Link the plug-in into the user's VST3 folder" )
    set(SMTG_RUN_VST_VALIDATOR ON CACHE BOOL "Run the Steinberg validator after each build")
    if(WIN32)
        set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>" CACHE STRING "")
    endif()

    if(NOT HF_VST3SDK_DIR)
        include(FetchContent)
        FetchContent_Declare(vst3sdk
            GIT_REPOSITORY https://github.com/steinbergmedia/vst3sdk.git
            GIT_TAG v3.8.0_build_66
            GIT_SHALLOW ON
            GIT_SUBMODULES base cmake pluginterfaces public.sdk vstgui4 doc
            GIT_SUBMODULES_RECURSE OFF)
        FetchContent_GetProperties(vst3sdk)
        if(NOT vst3sdk_POPULATED)
            if(POLICY CMP0169)
                cmake_policy(SET CMP0169 OLD)
            endif()
            FetchContent_Populate(vst3sdk)
        endif()
        set(HF_VST3SDK_DIR "${vst3sdk_SOURCE_DIR}")
    endif()
    set(vst3sdk_SOURCE_DIR "${HF_VST3SDK_DIR}")
    set(SMTG_VSTGUI_ROOT "${HF_VST3SDK_DIR}")
endif()

project(HarmonyForge
    VERSION 1.0.0
    DESCRIPTION "Vocal harmony VST3 plug-in"
    LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set_property(GLOBAL PROPERTY USE_FOLDERS ON)

# ---- SDK-independent DSP core (header-only) ----------------------------------------------
add_library(hf_dsp INTERFACE)
target_include_directories(hf_dsp INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_compile_features(hf_dsp INTERFACE cxx_std_17)

function(hf_strict_warnings target)
    if(MSVC)
        target_compile_options(${target} PRIVATE /W4 /permissive- /utf-8 $<$<BOOL:${HF_WARNINGS_AS_ERRORS}>:/WX>)
    else()
        target_compile_options(${target} PRIVATE -Wall -Wextra $<$<BOOL:${HF_WARNINGS_AS_ERRORS}>:-Werror>)
    endif()
endfunction()

# ---- VST3 plug-in -----------------------------------------------------------------------
if(HF_BUILD_PLUGIN)
    add_subdirectory(${HF_VST3SDK_DIR} ${PROJECT_BINARY_DIR}/vst3sdk EXCLUDE_FROM_ALL)
    smtg_enable_vst3_sdk()

    set(HF_CORE_SOURCES
        src/plugin/Processor.cpp
        src/plugin/Controller.cpp
        src/gui/Editor.cpp
        src/gui/Widgets.cpp)

    # processor + controller + editor as a static library so the tests can link them
    add_library(harmonyforge_core STATIC ${HF_CORE_SOURCES})
    target_link_libraries(harmonyforge_core PUBLIC hf_dsp sdk vstgui_support)
    target_compile_definitions(harmonyforge_core PUBLIC $<$<CONFIG:Debug>:DEVELOPMENT=1> $<$<NOT:$<CONFIG:Debug>>:RELEASE=1>)
    # SDK headers are third-party: do not let their warnings fail our build
    target_include_directories(harmonyforge_core SYSTEM PUBLIC ${HF_VST3SDK_DIR} ${HF_VST3SDK_DIR}/vstgui4)
    if(NOT MSVC)
        target_compile_options(harmonyforge_core PRIVATE -Wall -Wextra
            $<$<BOOL:${HF_WARNINGS_AS_ERRORS}>:-Werror> -Wno-deprecated-declarations)
    else()
        target_compile_options(harmonyforge_core PRIVATE /W3 /utf-8)
    endif()
    set_target_properties(harmonyforge_core PROPERTIES POSITION_INDEPENDENT_CODE ON)

    smtg_add_vst3plugin(HarmonyForge
        src/plugin/Factory.cpp
        src/plugin/Version.h
        src/plugin/Ids.h)
    target_link_libraries(HarmonyForge PRIVATE harmonyforge_core)
    smtg_target_configure_version_file(HarmonyForge)
    if(SMTG_WIN)
        target_sources(HarmonyForge PRIVATE resources/win32resource.rc)
        target_include_directories(HarmonyForge PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/src/plugin)
    endif()
    if(SMTG_MAC)
        smtg_target_set_bundle(HarmonyForge BUNDLE_IDENTIFIER com.bawmeraudio.harmonyforge COMPANY_NAME "Bawmer Audio")
    endif()
endif()

# ---- tests ------------------------------------------------------------------------------
if(HF_BUILD_TESTS)
    include(FetchContent)
    set(gtest_force_shared_crt OFF CACHE BOOL "" FORCE)
    set(INSTALL_GTEST OFF CACHE BOOL "" FORCE)
    FetchContent_Declare(googletest
        GIT_REPOSITORY https://github.com/google/googletest.git
        GIT_TAG v1.15.2
        GIT_SHALLOW ON)
    FetchContent_MakeAvailable(googletest)
    enable_testing()
    include(GoogleTest)

    add_executable(hf_dsp_tests tests/DspTests.cpp)
    target_link_libraries(hf_dsp_tests PRIVATE hf_dsp GTest::gtest_main)
    hf_strict_warnings(hf_dsp_tests)
    gtest_discover_tests(hf_dsp_tests DISCOVERY_TIMEOUT 120 PROPERTIES TIMEOUT 900)

    if(HF_BUILD_PLUGIN)
        add_executable(hf_plugin_tests tests/PluginTests.cpp
            ${HF_VST3SDK_DIR}/public.sdk/source/common/memorystream.cpp
            ${HF_VST3SDK_DIR}/public.sdk/source/main/pluginfactory.cpp
            ${HF_VST3SDK_DIR}/public.sdk/source/main/moduleinit.cpp
            src/plugin/Factory.cpp)
        # module entry for the platform (the editor support code expects a module handle)
        if(WIN32)
            target_sources(hf_plugin_tests PRIVATE ${HF_VST3SDK_DIR}/public.sdk/source/main/dllmain.cpp)
        elseif(APPLE)
            target_sources(hf_plugin_tests PRIVATE ${HF_VST3SDK_DIR}/public.sdk/source/main/macmain.cpp)
        else()
            target_sources(hf_plugin_tests PRIVATE ${HF_VST3SDK_DIR}/public.sdk/source/main/linuxmain.cpp)
        endif()
        target_link_libraries(hf_plugin_tests PRIVATE harmonyforge_core sdk_hosting GTest::gtest_main)
        gtest_discover_tests(hf_plugin_tests DISCOVERY_TIMEOUT 120 PROPERTIES TIMEOUT 900)
    endif()
endif()

# ---- developer tools ----------------------------------------------------------------------
option(HF_BUILD_UI_SNAPSHOT "Build the offscreen UI snapshot tool (Linux)" OFF)
if(HF_BUILD_PLUGIN AND HF_BUILD_UI_SNAPSHOT AND UNIX AND NOT APPLE)
    add_executable(hf_ui_snapshot tools/UiSnapshot.cpp
        ${HF_VST3SDK_DIR}/public.sdk/source/main/pluginfactory.cpp
        ${HF_VST3SDK_DIR}/public.sdk/source/main/moduleinit.cpp
        ${HF_VST3SDK_DIR}/public.sdk/source/main/linuxmain.cpp
        src/plugin/Factory.cpp)
    target_link_libraries(hf_ui_snapshot PRIVATE harmonyforge_core ${CMAKE_DL_LIBS})
endif()

add_executable(hf_bench tools/Bench.cpp)
target_link_libraries(hf_bench PRIVATE hf_dsp)
add_executable(hf_render tools/Render.cpp)
target_link_libraries(hf_render PRIVATE hf_dsp)
add_executable(hf_export_presets tools/ExportPresets.cpp)
target_link_libraries(hf_export_presets PRIVATE hf_dsp)
# singing-voice synthesizer + demo renderer (makes test/demo material, no recorded audio)
add_executable(hf_make_demos tools/MakeDemos.cpp)
target_link_libraries(hf_make_demos PRIVATE hf_dsp)
# arrange a real vocal recording into finished harmony stacks
add_executable(hf_arrange_vocal tools/ArrangeVocal.cpp)
target_link_libraries(hf_arrange_vocal PRIVATE hf_dsp)
