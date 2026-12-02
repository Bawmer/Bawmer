// HarmonyForge — plug-in level tests: VST3 processor/controller state, bus arrangements,
// processing through the VST3 API, program changes and the controller's session model.
#include "../src/plugin/Controller.h"
#include "../src/plugin/Ids.h"
#include "../src/plugin/Processor.h"
#include "../src/plugin/StateIO.h"

#include "base/source/fstreamer.h"
#include "pluginterfaces/base/ustring.h"
#include "public.sdk/source/common/memorystream.h"
#include "public.sdk/source/vst/hosting/parameterchanges.h"
#include "public.sdk/source/vst/hosting/processdata.h"

#include <gtest/gtest.h>

using namespace Steinberg;
using namespace Steinberg::Vst;
using namespace hf;

namespace {

struct ProcessorFixture : public ::testing::Test
{
    void SetUp () override
    {
        proc = owned (new Processor ());
        ASSERT_EQ (proc->initialize (nullptr), kResultOk);
    }
    void TearDown () override { proc->terminate (); }

    void activate (double sr, int block, SpeakerArrangement in = SpeakerArr::kStereo,
                   SpeakerArrangement out = SpeakerArr::kStereo)
    {
        ASSERT_EQ (proc->setBusArrangements (&in, 1, &out, 1), kResultTrue);
        ProcessSetup setup {kRealtime, kSample32, block, sr};
        ASSERT_EQ (proc->setupProcessing (setup), kResultOk);
        ASSERT_EQ (proc->setActive (true), kResultOk);
        proc->setProcessing (true); // AudioEffect returns kNotImplemented: not an error
    }
    void deactivate ()
    {
        proc->setProcessing (false);
        proc->setActive (false);
    }

    IPtr<Processor> proc;
};

} // namespace

TEST_F (ProcessorFixture, AcceptsMonoAndStereoBuses)
{
    SpeakerArrangement mono = SpeakerArr::kMono, stereo = SpeakerArr::kStereo, surround = SpeakerArr::k51;
    EXPECT_EQ (proc->setBusArrangements (&mono, 1, &stereo, 1), kResultTrue);
    EXPECT_EQ (proc->setBusArrangements (&stereo, 1, &stereo, 1), kResultTrue);
    EXPECT_EQ (proc->setBusArrangements (&mono, 1, &mono, 1), kResultTrue);
    EXPECT_NE (proc->setBusArrangements (&surround, 1, &stereo, 1), kResultTrue);
    EXPECT_EQ (proc->canProcessSampleSize (kSample32), kResultTrue);
    EXPECT_EQ (proc->canProcessSampleSize (kSample64), kResultTrue);
}

TEST_F (ProcessorFixture, StateRoundTrip)
{
    ParamSnapshot s = factorySnapshot (6);
    s.set (voiceParam (2, kVDelay), 33.5);
    s.set (kQuality, 2);
    auto in = owned (new MemoryStream ());
    ASSERT_TRUE (writeState (in, s, 987654u));
    in->seek (0, IBStream::kIBSeekSet, nullptr);
    ASSERT_EQ (proc->setState (in), kResultOk); // inactive: applied immediately
    EXPECT_TRUE (proc->getEngine ().getParams () == s);
    EXPECT_EQ (proc->getEngine ().getSeed (), 987654u);

    auto stream = owned (new MemoryStream ());
    ASSERT_EQ (proc->getState (stream), kResultOk);
    auto other = owned (new Processor ());
    other->initialize (nullptr);
    stream->seek (0, IBStream::kIBSeekSet, nullptr);
    ASSERT_EQ (other->setState (stream), kResultOk);
    EXPECT_TRUE (other->getEngine ().getParams () == s);
    EXPECT_EQ (other->getEngine ().getSeed (), 987654u);
    EXPECT_EQ (other->getLatencySamples (), uint32 (latencyFor (Quality::High, 48000.0)));
    other->terminate ();
}

