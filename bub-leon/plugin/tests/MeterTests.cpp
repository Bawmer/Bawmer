// BUB LEON Link meter DSP tests (no JUCE). Reference cases from EBU Tech 3341 / 3342 and BS.1770-4.
#include <bubleon/Meters.h>

#include <cmath>
#include <cstdio>
#include <memory>
#include <numbers>
#include <vector>

static int failures = 0;
#define CHECK_NEAR(val, expect, tol, what)                                                            \
    do {                                                                                              \
        const double v_ = (val);                                                                      \
        if (std::abs(v_ - (expect)) > (tol)) {                                                        \
            std::printf("FAIL %s: got %.4f expected %.4f +- %.3f\n", what, v_, (double)(expect), (double)(tol)); \
            ++failures;                                                                               \
        } else std::printf("ok   %s: %.4f\n", what, v_);                                              \
    } while (0)

static void runSine(bubleon::LoudnessMeter& m, double sr, double freq, double amp, double seconds, double phase = 0) {
    const int block = 512;
    std::vector<float> buf(block);
    long long n = 0;
    const long long total = static_cast<long long>(seconds * sr);
    while (n < total) {
        const int len = static_cast<int>(std::min<long long>(block, total - n));
        for (int i = 0; i < len; ++i)
            buf[static_cast<size_t>(i)] = static_cast<float>(amp * std::sin(2 * std::numbers::pi * freq * (n + i) / sr + phase));
        m.process(buf.data(), buf.data(), len);
        n += len;
    }
}

int main() {
    for (double sr : {44100.0, 48000.0, 96000.0}) {
        auto m = std::make_unique<bubleon::LoudnessMeter>();
        m->prepare(sr);
        runSine(*m, sr, 1000.0, std::pow(10.0, -23.0 / 20.0), 20.0);
        const auto s = m->snapshot();
        char label[64];
        std::snprintf(label, sizeof label, "integrated -23 dBFS sine @%.0f", sr);
        CHECK_NEAR(s.integrated, -23.0, 0.1, label);
        std::snprintf(label, sizeof label, "momentary @%.0f", sr);
        CHECK_NEAR(s.momentary, -23.0, 0.1, label);
        std::snprintf(label, sizeof label, "short-term @%.0f", sr);
        CHECK_NEAR(s.shortTerm, -23.0, 0.1, label);
        std::snprintf(label, sizeof label, "correlation (identical channels) @%.0f", sr);
        CHECK_NEAR(s.correlation, 1.0, 1e-3, label);
    }
    {   // Gating: -36 / -23 / -36 LUFS segments
        auto m = std::make_unique<bubleon::LoudnessMeter>();
        m->prepare(48000);
        runSine(*m, 48000, 1000, std::pow(10.0, -36 / 20.0), 10);
        runSine(*m, 48000, 1000, std::pow(10.0, -23 / 20.0), 60);
        runSine(*m, 48000, 1000, std::pow(10.0, -36 / 20.0), 10);
        CHECK_NEAR(m->snapshot().integrated, -23.0, 0.1, "gated integrated (Tech 3341 style)");
    }
    {   // LRA: 20 s at -20 then 20 s at -30 => 10 LU (Tech 3342 case 1)
        auto m = std::make_unique<bubleon::LoudnessMeter>();
        m->prepare(48000);
        runSine(*m, 48000, 1000, std::pow(10.0, -20 / 20.0), 20);
        runSine(*m, 48000, 1000, std::pow(10.0, -30 / 20.0), 20);
        CHECK_NEAR(m->snapshot().lra, 10.0, 1.0, "loudness range (Tech 3342 case 1)");
    }
    {   // True peak: fs/4 sine at 45 deg: sample peak -3.01 dBFS, true peak 0 dBTP
        auto m = std::make_unique<bubleon::LoudnessMeter>();
        m->prepare(48000);
        runSine(*m, 48000, 12000, 1.0, 1.0, std::numbers::pi / 4);
        const auto s = m->snapshot();
        CHECK_NEAR(s.samplePeakDb, -3.01, 0.05, "sample peak fs/4");
        CHECK_NEAR(s.truePeakDb, 0.0, 0.5, "true peak fs/4 (4x oversampled)");
    }
    {   // K-weighting coefficients at 48 kHz (BS.1770-4 tables)
        auto k = bubleon::makeKWeighting(48000);
        CHECK_NEAR(k[0].b0, 1.53512485958697, 1e-9, "K stage1 b0");
        CHECK_NEAR(k[0].a1, -1.69065929318241, 1e-9, "K stage1 a1");
        CHECK_NEAR(k[1].a1, -1.99004745483398, 1e-9, "K stage2 a1");
    }
    {   // band meter: 40 Hz tone lands in the sub band, well above the presence band
        auto m = std::make_unique<bubleon::LoudnessMeter>();
        m->prepare(48000);
        runSine(*m, 48000, 40, 0.5, 2);
        const auto s = m->snapshot();
        if (!(s.bandsDb[0] > s.bandsDb[5] + 30)) { std::printf("FAIL band separation\n"); ++failures; }
        else std::printf("ok   band separation: sub %.1f dB vs presence %.1f dB\n", s.bandsDb[0], s.bandsDb[5]);
    }
    std::printf(failures ? "\n%d FAILURE(S)\n" : "\nall meter tests passed\n", failures);
    return failures ? 1 : 0;
}
