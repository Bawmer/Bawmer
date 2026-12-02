// CPU benchmark: 4 voices, each quality mode, 48 kHz / 512-sample blocks (and others).
// Prints the share of one CPU core used (processing time / audio time).
// usage: hf_bench [seconds]
#include "../src/dsp/HarmonyEngine.h"
#include "../tests/TestSignals.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <memory>

int main (int argc, char** argv)
{
    using namespace hf;
    const double seconds = argc > 1 ? std::atof (argv[1]) : 20.0;
    std::printf ("HarmonyForge CPU benchmark (%.0f s of audio per run, 4 voices active)\n", seconds);
    for (double sr : {44100.0, 48000.0, 96000.0})
        for (int block : {32, 512})
            for (int q = 0; q < 3; ++q)
            {
                auto in = hftest::vowel (sr, seconds, [] (double t) { return 196.0 * std::pow (2.0, (0.3 * std::sin (2 * kPi * 5.5 * t) + 2.0 * std::floor (std::fmod (t, 4.0))) / 12.0); });
                auto e = std::make_unique<HarmonyEngine> ();
                e->setParam (kQuality, q);
                e->prepare (sr, block);
                for (int v = 0; v < kNumVoices; ++v)
                {
                    e->setParam (voiceParam (v, kVEnable), 1);
                    e->setParam (voiceParam (v, kVHumanize), 40);
                    e->setParam (voiceParam (v, kVVibDepth), 10);
                    e->setParam (voiceParam (v, kVDelay), 10.0 * v);
                }
                std::vector<float> l (static_cast<size_t> (block)), r (static_cast<size_t> (block));
                const auto t0 = std::chrono::steady_clock::now ();
                for (size_t i = 0; i + size_t (block) <= in.size (); i += size_t (block))
                {
                    const float* ip[1] = {in.data () + i};
                    float* op[2] = {l.data (), r.data ()};
                    e->process (ip, 1, op, 2, block);
                }
                const double el = std::chrono::duration<double> (std::chrono::steady_clock::now () - t0).count ();
                static const char* qn[] = {"Fast", "Balanced", "High"};
                std::printf ("  %6.1f kHz  block %4d  %-8s  CPU %5.2f %% of one core   latency %6.1f ms\n", sr / 1000.0, block,
                             qn[q], 100.0 * el / seconds, 1000.0 * e->latencySamples () / sr);
            }
    return 0;
}
