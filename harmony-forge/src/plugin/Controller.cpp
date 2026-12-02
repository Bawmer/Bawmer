// HarmonyForge — VST3 edit controller implementation.
#include "Controller.h"

#include "../gui/Editor.h"
#include "Ids.h"
#include "StateIO.h"

#include "base/source/fstreamer.h"
#include "pluginterfaces/base/ustring.h"
#include "pluginterfaces/vst/ivstmessage.h"

#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <sstream>

using namespace Steinberg;
using namespace Steinberg::Vst;

namespace hf {

namespace {

// Parameter object whose ranges, text and parsing come from the shared ParamDef table.
class HFParameter : public Parameter
{
public:
    explicit HFParameter (const ParamDef& d) : def (d)
    {
        info.id = d.id;
        UString (info.title, str16BufferSize (String128)).fromAscii (d.name.c_str ());
        UString (info.shortTitle, str16BufferSize (String128)).fromAscii (d.shortName.c_str ());
        UString (info.units, str16BufferSize (String128)).fromAscii (d.unitString ().c_str ());
        info.stepCount = d.stepCount ();
        info.defaultNormalizedValue = d.defaultNormalized ();
        info.unitId = isVoiceParam (d.id) ? kVoiceUnitBase + voiceOf (d.id) : kRootUnitId;
        info.flags = 0;
        if (d.flags & kFlagAutomatable)
            info.flags |= ParameterInfo::kCanAutomate;
        if (d.flags & kFlagBypass)
            info.flags |= ParameterInfo::kIsBypass;
        if (d.kind == Kind::List)
            info.flags |= ParameterInfo::kIsList;
        setNormalized (info.defaultNormalizedValue);
    }
    void toString (ParamValue norm, String128 string) const override
    {
        std::string s = def.format (def.toPlain (norm));
        UString (string, str16BufferSize (String128)).fromAscii (s.c_str ());
    }
    bool fromString (const TChar* string, ParamValue& norm) const override
    {
        char buf[128] {};
        UString (const_cast<TChar*> (string), str16BufferSize (String128)).toAscii (buf, 128);
        double plain = 0.0;
        if (!def.parse (buf, plain))
            return false;
        norm = def.toNormalized (plain);
        return true;
    }
    ParamValue toPlain (ParamValue norm) const override { return def.toPlain (norm); }
    ParamValue toNormalized (ParamValue plain) const override { return def.toNormalized (plain); }

private:
    const ParamDef& def;
};

std::string sanitizeFileName (const std::string& name)
{
    std::string out;
    for (char c : name)
    {
        if (c == '/' || c == '\\' || c == ':' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' ||
            c == '|' || static_cast<unsigned char> (c) < 32)
            out += '_';
        else
            out += c;
    }
    while (!out.empty () && (out.back () == ' ' || out.back () == '.'))
        out.pop_back ();
    return out.empty () ? std::string ("Untitled") : out.substr (0, 96);
}

} // namespace

Controller::Controller () = default;
Controller::~Controller () = default;

tresult PLUGIN_API Controller::initialize (FUnknown* context)
{
    tresult result = EditControllerEx1::initialize (context);
    if (result != kResultOk)
        return result;

    dataExchange = std::make_unique<DataExchangeReceiverHandler> (this);

    // units: root holds the global parameters and the factory program list; one unit per voice
    addUnit (new Steinberg::Vst::Unit (STR16 ("Root"), kRootUnitId, kNoParentUnitId, kFactoryProgramListId));
    for (int v = 0; v < kNumVoices; ++v)
    {
        String128 name;
        std::string n = "Voice " + std::to_string (v + 1);
        UString (name, str16BufferSize (String128)).fromAscii (n.c_str ());
        addUnit (new Steinberg::Vst::Unit (name, kVoiceUnitBase + v, kRootUnitId));
    }

    auto* programs = new ProgramList (STR16 ("Factory Presets"), kFactoryProgramListId, kRootUnitId);
    for (const auto& p : factoryPresets ())
    {
        String128 name;
        UString (name, str16BufferSize (String128)).fromAscii (p.name.c_str ());
        programs->addProgram (name);
    }
    addProgramList (programs);

    for (const auto& d : paramTable ())
    {
        if (d.flags & kFlagProgramChange)
            parameters.addParameter (programs->getParameter ());
        else
            parameters.addParameter (new HFParameter (d));
    }
    presetBaseline = snapshot ();
    return kResultOk;
}

tresult PLUGIN_API Controller::terminate ()
{
    dataExchange.reset ();
    return EditControllerEx1::terminate ();
}

double Controller::getPlain (uint32_t id) const
{
    const ParamDef* d = findParam (id);
    if (!d)
        return 0.0;
    auto* self = const_cast<Controller*> (this);
    return d->toPlain (self->getParamNormalized (id));
}

ParamSnapshot Controller::snapshot () const
{
    ParamSnapshot s;
    for (const auto& d : paramTable ())
        s.values[d.id] = getPlain (d.id);
    return s;
}

tresult PLUGIN_API Controller::setComponentState (IBStream* state)
{
    ParamSnapshot s = snapshot ();
    uint32_t seed = presetSeed;
    if (!readState (state, s, seed))
        return kResultFalse;
    presetSeed = seed;
    applying = true;
    for (const auto& d : paramTable ())
        if (!(d.flags & kFlagProgramChange))
            EditControllerEx1::setParamNormalized (d.id, d.toNormalized (s.get (d.id)));
    applying = false;
    const int q = int (s.get (kQuality));
    if (q != lastQuality)
    {
        lastQuality = q;
        notifyQuality (q);
        if (componentHandler)
            componentHandler->restartComponent (kLatencyChanged);
    }
    presetBaseline = snapshot ();
    undoStack.clear ();
    redoStack.clear ();
    return kResultOk;
}

// controller state: "HFC1", int32 version, double uiScale, int32 nameLen, name bytes, uint32 seed
tresult PLUGIN_API Controller::setState (IBStream* state)
{
    if (!state)
        return kResultFalse;
    IBStreamer r (state, kLittleEndian);
    char magic[4] {};
    if (r.readRaw (magic, 4) != 4 || std::memcmp (magic, "HFC1", 4) != 0)
        return kResultFalse;
    int32 version = 0, len = 0;
    double scale = 1.0;
    if (!r.readInt32 (version) || !r.readDouble (scale) || !r.readInt32 (len) || len < 0 || len > 1024)
        return kResultFalse;
    std::string name (size_t (len), '\0');
    if (len > 0 && r.readRaw (name.data (), len) != len)
        return kResultFalse;
    uiScale = std::clamp (std::isfinite (scale) ? scale : 1.0, 0.6, 1.6);
    currentPresetName = name.empty () ? currentPresetName : name;
    return kResultOk;
}

tresult PLUGIN_API Controller::getState (IBStream* state)
{
    if (!state)
        return kResultFalse;
    IBStreamer w (state, kLittleEndian);
    w.writeRaw ("HFC1", 4);
    w.writeInt32 (1);
    w.writeDouble (uiScale);
    w.writeInt32 (int32 (currentPresetName.size ()));
    if (!currentPresetName.empty ())
        w.writeRaw (currentPresetName.data (), int32 (currentPresetName.size ()));
    return kResultOk;
}

tresult PLUGIN_API Controller::setParamNormalized (ParamID tag, ParamValue value)
{
    // hosts may re-send the current program value (e.g. on project load): that must not
    // reload the factory preset over the restored settings
    const bool programUnchanged = tag == kProgram && std::abs (getParamNormalized (tag) - value) < 1e-9;
    const tresult r = EditControllerEx1::setParamNormalized (tag, value);
    if (programUnchanged)
        return r;
    if (r != kResultOk || applying)
        return r;
    if (tag == kProgram)
    {
        // the processor applies the same factory values when it receives the program change
        const size_t index = size_t (findParam (kProgram)->toPlain (value));
        const ParamSnapshot cur = snapshot ();
        const ParamSnapshot s = factorySnapshot (index, &cur);
        applying = true;
        for (const auto& d : paramTable ())
            if (!(d.flags & kFlagProgramChange))
                EditControllerEx1::setParamNormalized (d.id, d.toNormalized (s.get (d.id)));
        applying = false;
        setPresetName (factoryPresets ()[std::min (index, factoryPresets ().size () - 1)].name, snapshot ());
        if (componentHandler)
            componentHandler->restartComponent (kParamValuesChanged);
    }
    else if (tag == kQuality)
    {
        const int q = int (findParam (kQuality)->toPlain (value));
        if (q != lastQuality)
        {
            lastQuality = q;
            notifyQuality (q);
            if (componentHandler)
                componentHandler->restartComponent (kLatencyChanged);
        }
    }
    return r;
}

void Controller::notifyQuality (int quality)
{
    if (auto msg = owned (allocateMessage ()))
    {
        msg->setMessageID (kMsgQuality);
        msg->getAttributes ()->setInt ("value", quality);
        sendMessage (msg);
    }
}

IPlugView* PLUGIN_API Controller::createView (FIDString name)
{
    if (FIDStringsEqual (name, ViewType::kEditor))
        return new Editor (this);
    return nullptr;
}

tresult PLUGIN_API Controller::notify (IMessage* message)
{
    if (dataExchange && dataExchange->onMessage (message))
        return kResultOk;
    return EditControllerEx1::notify (message);
}

void PLUGIN_API Controller::queueOpened (DataExchangeUserContextID, uint32, TBool& dispatchOnBackgroundThread)
{
    dispatchOnBackgroundThread = false;
}

void PLUGIN_API Controller::queueClosed (DataExchangeUserContextID) {}

void PLUGIN_API Controller::onDataExchangeBlocksReceived (DataExchangeUserContextID, uint32 numBlocks,
                                                          DataExchangeBlock* blocks, TBool)
{
    for (uint32 i = 0; i < numBlocks; ++i)
    {
        if (blocks[i].size < sizeof (DisplayData) || !blocks[i].data)
            continue;
        DisplayData d;
        std::memcpy (&d, blocks[i].data, sizeof (DisplayData));
        display.push (d);
    }
}

// ---- edits, undo/redo ----------------------------------------------------------------------
tresult Controller::beginEdit (ParamID tag)
{
    if (!applying && gestureDepth++ == 0)
        gestureStart = snapshot ();
    return EditControllerEx1::beginEdit (tag);
}

tresult Controller::endEdit (ParamID tag)
{
    tresult r = EditControllerEx1::endEdit (tag);
    if (!applying && gestureDepth > 0 && --gestureDepth == 0)
    {
        if (snapshot () != gestureStart)
            pushUndo (gestureStart);
    }
    return r;
}

void Controller::editNormalized (uint32_t id, double norm)
{
    norm = std::clamp (norm, 0.0, 1.0);
    beginEdit (id);
    setParamNormalized (id, norm);
    performEdit (id, getParamNormalized (id));
    endEdit (id);
}

void Controller::editPlain (uint32_t id, double plain)
{
    if (const ParamDef* d = findParam (id))
        editNormalized (id, d->toNormalized (plain));
}

void Controller::pushUndo (const ParamSnapshot& before)
{
    undoStack.push_back (before);
    while (undoStack.size () > 100)
        undoStack.pop_front ();
    redoStack.clear ();
}

void Controller::applySnapshot (const ParamSnapshot& s, bool recordUndo)
{
    const ParamSnapshot before = snapshot ();
    if (recordUndo && before != s)
        pushUndo (before);
    applying = true;
    startGroupEdit ();
    for (const auto& d : paramTable ())
    {
        if (d.flags & (kFlagBypass | kFlagProgramChange))
            continue;
        if (std::abs (before.get (d.id) - s.get (d.id)) < 1e-9)
            continue;
        const double norm = d.toNormalized (s.get (d.id));
        EditControllerEx1::beginEdit (d.id);
        EditControllerEx1::setParamNormalized (d.id, norm);
        performEdit (d.id, norm);
        EditControllerEx1::endEdit (d.id);
        if (d.id == kQuality)
        {
            const int q = int (s.get (kQuality));
            if (q != lastQuality)
            {
                lastQuality = q;
                notifyQuality (q);
                if (componentHandler)
                    componentHandler->restartComponent (kLatencyChanged);
            }
        }
    }
    finishGroupEdit ();
    applying = false;
}

void Controller::undo ()
{
    if (undoStack.empty ())
        return;
    redoStack.push_back (snapshot ());
    ParamSnapshot s = undoStack.back ();
    undoStack.pop_back ();
    applySnapshot (s, false);
}

void Controller::redo ()
{
    if (redoStack.empty ())
        return;
    undoStack.push_back (snapshot ());
    ParamSnapshot s = redoStack.back ();
    redoStack.pop_back ();
    applySnapshot (s, false);
}

void Controller::selectSlot (int slot)
{
    slot = std::clamp (slot, 0, 1);
    if (slot == abActive)
        return;
    abSlots[abActive] = snapshot ();
    abValid[abActive] = true;
    abActive = slot;
    if (abValid[slot])
        applySnapshot (abSlots[slot], true);
    else
    {
        abSlots[slot] = snapshot ();
        abValid[slot] = true;
    }
}

void Controller::copyActiveToOther ()
{
    abSlots[1 - abActive] = snapshot ();
    abValid[1 - abActive] = true;
}

// ---- presets ------------------------------------------------------------------------------
void Controller::setPresetName (const std::string& n, const ParamSnapshot& baseline)
{
    currentPresetName = n;
    presetBaseline = baseline;
}

void Controller::loadFactoryPreset (int index)
{
    index = std::clamp (index, 0, int (factoryPresets ().size ()) - 1);
    const ParamSnapshot before = snapshot ();
    // a program change is forwarded to the processor, which applies the same values
    editPlain (kProgram, double (index));
    // if the program index did not change, setParamNormalized was a no-op: apply explicitly
    if (snapshot () == before)
    {
        ParamSnapshot cur = snapshot ();
        applySnapshot (factorySnapshot (size_t (index), &cur), true);
    }
    setPresetName (factoryPresets ()[size_t (index)].name, snapshot ());
}

std::string Controller::userPresetDirectory () const
{
    namespace fs = std::filesystem;
    fs::path base;
#if defined(_WIN32)
    if (const char* appData = std::getenv ("APPDATA"))
        base = fs::path (appData);
#elif defined(__APPLE__)
    if (const char* home = std::getenv ("HOME"))
        base = fs::path (home) / "Library" / "Application Support";
#else
    if (const char* xdg = std::getenv ("XDG_CONFIG_HOME"); xdg && *xdg)
        base = fs::path (xdg);
    else if (const char* home = std::getenv ("HOME"))
        base = fs::path (home) / ".config";
#endif
    if (base.empty ())
        return {};
    return (base / "HarmonyForge" / "Presets").string ();
}

std::vector<std::string> Controller::userPresetNames () const
{
    namespace fs = std::filesystem;
    std::vector<std::string> names;
    std::error_code ec;
    const fs::path dir = userPresetDirectory ();
    if (dir.empty () || !fs::is_directory (dir, ec))
        return names;
    for (const auto& e : fs::directory_iterator (dir, ec))
        if (e.is_regular_file (ec) && e.path ().extension () == ".hfp")
            names.push_back (e.path ().stem ().string ());
    std::sort (names.begin (), names.end ());
    return names;
}

std::string Controller::settingsToText () const
{
    return presetToText (snapshot (), currentPresetName, presetSeed);
}

bool Controller::settingsFromText (const std::string& text, const std::string& fallbackName)
{
    ParamSnapshot s = snapshot ();
    std::string name = fallbackName;
    uint32_t seed = presetSeed;
    if (!presetFromText (text, s, name, seed))
        return false;
    // session settings are not taken from presets
    const ParamSnapshot cur = snapshot ();
    for (uint32_t id : {uint32_t (kQuality), uint32_t (kMidiChannel)})
        s.values[id] = cur.values[id];
    applySnapshot (s, true);
    presetSeed = seed;
    setPresetName (name, snapshot ());
    return true;
}

bool Controller::saveUserPreset (const std::string& name, std::string* error)
{
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path dir = userPresetDirectory ();
    if (dir.empty ())
    {
        if (error)
            *error = "No user preset folder available";
        return false;
    }
    fs::create_directories (dir, ec);
    const std::string clean = sanitizeFileName (name);
    std::ofstream f (dir / (clean + ".hfp"), std::ios::binary | std::ios::trunc);
    if (!f)
    {
        if (error)
            *error = "Cannot write " + (dir / (clean + ".hfp")).string ();
        return false;
    }
    f << presetToText (snapshot (), clean, presetSeed);
    setPresetName (clean, snapshot ());
    return bool (f);
}

bool Controller::loadPresetFile (const std::string& path)
{
    std::ifstream f (std::filesystem::u8path (path), std::ios::binary);
    if (!f)
        return false;
    std::stringstream ss;
    ss << f.rdbuf ();
    return settingsFromText (ss.str (), std::filesystem::u8path (path).stem ().string ());
}

bool Controller::loadUserPreset (const std::string& name)
{
    return loadPresetFile ((std::filesystem::path (userPresetDirectory ()) / (name + ".hfp")).string ());
}

bool Controller::deleteUserPreset (const std::string& name)
{
    std::error_code ec;
    const auto p = std::filesystem::path (userPresetDirectory ()) / (sanitizeFileName (name) + ".hfp");
    return std::filesystem::remove (p, ec);
}

} // namespace hf
