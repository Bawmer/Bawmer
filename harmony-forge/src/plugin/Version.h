// HarmonyForge — version information (also used by the Windows resource file).
#pragma once

#define HF_VERSION_MAJOR 1
#define HF_VERSION_MINOR 0
#define HF_VERSION_PATCH 0
#define HF_VERSION_BUILD 1

#define HF_STRINGIFY_(x) #x
#define HF_STRINGIFY(x) HF_STRINGIFY_ (x)
#define HF_VERSION_STR                                                                                   \
    HF_STRINGIFY (HF_VERSION_MAJOR) "." HF_STRINGIFY (HF_VERSION_MINOR) "." HF_STRINGIFY (HF_VERSION_PATCH)
#define HF_FULL_VERSION_STR HF_VERSION_STR "." HF_STRINGIFY (HF_VERSION_BUILD)

#define HF_VENDOR "Bawmer Audio"
#define HF_URL "https://github.com/bawmer"
#define HF_EMAIL "mailto:support@localhost"
#define HF_PLUGIN_NAME "HarmonyForge"
#define HF_COPYRIGHT "(c) 2026 " HF_VENDOR
