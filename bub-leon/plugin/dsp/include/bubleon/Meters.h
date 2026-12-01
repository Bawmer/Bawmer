// BUB LEON Link — real-time meter DSP (header-only, JUCE-independent, C++20).
//
// Loudness per ITU-R BS.1770-4: K-weighting, 400 ms momentary, 3 s short-term, gated integrated
// (-70 LUFS absolute, -10 LU relative), loudness range per EBU Tech 3342, true peak with 4x
// polyphase oversampling, phase correlation and seven band levels.
// All processing methods are allocation-free and safe to call from the audio thread after prepare().
#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <vector>

namespace bubleon {

struct Biquad {
    double b0 = 1, b1 = 0, b2 = 0, a1 = 0, a2 = 0;
    double z1 = 0, z2 = 0;
    inline double process(double x) noexcept {
        const double y = b0 * x + z1;
        z1 = b1 * x - a1 * y + z2;
        z2 = b2 * x - a2 * y;
        return y;
    }
    void reset() noexcept { z1 = z2 = 0; }
};

// BS.1770 pre-filter, designed for any sample rate from the reference analog parameters.
inline std::array<Biquad, 2> makeKWeighting(double sr) {
    std::array<Biquad, 2> f{};
    {
        const double f0 = 1681.974450955533, G = 3.999843853973347, Q = 0.7071752369554196;
        const double K = std::tan(std::numbers::pi * f0 / sr);
        const double Vh = std::pow(10.0, G / 20.0), Vb = std::pow(Vh, 0.4996667741545416);
        const double a0 = 1.0 + K / Q + K * K;
        f[0].b0 = (Vh + Vb * K / Q + K * K) / a0;
        f[0].b1 = 2.0 * (K * K - Vh) / a0;
        f[0].b2 = (Vh - Vb * K / Q + K * K) / a0;
        f[0].a1 = 2.0 * (K * K - 1.0) / a0;
        f[0].a2 = (1.0 - K / Q + K * K) / a0;
    }
    {
        const double f0 = 38.13547087602444, Q = 0.5003270373238773;
        const double K = std::tan(std::numbers::pi * f0 / sr);
        const double a0 = 1.0 + K / Q + K * K;
        f[1].b0 = 1.0; f[1].b1 = -2.0; f[1].b2 = 1.0;
        f[1].a1 = 2.0 * (K * K - 1.0) / a0;
        f[1].a2 = (1.0 - K / Q + K * K) / a0;
    }
    return f;
}

inline Biquad makeBandpass(double sr, double fc, double q) {   // RBJ constant 0 dB peak gain
    Biquad b;
    const double w0 = 2.0 * std::numbers::pi * fc / sr, alpha = std::sin(w0) / (2.0 * q), a0 = 1.0 + alpha;
    b.b0 = alpha / a0; b.b1 = 0.0; b.b2 = -alpha / a0;
    b.a1 = -2.0 * std::cos(w0) / a0; b.a2 = (1.0 - alpha) / a0;
    return b;
}

inline double toLufs(double meanSquare) noexcept {
    return meanSquare > 1e-20 ? -0.691 + 10.0 * std::log10(meanSquare) : -120.0;
}

// 4x oversampling true-peak detector: 48-tap windowed-sinc polyphase interpolator (12 taps per phase).
class TruePeak {
public:
    void prepare(double sr) {
        factor_ = sr < 96000.0 ? 4 : (sr < 192000.0 ? 2 : 1);
        const int taps = 12 * factor_;
        coeffs_.assign(static_cast<size_t>(taps), 0.0);
        const double centre = (taps - 1) / 2.0;
        for (int n = 0; n < taps; ++n) {
            const double x = (n - centre) / factor_;
            const double sinc = std::abs(x) < 1e-12 ? 1.0 : std::sin(std::numbers::pi * x) / (std::numbers::pi * x);
            const double w = 0.42 - 0.5 * std::cos(2 * std::numbers::pi * n / (taps - 1))
                           + 0.08 * std::cos(4 * std::numbers::pi * n / (taps - 1));
            coeffs_[static_cast<size_t>(n)] = sinc * w;
        }
        for (auto& h : history_) h.assign(12, 0.0);
        pos_ = {0, 0};
    }
    inline double process(int ch, double x) noexcept {
        auto& h = history_[static_cast<size_t>(ch)];
        auto& p = pos_[static_cast<size_t>(ch)];
        h[p] = x;
        double peak = std::abs(x);
        if (factor_ > 1) {
            for (int phase = 0; phase < factor_; ++phase) {
                double acc = 0.0;
                for (int k = 0; k < 12; ++k) {
                    const size_t idx = (p + 12 - static_cast<size_t>(k)) % 12;
                    acc += h[idx] * coeffs_[static_cast<size_t>(k * factor_ + phase)];
                }
                peak = std::max(peak, std::abs(acc));
            }
        }
        p = (p + 1) % 12;
        return peak;
    }
    int factor() const noexcept { return factor_; }
private:
    int factor_ = 4;
    std::vector<double> coeffs_;
    std::array<std::vector<double>, 2> history_;
    std::array<size_t, 2> pos_{0, 0};
};

struct MeterSnapshot {
    double momentary = -120, shortTerm = -120, integrated = -120, lra = 0;
    double truePeakDb = -120, samplePeakDb = -120, correlation = 1;
    std::array<double, 7> bandsDb{};
};

class LoudnessMeter {
public:
    static constexpr std::array<double, 7> kBandCentres{40.0, 125.0, 375.0, 1000.0, 3200.0, 6300.0, 12000.0};

