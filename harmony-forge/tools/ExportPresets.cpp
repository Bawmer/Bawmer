// Writes the factory preset bank as .hfp files (presets/Factory/*.hfp) and one bank file.
// usage: hf_export_presets <output-dir>
#include "../src/common/Params.h"

#include <cstdio>
#include <filesystem>
#include <fstream>

int main (int argc, char** argv)
{
    namespace fs = std::filesystem;
    const fs::path out = argc > 1 ? fs::path (argv[1]) : fs::path ("presets");
    fs::create_directories (out / "Factory");
    std::ofstream bank (out / "FactoryBank.hfpbank", std::ios::binary);
    bank << "# HarmonyForge factory preset bank - " << hf::factoryPresets ().size () << " presets\n";
    for (size_t i = 0; i < hf::factoryPresets ().size (); ++i)
    {
        const auto& p = hf::factoryPresets ()[i];
        const std::string text = hf::presetToText (hf::factorySnapshot (i), p.name, 0x48466F72u);
        std::string file = p.name;
        for (char& c : file)
            if (c == '/' || c == '\\' || c == ':' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' || c == '|')
                c = '_';
        std::ofstream f (out / "Factory" / (file + ".hfp"), std::ios::binary);
        f << text;
        bank << "\n# ---- " << i << ": " << p.name << "\n" << text;
        std::printf ("wrote %s\n", (out / "Factory" / (file + ".hfp")).string ().c_str ());
    }
    return 0;
}
