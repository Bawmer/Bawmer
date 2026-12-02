// HarmonyForge — VST3 plug-in factory.
#include "Controller.h"
#include "Ids.h"
#include "Processor.h"
#include "Version.h"

#include "public.sdk/source/main/pluginfactory.h"

using namespace Steinberg;
using namespace Steinberg::Vst;

BEGIN_FACTORY_DEF (HF_VENDOR, HF_URL, HF_EMAIL)

DEF_CLASS2 (INLINE_UID_FROM_FUID (hf::kProcessorUID), PClassInfo::kManyInstances, kVstAudioEffectClass,
            HF_PLUGIN_NAME, Vst::kDistributable, "Fx|Pitch Shift", HF_FULL_VERSION_STR, kVstVersionString,
            hf::Processor::createInstance)

DEF_CLASS2 (INLINE_UID_FROM_FUID (hf::kControllerUID), PClassInfo::kManyInstances, kVstComponentControllerClass,
            HF_PLUGIN_NAME " Controller", 0, "", HF_FULL_VERSION_STR, kVstVersionString,
            hf::Controller::createInstance)

END_FACTORY