    void prepare(double sampleRate) {
        sr_ = sampleRate;
        for (auto& ch : kw_) ch = makeKWeighting(sr_);
        tp_.prepare(sr_);
        subBlock_ = static_cast<int>(std::lround(sr_ * 0.1));    // 100 ms
        for (int b = 0; b < 7; ++b)
            for (int c = 0; c < 2; ++c) bands_[static_cast<size_t>(c)][static_cast<size_t>(b)] =
                makeBandpass(sr_, kBandCentres[static_cast<size_t>(b)], 1.0);
        reset();
    }

    void reset() {
        ring_.fill(0.0);
        ringPos_ = ringCount_ = 0;
        acc_ = 0; accN_ = 0;
        gatedBlocks_.clear(); gatedBlocks_.reserve(36000);
        stBlocks_.clear(); stBlocks_.reserve(36000);
        sumLR_ = sumLL_ = sumRR_ = 0;
        bandAcc_.fill(0.0);
        tpMax_ = spMax_ = 0;
        for (auto& ch : kw_) for (auto& f : ch) f.reset();
    }

    // Interleaving-free stereo processing; mono input passes the same pointer twice.
    void process(const float* left, const float* right, int n) noexcept {
        for (int i = 0; i < n; ++i) {
            const double l = left[i], r = right[i];
            const double kl = kw_[0][1].process(kw_[0][0].process(l));
            const double kr = kw_[1][1].process(kw_[1][0].process(r));
            acc_ += kl * kl + kr * kr;
            sumLR_ = sumLR_ * 0.99995 + l * r;
            sumLL_ = sumLL_ * 0.99995 + l * l;
            sumRR_ = sumRR_ * 0.99995 + r * r;
            spMax_ = std::max({spMax_, std::abs(l), std::abs(r)});
            tpMax_ = std::max({tpMax_, tp_.process(0, l), tp_.process(1, r)});
            const double mono = 0.5 * (l + r);
            for (size_t b = 0; b < 7; ++b) {
                const double y = bands_[0][b].process(mono);
                bandAcc_[b] += y * y;
            }
            if (++accN_ >= subBlock_) closeSubBlock();
        }
    }

