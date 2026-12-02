// Developer tool: renders the HarmonyForge editor to a PNG (offscreen, no window, no host).
// It feeds the controller a synthetic pitch contour and meter values so the screenshot shows
// a working display.  usage: hf_ui_snapshot <out.png> [scale]
#include "../src/gui/Editor.h"
#include "../src/plugin/Controller.h"

#include "vstgui/lib/coffscreencontext.h"
#include "vstgui/lib/vstguiinit.h"
#include "vstgui/lib/platform/iplatformbitmap.h"
#include "vstgui/lib/platform/platformfactory.h"

#include <cmath>
#include <cstdio>
#include <dlfcn.h>
#include <fstream>

using namespace VSTGUI;

int main (int argc, char** argv)
{
    const char* out = argc > 1 ? argv[1] : "harmonyforge.png";
    const double scale = argc > 2 ? std::atof (argv[2]) : 1.0;
#if defined(__linux__)
    VSTGUI::init (dlopen (nullptr, RTLD_LAZY));
#endif
    auto ctl = Steinberg::owned (new hf::Controller ());
    ctl->initialize (nullptr);
    ctl->loadFactoryPreset (3); // Gospel Stack

    // synthetic sung phrase: D major line with vibrato, three harmony voices
    hf::DisplayData d {};
    const int notes[] = {62, 66, 69, 71, 69, 66, 64, 62};
    int idx = 0;
    for (int block = 0; block < 25; ++block)
    {
        d.numPoints = 48;
        for (int i = 0; i < 48; ++i, ++idx)
        {
            const double t = idx * 0.005;
            const int n = notes[(idx / 150) % 8];
            const bool gap = (idx % 150) > 138;
            const float lead = gap ? 0.0f : float (n + 0.22 * std::sin (2 * 3.14159 * 5.4 * t));
            d.points[i].lead = lead;
            const float offs[4] = {n == 62 || n == 66 || n == 69 ? 4.0f : 3.0f, 7.0f, -5.0f, 0.0f};
            for (int v = 0; v < 4; ++v)
                d.points[i].voice[size_t (v)] = (lead > 0 && v < 3) ? lead + offs[v] : 0.0f;
        }
        ctl->display.push (d);
    }
    d.dryPeak = 0.45f;
    d.wetPeak = 0.3f;
    d.outPeakL = 0.6f;
    d.outPeakR = 0.55f;
    d.voicePeak[0] = 0.25f;
    d.voicePeak[1] = 0.2f;
    d.voicePeak[2] = 0.15f;
    d.leadMidi = 62.2f;
    d.voiced = 1;
    d.detectedRoot = 2;
    d.detectedMinor = 0;
    d.keyConfidence = 0.83f;
    d.effectiveRoot = 2;
    d.effectiveScale = 0;
    d.cpuLoad = 0.021f;
    d.latencySamples = 2450;
    d.sampleRate = 48000;
    d.quality = 1;
    d.numPoints = 0;
    ctl->display.push (d);

    auto editor = Steinberg::owned (new hf::gui::Editor (ctl));
    CFrame* frame = editor->createDetachedFrame ();
    editor->refreshNow ();
    auto ctx = COffscreenContext::create (CPoint (hf::gui::Editor::kW, hf::gui::Editor::kH), scale);
    if (!ctx)
        return std::fprintf (stderr, "no offscreen context\n"), 1;
    ctx->beginDraw ();
    frame->drawRect (ctx, frame->getViewSize ());
    ctx->endDraw ();
    auto bitmap = ctx->getBitmap ();
    auto png = getPlatformFactory ().createBitmapMemoryPNGRepresentation (bitmap->getPlatformBitmap ());
    std::ofstream f (out, std::ios::binary);
    f.write (reinterpret_cast<const char*> (png.data ()), std::streamsize (png.size ()));
    std::printf ("wrote %s (%zu bytes)\n", out, png.size ());
    editor->close ();
    ctl->terminate ();
    return 0;
}