TEST_F (ProcessorFixture, StateSetWhileProcessingIsHandedToAudioThread)
{
    activate (48000.0, 256);
    HostProcessData data;
    data.prepare (*proc, 256, kSample32);
    data.numSamples = 256;
    ASSERT_EQ (proc->process (data), kResultOk);

    ParamSnapshot s = factorySnapshot (2);
    s.set (kWidth, 177.0);
    auto in = owned (new MemoryStream ());
    ASSERT_TRUE (writeState (in, s, 5u));
    in->seek (0, IBStream::kIBSeekSet, nullptr);
    ASSERT_EQ (proc->setState (in), kResultOk);
    // getState reflects the new state at once, the engine picks it up on the next process()
    auto out = owned (new MemoryStream ());
    ASSERT_EQ (proc->getState (out), kResultOk);
    out->seek (0, IBStream::kIBSeekSet, nullptr);
    ParamSnapshot r;
    uint32_t seed = 0;
    ASSERT_TRUE (readState (out, r, seed));
    EXPECT_NEAR (r.get (kWidth), 177.0, 1e-9);
    ASSERT_EQ (proc->process (data), kResultOk);
    EXPECT_NEAR (proc->getEngine ().getParams ().get (kWidth), 177.0, 1e-9);
    EXPECT_EQ (proc->getEngine ().getSeed (), 5u);

    // re-sending the current program value must not reload the preset
    ParameterChanges changes;
    data.inputParameterChanges = &changes;
    int32 idx = 0;
    if (auto* q = changes.addParameterData (kProgram, idx))
        q->addPoint (0, 0.0, idx);
    ASSERT_EQ (proc->process (data), kResultOk);
    EXPECT_NEAR (proc->getEngine ().getParams ().get (kWidth), 177.0, 1e-9);
    data.unprepare ();
    deactivate ();
}

TEST_F (ProcessorFixture, RejectsGarbageState)
{
    auto stream = owned (new MemoryStream ());
    const char junk[] = "this is not a HarmonyForge state";
    stream->write ((void*) junk, sizeof junk, nullptr);
    stream->seek (0, IBStream::kIBSeekSet, nullptr);
    EXPECT_NE (proc->setState (stream), kResultOk);
}

TEST_F (ProcessorFixture, ProcessesAndAppliesParameterChangesAndPrograms)
{
    activate (48000.0, 512);
    HostProcessData data;
    data.prepare (*proc, 512, kSample32);
    ParameterChanges changes;
    data.inputParameterChanges = &changes;
    int32 idx = 0;
    // program change -> factory preset 5 (tight doubles: tight mode on)
    if (auto* q = changes.addParameterData (kProgram, idx))
        q->addPoint (0, findParam (kProgram)->toNormalized (5), idx);
    if (auto* q = changes.addParameterData (kMasterTrim, idx))
        q->addPoint (0, findParam (kMasterTrim)->toNormalized (-6.0), idx);
    for (int32 c = 0; c < 2; ++c)
        for (int32 i = 0; i < 512; ++i)
            data.inputs[0].channelBuffers32[c][i] = 0.1f * std::sin (0.05f * float (i));
    data.numSamples = 512;
    ASSERT_EQ (proc->process (data), kResultOk);
    EXPECT_DOUBLE_EQ (proc->getEngine ().getParams ().get (kTight), 1.0);
    EXPECT_DOUBLE_EQ (proc->getEngine ().getParams ().get (kMasterTrim), -6.0);
    // keep processing: output must be finite
    changes.clearQueue ();
    for (int b = 0; b < 50; ++b)
    {
        ASSERT_EQ (proc->process (data), kResultOk);
        for (int32 c = 0; c < 2; ++c)
            for (int32 i = 0; i < 512; ++i)
                ASSERT_TRUE (std::isfinite (data.outputs[0].channelBuffers32[c][i]));
    }
    data.unprepare ();
    deactivate ();
}

TEST_F (ProcessorFixture, Processes64BitAndZeroSampleFlush)
{
    SpeakerArrangement mono = SpeakerArr::kMono, stereo = SpeakerArr::kStereo;
    proc->setBusArrangements (&mono, 1, &stereo, 1);
    ProcessSetup setup {kOffline, kSample64, 256, 96000.0};
    ASSERT_EQ (proc->setupProcessing (setup), kResultOk);
    ASSERT_EQ (proc->setActive (true), kResultOk);
    HostProcessData data;
    data.prepare (*proc, 256, kSample64);
    data.numSamples = 0;
    EXPECT_EQ (proc->process (data), kResultOk); // parameter flush call
    data.numSamples = 256;
    for (int b = 0; b < 20; ++b)
        EXPECT_EQ (proc->process (data), kResultOk);
    data.unprepare ();
    proc->setActive (false);
}

