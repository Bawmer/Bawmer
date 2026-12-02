// HarmonyForge — VST3 class IDs, unit IDs and message IDs. The class IDs are part of saved
// host projects: never change them.
#pragma once

#include "pluginterfaces/base/funknown.h"
#include "pluginterfaces/vst/vsttypes.h"

namespace hf {

static const Steinberg::FUID kProcessorUID (0x709DE2F4, 0xF0FA441C, 0xAEAAE7C4, 0xF4D9DC49);
static const Steinberg::FUID kControllerUID (0xE5C49B2B, 0x68BF4BDF, 0x96F86C15, 0x5BAAA7D5);

// the program-change parameter created by ProgramList uses the list ID as its parameter ID
constexpr Steinberg::Vst::ProgramListID kFactoryProgramListId = 29; // == hf::kProgram
constexpr Steinberg::Vst::UnitID kVoiceUnitBase = 1; // voice v -> unit 1 + v

constexpr const char* kMsgQuality = "HFQuality"; // controller -> processor, attr "value"

} // namespace hf