    // Called from a non-audio thread is NOT allowed; call from the audio thread and copy the snapshot.
    MeterSnapshot snapshot() const {
        MeterSnapshot s;
        s.momentary = toLufs(windowMean(4));
        s.shortTerm = toLufs(windowMean(30));
        s.integrated = integrated();
        s.lra = loudnessRange();
        s.truePeakDb = tpMax_ > 0 ? 20 * std::log10(tpMax_) : -120.0;
        s.samplePeakDb = spMax_ > 0 ? 20 * std::log10(spMax_) : -120.0;
        const double den = std::sqrt(sumLL_ * sumRR_);
        s.correlation = den > 1e-12 ? sumLR_ / den : 1.0;
        s.bandsDb = bandsDb_;
        return s;
    }

    double integrated() const {
        if (gatedBlocks_.empty()) return -120.0;
        double sum = 0; size_t n = 0;
        for (double p : gatedBlocks_) if (toLufs(p) > -70.0) { sum += p; ++n; }
        if (!n) return -120.0;
        const double rel = toLufs(sum / n) - 10.0;
        double s2 = 0; size_t n2 = 0;
        for (double p : gatedBlocks_) if (toLufs(p) > -70.0 && toLufs(p) > rel) { s2 += p; ++n2; }
        return n2 ? toLufs(s2 / n2) : -120.0;
    }

    double loudnessRange() const {
        std::vector<double> l;
        l.reserve(stBlocks_.size());
        double sum = 0;
        for (double p : stBlocks_) if (toLufs(p) > -70.0) { l.push_back(toLufs(p)); sum += p; }
        if (l.size() < 2) return 0.0;
        const double rel = toLufs(sum / l.size()) - 20.0;
        std::erase_if(l, [rel](double v) { return v <= rel; });
        if (l.size() < 2) return 0.0;
        std::sort(l.begin(), l.end());
        auto pct = [&](double q) { return l[static_cast<size_t>(std::lround(q * (l.size() - 1)))]; };
        return pct(0.95) - pct(0.10);
    }

    void resetPeaks() noexcept { tpMax_ = spMax_ = 0; }

private:
    void closeSubBlock() noexcept {
        ring_[ringPos_] = acc_ / accN_;
        ringPos_ = (ringPos_ + 1) % ring_.size();
        ringCount_ = std::min(ringCount_ + 1, ring_.size());
        for (size_t b = 0; b < 7; ++b) {
            const double ms = bandAcc_[b] / accN_;
            bandsDb_[b] = ms > 1e-14 ? 10 * std::log10(ms) : -140.0;
            bandAcc_[b] = 0;
        }
        acc_ = 0; accN_ = 0;
        if (ringCount_ >= 4 && gatedBlocks_.size() < gatedBlocks_.capacity()) gatedBlocks_.push_back(windowMean(4));
        if (ringCount_ >= 30 && stBlocks_.size() < stBlocks_.capacity()) stBlocks_.push_back(windowMean(30));
    }
    double windowMean(size_t blocks) const noexcept {
        if (ringCount_ < blocks) return 0.0;
        double s = 0;
        for (size_t k = 0; k < blocks; ++k) s += ring_[(ringPos_ + ring_.size() - 1 - k) % ring_.size()];
        return s / static_cast<double>(blocks);
    }

    double sr_ = 48000;
    std::array<std::array<Biquad, 2>, 2> kw_{};   // [channel][stage]
    std::array<std::array<Biquad, 7>, 2> bands_{};
    TruePeak tp_;
    int subBlock_ = 4800;
    std::array<double, 64> ring_{};
    size_t ringPos_ = 0, ringCount_ = 0;
    double acc_ = 0; int accN_ = 0;
    std::vector<double> gatedBlocks_, stBlocks_;
    double sumLR_ = 0, sumLL_ = 0, sumRR_ = 0;
    std::array<double, 7> bandAcc_{}, bandsDb_{};
    double tpMax_ = 0, spMax_ = 0;
};

}  // namespace bubleon