TEST (Controller, ParametersStateAndUndo)
{
    auto ctl = owned (new Controller ());
    ASSERT_EQ (ctl->initialize (nullptr), kResultOk);
    EXPECT_EQ (ctl->getParameterCount (), int32 (paramTable ().size ()));

    ParameterInfo info {};
    bool foundBypass = false, foundProgram = false;
    for (int32 i = 0; i < ctl->getParameterCount (); ++i)
    {
        ASSERT_EQ (ctl->getParameterInfo (i, info), kResultOk);
        if (info.flags & ParameterInfo::kIsBypass)
            foundBypass = info.id == kBypass;
        if (info.flags & ParameterInfo::kIsProgramChange)
            foundProgram = info.id == kProgram;
    }
    EXPECT_TRUE (foundBypass);
    EXPECT_TRUE (foundProgram);

    // string conversion goes through the shared table
    String128 str {};
    ASSERT_EQ (ctl->getParamStringByValue (voiceParam (0, kVDegree), findParam (voiceParam (0, kVDegree))->toNormalized (9), str),
               kResultOk);
    char ascii[128];
    UString (str, 128).toAscii (ascii, 128);
    EXPECT_STREQ (ascii, "3rd Above");

    // component state from a processor-format stream
    ParamSnapshot s = factorySnapshot (2);
    s.set (kWidth, 155.0);
    auto stream = owned (new MemoryStream ());
    ASSERT_TRUE (writeState (stream, s, 42u));
    stream->seek (0, IBStream::kIBSeekSet, nullptr);
    ASSERT_EQ (ctl->setComponentState (stream), kResultOk);
    EXPECT_NEAR (ctl->getPlain (kWidth), 155.0, 1e-9);
    EXPECT_FALSE (ctl->presetModified ());

    // undo/redo of a user edit
    ctl->editPlain (kWidth, 40.0);
    EXPECT_NEAR (ctl->getPlain (kWidth), 40.0, 1e-9);
    EXPECT_TRUE (ctl->presetModified ());
    ASSERT_TRUE (ctl->canUndo ());
    ctl->undo ();
    EXPECT_NEAR (ctl->getPlain (kWidth), 155.0, 1e-9);
    ctl->redo ();
    EXPECT_NEAR (ctl->getPlain (kWidth), 40.0, 1e-9);

    // A/B compare
    ctl->selectSlot (1);
    ctl->editPlain (kWidth, 180.0);
    ctl->selectSlot (0);
    EXPECT_NEAR (ctl->getPlain (kWidth), 40.0, 1e-9);
    ctl->selectSlot (1);
    EXPECT_NEAR (ctl->getPlain (kWidth), 180.0, 1e-9);

    // factory preset through the program-change parameter
    ctl->loadFactoryPreset (4);
    EXPECT_EQ (ctl->presetName (), factoryPresets ()[4].name);
    EXPECT_NEAR (ctl->getPlain (voiceParam (0, kVSemis)), 24.0, 1e-9); // +12 st

    // copy/paste text round trip
    const std::string text = ctl->settingsToText ();
    ctl->editPlain (voiceParam (1, kVPan), -77.0);
    ASSERT_TRUE (ctl->settingsFromText (text, "x"));
    EXPECT_NEAR (ctl->getPlain (voiceParam (1, kVPan)), 20.0, 1e-9);

    // controller state round trip (preset name, editor scale)
    ctl->uiScale = 1.25;
    auto cs = owned (new MemoryStream ());
    ASSERT_EQ (ctl->getState (cs), kResultOk);
    auto ctl2 = owned (new Controller ());
    ctl2->initialize (nullptr);
    cs->seek (0, IBStream::kIBSeekSet, nullptr);
    ASSERT_EQ (ctl2->setState (cs), kResultOk);
    EXPECT_DOUBLE_EQ (ctl2->uiScale, 1.25);
    EXPECT_EQ (ctl2->presetName (), ctl->presetName ());
    ctl2->terminate ();
    ctl->terminate ();
}

TEST (Controller, UnitsAndProgramList)
{
    auto ctl = owned (new Controller ());
    ASSERT_EQ (ctl->initialize (nullptr), kResultOk);
    EXPECT_EQ (ctl->getUnitCount (), 1 + kNumVoices);
    EXPECT_EQ (ctl->getProgramListCount (), 1);
    ProgramListInfo pli {};
    ASSERT_EQ (ctl->getProgramListInfo (0, pli), kResultOk);
    EXPECT_EQ (pli.programCount, int32 (factoryPresets ().size ()));
    String128 name {};
    ASSERT_EQ (ctl->getProgramName (pli.id, 1, name), kResultOk);
    char ascii[128];
    UString (name, 128).toAscii (ascii, 128);
    EXPECT_EQ (std::string (ascii), factoryPresets ()[1].name);
    ctl->terminate ();
}
