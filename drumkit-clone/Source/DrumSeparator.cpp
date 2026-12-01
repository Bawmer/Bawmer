#include "DrumSeparator.h"

#include <juce_dsp/juce_dsp.h>
#include <atomic>
#include <cmath>
#include <cstring>
#include <map>
#include <mutex>
#include <thread>

#if defined (_MSC_VER)
 #define DKC_RESTRICT __restrict
#else
 #define DKC_RESTRICT __restrict__
#endif

namespace dkc
{
namespace
{
constexpr float kBnEpsilon = 0.001f;    // Keras default, as stored in the graph

//==============================================================================
float halfToFloat (uint16_t h)
{
    const uint32_t sign = (uint32_t) (h & 0x8000u) << 16;
    int exponent = (h >> 10) & 0x1f;
    uint32_t mantissa = h & 0x3ffu;
    uint32_t bits;
    if (exponent == 0)
    {
        if (mantissa == 0)
            bits = sign;
        else
        {
            exponent = 1;
            while ((mantissa & 0x400u) == 0) { mantissa <<= 1; --exponent; }
            mantissa &= 0x3ffu;
            bits = sign | ((uint32_t) (exponent + 127 - 15) << 23) | (mantissa << 13);
        }
    }
    else if (exponent == 31)
        bits = sign | 0x7f800000u | (mantissa << 13);
    else
        bits = sign | ((uint32_t) (exponent + 127 - 15) << 23) | (mantissa << 13);
    float f;
    std::memcpy (&f, &bits, 4);
    return f;
}

/** Runs fn (begin, end, threadIndex) over [0, n) on all cores. */
template <typename Fn>
void parallelFor (int n, Fn&& fn)
{
    const int threads = juce::jlimit (1, 16, juce::jmin (n, (int) std::thread::hardware_concurrency()));
    if (threads <= 1)
    {
        fn (0, n, 0);
        return;
    }
    std::vector<std::thread> pool;
    std::atomic<int> next { 0 };
    constexpr int chunk = 1;
    for (int t = 0; t < threads; ++t)
        pool.emplace_back ([&, t]
        {
            for (;;)
            {
                const int begin = next.fetch_add (chunk);
                if (begin >= n) break;
                fn (begin, juce::jmin (n, begin + chunk), t);
            }
        });
    for (auto& th : pool)
        th.join();
}

/** C[M][N] (row stride ldc) = bias + A[M][K] * B[K][N] */
void gemm (int M, int N, int K, const float* DKC_RESTRICT A, const float* DKC_RESTRICT B,
           const float* DKC_RESTRICT bias, float* DKC_RESTRICT C, int ldc)
{
    int m = 0;
    for (; m + 4 <= M; m += 4)
    {
        float* DKC_RESTRICT c0 = C + (size_t) m * ldc;
        float* DKC_RESTRICT c1 = c0 + ldc;
        float* DKC_RESTRICT c2 = c1 + ldc;
        float* DKC_RESTRICT c3 = c2 + ldc;
        for (int n = 0; n < N; ++n)
            c0[n] = c1[n] = c2[n] = c3[n] = bias[n];

        const float* a0 = A + (size_t) m * K;
        const float* a1 = a0 + K;
        const float* a2 = a1 + K;
        const float* a3 = a2 + K;
        for (int k = 0; k < K; ++k)
        {
            const float x0 = a0[k], x1 = a1[k], x2 = a2[k], x3 = a3[k];
            if (x0 == 0.0f && x1 == 0.0f && x2 == 0.0f && x3 == 0.0f)
                continue;   // zero padding at the edges
            const float* DKC_RESTRICT b = B + (size_t) k * N;
            for (int n = 0; n < N; ++n)
            {
                const float w = b[n];
                c0[n] += x0 * w;
                c1[n] += x1 * w;
                c2[n] += x2 * w;
                c3[n] += x3 * w;
            }
        }
    }
    for (; m < M; ++m)
    {
        float* DKC_RESTRICT c = C + (size_t) m * ldc;
        for (int n = 0; n < N; ++n)
            c[n] = bias[n];
        const float* a = A + (size_t) m * K;
        for (int k = 0; k < K; ++k)
        {
            const float x = a[k];
            if (x == 0.0f) continue;
            const float* DKC_RESTRICT b = B + (size_t) k * N;
            for (int n = 0; n < N; ++n)
                c[n] += x * b[n];
        }
    }
}

/** Height (time) x width (frequency) x channels, channels innermost. */
struct Tensor
{
    int h = 0, w = 0, c = 0;
    std::vector<float> d;

    void resize (int H, int W, int C)    { h = H; w = W; c = C; d.assign ((size_t) H * W * C, 0.0f); }
    float* at (int y, int x)             { return d.data() + ((size_t) y * w + x) * c; }
    const float* at (int y, int x) const { return d.data() + ((size_t) y * w + x) * c; }
};
} // namespace

//==============================================================================
struct DrumSeparator::Net
{
    struct Conv { int k = 5, cin = 0, cout = 0; std::vector<float> w, b; };     // w: [k][k][cin][cout]
    struct Deconv
    {
        int cin = 0, cout = 0;
        std::vector<float> phase[4];    // per output parity (py*2+px): [taps][cin][cout]
        std::vector<float> b;
    };
    struct Norm { std::vector<float> scale, shift; };

    Conv enc[6], last;
    Deconv dec[6];
    Norm bn[12];
};

namespace
{
using Net = DrumSeparator::Net;

// transposed-conv taps for one output parity: kernel index and input offset
// (output o = 2q + p gets input i = q + d through kernel tap k, d = (p + 1 - k) / 2)
struct Taps { int n; int k[3]; int d[3]; };
const Taps kTaps[2] = { { 2, { 1, 3, 0 }, { 0, -1, 0 } }, { 3, { 0, 2, 4 }, { 1, 0, -1 } } };

std::shared_ptr<Net> parseModel (const juce::MemoryBlock& data, juce::String& error)
{
    juce::MemoryInputStream in (data, false);
    char magic[4] = {};
    in.read (magic, 4);
    if (std::memcmp (magic, "DKCU", 4) != 0 || in.readInt() != 1)
    {
        error = "drums-unet.bin is not a Drumkit Clone model file";
        return nullptr;
    }

    struct Raw { std::vector<int> dims; std::vector<float> v; };
    std::map<std::string, Raw> tensors;
    const int count = in.readInt();
    for (int t = 0; t < count && ! in.isExhausted(); ++t)
    {
        const int nameLen = in.readInt();
        std::string name ((size_t) juce::jlimit (0, 256, nameLen), '\0');
        in.read (name.data(), (int) name.size());
        Raw raw;
        const int ndims = in.readInt();
        size_t total = 1;
        for (int i = 0; i < juce::jlimit (0, 8, ndims); ++i)
        {
            raw.dims.push_back (in.readInt());
            total *= (size_t) juce::jmax (0, raw.dims.back());
        }
        std::vector<uint16_t> halves (total);
        if (in.read (halves.data(), (int) (total * 2)) != (int) (total * 2))
        {
            error = "drums-unet.bin is truncated";
            return nullptr;
        }
        raw.v.resize (total);
        for (size_t i = 0; i < total; ++i)
            raw.v[i] = halfToFloat (juce::ByteOrder::swapIfBigEndian (halves[i]));
        tensors[name] = std::move (raw);
    }

    auto get = [&] (const std::string& name) -> const Raw*
    {
        auto it = tensors.find (name);
        return it != tensors.end() ? &it->second : nullptr;
    };

    auto net = std::make_shared<Net>();
    auto loadConv = [&] (Net::Conv& c, const std::string& name)
    {
        auto* k = get (name + "/kernel");
        auto* b = get (name + "/bias");
        if (k == nullptr || b == nullptr || k->dims.size() != 4) return false;
        c.k = k->dims[0]; c.cin = k->dims[2]; c.cout = k->dims[3];
        c.w = k->v; c.b = b->v;
        return true;
    };
    auto loadDeconv = [&] (Net::Deconv& c, const std::string& name)
    {
        auto* k = get (name + "/kernel");      // [5][5][cout][cin]
        auto* b = get (name + "/bias");
        if (k == nullptr || b == nullptr || k->dims.size() != 4 || k->dims[0] != 5) return false;
        c.cout = k->dims[2]; c.cin = k->dims[3]; c.b = b->v;
        for (int py = 0; py < 2; ++py)
            for (int px = 0; px < 2; ++px)
            {
                const auto& ty = kTaps[py];
                const auto& tx = kTaps[px];
                auto& p = c.phase[py * 2 + px];
                p.assign ((size_t) ty.n * tx.n * c.cin * c.cout, 0.0f);
                for (int a = 0; a < ty.n; ++a)
                    for (int bb = 0; bb < tx.n; ++bb)
                        for (int ci = 0; ci < c.cin; ++ci)
                            for (int co = 0; co < c.cout; ++co)
                                p[(((size_t) a * tx.n + bb) * c.cin + ci) * c.cout + co]
                                    = k->v[(((size_t) ty.k[a] * 5 + tx.k[bb]) * c.cout + co) * c.cin + ci];
            }
        return true;
    };
    auto loadNorm = [&] (Net::Norm& nrm, const std::string& name)
    {
        auto* g = get (name + "/gamma");
        auto* be = get (name + "/beta");
        auto* m = get (name + "/moving_mean");
        auto* v = get (name + "/moving_variance");
        if (g == nullptr || be == nullptr || m == nullptr || v == nullptr) return false;
        for (size_t i = 0; i < g->v.size(); ++i)
        {
            const float s = g->v[i] / std::sqrt (v->v[i] + kBnEpsilon);
            nrm.scale.push_back (s);
            nrm.shift.push_back (be->v[i] - m->v[i] * s);
        }
        return true;
    };

    bool ok = true;
    for (int i = 0; i < 6; ++i)
    {
        ok &= loadConv (net->enc[i], "conv2d_" + std::to_string (7 + i));
        ok &= loadDeconv (net->dec[i], "conv2d_transpose_" + std::to_string (6 + i));
    }
    ok &= loadConv (net->last, "conv2d_13");
    for (int i = 0; i < 12; ++i)
        ok &= loadNorm (net->bn[i], "batch_normalization_" + std::to_string (12 + i));
    if (! ok)
    {
        error = "drums-unet.bin is missing layers";
        return nullptr;
    }
    return net;
}

//==============================================================================
// layers

void convStride2 (const Tensor& in, Tensor& out, const Net::Conv& L)
{
    out.resize (in.h / 2, in.w / 2, L.cout);
    const int K = 25 * L.cin;
    constexpr int tile = 32;
    const int threads = juce::jmax (1, (int) std::thread::hardware_concurrency());
    std::vector<std::vector<float>> buffers ((size_t) juce::jmin (16, threads) + 1);

    parallelFor (out.h, [&] (int y0, int y1, int t)
    {
        auto& A = buffers[(size_t) juce::jmin ((int) buffers.size() - 1, t)];
        A.resize ((size_t) tile * K);
        for (int oy = y0; oy < y1; ++oy)
            for (int ox0 = 0; ox0 < out.w; ox0 += tile)
            {
                const int cnt = juce::jmin (tile, out.w - ox0);
                for (int i = 0; i < cnt; ++i)
                {
                    float* a = A.data() + (size_t) i * K;
                    const int ox = ox0 + i;
                    for (int ky = 0; ky < 5; ++ky)
                    {
                        const int iy = 2 * oy + ky - 1;     // SAME padding: 1 before, 2 after
                        for (int kx = 0; kx < 5; ++kx)
                        {
                            const int ix = 2 * ox + kx - 1;
                            float* dst = a + (ky * 5 + kx) * L.cin;
                            if (iy >= 0 && iy < in.h && ix >= 0 && ix < in.w)
                                std::memcpy (dst, in.at (iy, ix), sizeof (float) * (size_t) L.cin);
                            else
                                std::memset (dst, 0, sizeof (float) * (size_t) L.cin);
                        }
                    }
                }
                gemm (cnt, L.cout, K, A.data(), L.w.data(), L.b.data(), out.at (oy, ox0), L.cout);
            }
    });
}

void deconvStride2 (const Tensor& in, Tensor& out, const Net::Deconv& L)
{
    out.resize (in.h * 2, in.w * 2, L.cout);
    constexpr int tile = 32;
    const int threads = juce::jmin (16, juce::jmax (1, (int) std::thread::hardware_concurrency()));
    struct Scratch { std::vector<float> A, C; };
    std::vector<Scratch> scratch ((size_t) threads + 1);

    parallelFor (out.h, [&] (int y0, int y1, int t)
    {
        auto& s = scratch[(size_t) juce::jmin ((int) scratch.size() - 1, t)];
        for (int oy = y0; oy < y1; ++oy)
        {
            const int py = oy & 1, qy = oy >> 1;
            const auto& ty = kTaps[py];
            for (int px = 0; px < 2; ++px)
            {
                const auto& tx = kTaps[px];
                const int K = ty.n * tx.n * L.cin;
                const auto& W = L.phase[py * 2 + px];
                s.A.resize ((size_t) tile * K);
                s.C.resize ((size_t) tile * L.cout);
                for (int qx0 = 0; qx0 < in.w; qx0 += tile)
                {
                    const int cnt = juce::jmin (tile, in.w - qx0);
                    for (int i = 0; i < cnt; ++i)
                    {
                        float* a = s.A.data() + (size_t) i * K;
                        for (int a1 = 0; a1 < ty.n; ++a1)
                        {
                            const int iy = qy + ty.d[a1];
                            for (int b1 = 0; b1 < tx.n; ++b1)
                            {
                                const int ix = qx0 + i + tx.d[b1];
                                float* dst = a + (a1 * tx.n + b1) * L.cin;
                                if (iy >= 0 && iy < in.h && ix >= 0 && ix < in.w)
                                    std::memcpy (dst, in.at (iy, ix), sizeof (float) * (size_t) L.cin);
                                else
                                    std::memset (dst, 0, sizeof (float) * (size_t) L.cin);
                            }
                        }
                    }
                    gemm (cnt, L.cout, K, s.A.data(), W.data(), L.b.data(), s.C.data(), L.cout);
                    for (int i = 0; i < cnt; ++i)
                        std::memcpy (out.at (oy, 2 * (qx0 + i) + px), s.C.data() + (size_t) i * L.cout, sizeof (float) * (size_t) L.cout);
                }
            }
        }
    });
}

inline float elu (float x)   { return x > 0.0f ? x : std::expm1 (x); }

void normElu (const Tensor& in, Tensor& out, const Net::Norm& n)      // encoder: ELU(BN(x))
{
    out.resize (in.h, in.w, in.c);
    for (size_t i = 0, total = in.d.size(); i < total; ++i)
    {
        const int ch = (int) (i % (size_t) in.c);
        out.d[i] = elu (in.d[i] * n.scale[(size_t) ch] + n.shift[(size_t) ch]);
    }
}

void eluNormInPlace (Tensor& t, const Net::Norm& n)                    // decoder: BN(ELU(x))
{
    for (size_t i = 0, total = t.d.size(); i < total; ++i)
    {
        const int ch = (int) (i % (size_t) t.c);
        t.d[i] = elu (t.d[i]) * n.scale[(size_t) ch] + n.shift[(size_t) ch];
    }
}

Tensor concat (const Tensor& a, const Tensor& b)
{
    Tensor out;
    out.resize (a.h, a.w, a.c + b.c);
    for (int y = 0; y < a.h; ++y)
        for (int x = 0; x < a.w; ++x)
        {
            float* dst = out.at (y, x);
            std::memcpy (dst, a.at (y, x), sizeof (float) * (size_t) a.c);
            std::memcpy (dst + a.c, b.at (y, x), sizeof (float) * (size_t) b.c);
        }
    return out;
}

std::mutex modelMutex;
std::shared_ptr<const Net> cachedModel;
juce::String cachedError;
bool modelTried = false;
} // namespace

//==============================================================================
juce::Array<juce::File> DrumSeparator::modelSearchPaths()
{
    juce::Array<juce::File> paths;
    const auto env = juce::SystemStats::getEnvironmentVariable ("DKC_MODEL_PATH", {});
    if (env.isNotEmpty())
        paths.add (juce::File (env));

    // the plug-in binary sits in <bundle>/Contents/<arch>/; the model in <bundle>/Contents/Resources
    const auto binary = juce::File::getSpecialLocation (juce::File::currentExecutableFile);
    const auto dir = binary.getParentDirectory();
    paths.add (dir.getSiblingFile ("Resources").getChildFile ("drums-unet.bin"));
    paths.add (dir.getChildFile ("drums-unet.bin"));
    paths.add (dir.getChildFile ("Resources").getChildFile ("drums-unet.bin"));
   #ifdef DKC_SOURCE_DIR
    paths.add (juce::File (DKC_SOURCE_DIR).getChildFile ("Resources").getChildFile ("drums-unet.bin"));
   #endif
    return paths;
}

std::shared_ptr<const DrumSeparator::Net> DrumSeparator::loadModel (juce::String& error)
{
    const std::lock_guard<std::mutex> lock (modelMutex);
    if (! modelTried)
    {
        modelTried = true;
        juce::File found;
        for (auto& f : modelSearchPaths())
            if (f.existsAsFile()) { found = f; break; }

        if (found == juce::File())
            cachedError = "AI drum model not found - keep drums-unet.bin in the plug-in's Resources folder";
        else
        {
            juce::MemoryBlock data;
            if (! found.loadFileAsData (data))
                cachedError = "Couldn't read " + found.getFullPathName();
            else
                cachedModel = parseModel (data, cachedError);
        }
    }
    if (cachedModel == nullptr)
        error = cachedError;
    return cachedModel;
}

bool DrumSeparator::isModelAvailable()
{
    juce::String ignored;
    return loadModel (ignored) != nullptr;
}

void DrumSeparator::runNet (const Net& net, const float* spectrogram, int T, int F, float* mask)
{
    Tensor input;
    input.resize (T, F, 2);
    std::memcpy (input.d.data(), spectrogram, sizeof (float) * input.d.size());

    // encoder: keep each conv's raw output for the skip connections
    Tensor conv[6], act;
    const Tensor* x = &input;
    for (int i = 0; i < 6; ++i)
    {
        convStride2 (*x, conv[i], net.enc[i]);
        if (i < 5)
        {
            normElu (conv[i], act, net.bn[i]);
            x = &act;
        }
    }
    // (the 6th BN/activation is unused in the trained graph: the decoder starts from conv6)

    Tensor up, merged;
    deconvStride2 (conv[5], up, net.dec[0]);
    eluNormInPlace (up, net.bn[6]);
    for (int i = 1; i < 6; ++i)
    {
        merged = concat (conv[5 - i], up);
        deconvStride2 (merged, up, net.dec[i]);
        eluNormInPlace (up, net.bn[6 + i]);
    }

    // final 4x4 conv, dilation 2, SAME (3 before / 3 after), sigmoid
    const auto& L = net.last;
    parallelFor (T, [&] (int y0, int y1, int)
    {
        for (int y = y0; y < y1; ++y)
            for (int xIdx = 0; xIdx < F; ++xIdx)
            {
                float acc[2] = { L.b[0], L.b[1] };
                for (int ky = 0; ky < 4; ++ky)
                {
                    const int iy = y + 2 * ky - 3;
                    if (iy < 0 || iy >= T) continue;
                    for (int kx = 0; kx < 4; ++kx)
                    {
                        const int ix = xIdx + 2 * kx - 3;
                        if (ix < 0 || ix >= F) continue;
                        const float v = *up.at (iy, ix);
                        const float* w = L.w.data() + (ky * 4 + kx) * 2;
                        acc[0] += v * w[0];
                        acc[1] += v * w[1];
                    }
                }
                float* m = mask + ((size_t) y * F + xIdx) * 2;
                m[0] = 1.0f / (1.0f + std::exp (-acc[0]));
                m[1] = 1.0f / (1.0f + std::exp (-acc[1]));
            }
    });
}

//==============================================================================
juce::AudioBuffer<float> DrumSeparator::resample (const juce::AudioBuffer<float>& in, double fromRate, double toRate)
{
    if (std::abs (fromRate - toRate) < 0.01 || in.getNumSamples() == 0)
        return in;

    const double ratio = fromRate / toRate;     // input samples per output sample
    const int outLength = (int) std::ceil (in.getNumSamples() / ratio);
    juce::AudioBuffer<float> out (in.getNumChannels(), outLength);

    // windowed-sinc interpolation; when downsampling the kernel is widened to stay band-limited
    constexpr int halfTaps = 16;
    const double cutoff = juce::jmin (1.0, 1.0 / ratio);
    const int reach = (int) std::ceil (halfTaps / cutoff);
    for (int ch = 0; ch < in.getNumChannels(); ++ch)
    {
        const float* x = in.getReadPointer (ch);
        float* y = out.getWritePointer (ch);
        const int n = in.getNumSamples();
        for (int i = 0; i < outLength; ++i)
        {
            const double pos = i * ratio;
            const int centre = (int) std::floor (pos);
            double sum = 0.0, norm = 0.0;
            for (int k = centre - reach + 1; k <= centre + reach; ++k)
            {
                const double t = (pos - k) * cutoff;
                if (std::abs (t) >= halfTaps) continue;
                const double sinc = t == 0.0 ? 1.0 : std::sin (juce::MathConstants<double>::pi * t) / (juce::MathConstants<double>::pi * t);
                const double window = 0.5 + 0.5 * std::cos (juce::MathConstants<double>::pi * t / halfTaps);
                const double w = sinc * window;
                norm += w;
                if (k >= 0 && k < n)
                    sum += w * x[k];
            }
            y[i] = (float) (norm != 0.0 ? sum / norm : 0.0);
        }
    }
    return out;
}

bool DrumSeparator::processStft (const juce::AudioBuffer<float>& x, juce::AudioBuffer<float>& out,
                                 const MaskFn& maskFn, const ProgressFn& progress)
{
    constexpr int N = fftSize, H = hopSize, bins = N / 2 + 1;
    constexpr int context = 32, core = netFrames - 2 * context;   // overlap blocks so edges are never used
    const int len = x.getNumSamples();
    const int padded = N + len;                                    // N zeros in front, as in training
    const int numFrames = padded / H + 1;

    std::vector<float> window ((size_t) N);
    for (int i = 0; i < N; ++i)
        window[(size_t) i] = 0.5f - 0.5f * std::cos (juce::MathConstants<float>::twoPi * (float) i / (float) N);

    auto sampleAt = [&] (int ch, int i) { const int j = i - N; return (j >= 0 && j < len) ? x.getSample (ch, j) : 0.0f; };

    const size_t outLength = (size_t) (numFrames + 1) * H + N;
    std::vector<float> acc[2] = { std::vector<float> (outLength, 0.0f), std::vector<float> (outLength, 0.0f) };
    std::vector<float> weight (outLength, 0.0f);

    std::vector<float> spec ((size_t) netFrames * netBins * 2), mask (spec.size());
    std::vector<float> stft ((size_t) netFrames * 2 * bins * 2);    // [t][ch][bin] complex
    juce::dsp::FFT fft (12);
    std::vector<float> buf ((size_t) N * 2);

    const int numBlocks = (numFrames + core - 1) / core;
    for (int block = 0; block < numBlocks; ++block)
    {
        if (! progress ((float) block / (float) numBlocks))
            return false;

        const int first = block * core - context;
        for (int t = 0; t < netFrames; ++t)
        {
            const int f = first + t;
            for (int ch = 0; ch < 2; ++ch)
            {
                float* s = stft.data() + ((size_t) t * 2 + ch) * bins * 2;
                if (f < 0 || f >= numFrames)
                {
                    std::fill (s, s + bins * 2, 0.0f);
                }
                else
                {
                    for (int i = 0; i < N; ++i)
                        buf[(size_t) i] = sampleAt (ch, f * H + i) * window[(size_t) i];
                    std::fill (buf.begin() + N, buf.end(), 0.0f);
                    fft.performRealOnlyForwardTransform (buf.data(), true);
                    std::memcpy (s, buf.data(), sizeof (float) * bins * 2);
                }
                for (int b = 0; b < netBins; ++b)
                    spec[((size_t) t * netBins + b) * 2 + ch] = std::hypot (s[b * 2], s[b * 2 + 1]);
            }
        }

        maskFn (spec.data(), netFrames, netBins, mask.data());

        for (int t = context; t < context + core; ++t)
        {
            const int f = first + t;
            if (f < 0 || f >= numFrames)
                continue;
            for (int ch = 0; ch < 2; ++ch)
            {
                const float* s = stft.data() + ((size_t) t * 2 + ch) * bins * 2;
                // above the network's range: carry on with the mask's average over the top octave-ish
                float upper = 0.0f;
                for (int b = netBins - 512; b < netBins; ++b)
                    upper += mask[((size_t) t * netBins + b) * 2 + ch];
                upper /= 512.0f;

                for (int b = 0; b < bins; ++b)
                {
                    const float m = b < netBins ? mask[((size_t) t * netBins + b) * 2 + ch] : upper;
                    buf[(size_t) b * 2] = s[b * 2] * m;
                    buf[(size_t) b * 2 + 1] = s[b * 2 + 1] * m;
                }
                fft.performRealOnlyInverseTransform (buf.data());
                float* a = acc[ch].data() + (size_t) f * H;
                for (int i = 0; i < N; ++i)
                    a[i] += buf[(size_t) i] * window[(size_t) i];
            }
            float* w = weight.data() + (size_t) f * H;
            for (int i = 0; i < N; ++i)
                w[i] += window[(size_t) i] * window[(size_t) i];
        }
    }

    out.setSize (2, len);
    for (int ch = 0; ch < 2; ++ch)
        for (int i = 0; i < len; ++i)
        {
            const float w = weight[(size_t) (i + N)];
            out.setSample (ch, i, w > 1.0e-6f ? acc[ch][(size_t) (i + N)] / w : 0.0f);
        }
    progress (1.0f);
    return true;
}

bool DrumSeparator::separate (const juce::AudioBuffer<float>& input, double sampleRate,
                              juce::AudioBuffer<float>& drums, const ProgressFn& progress, juce::String& error)
{
    auto net = loadModel (error);
    if (net == nullptr)
        return false;
    if (input.getNumSamples() == 0)
    {
        drums.makeCopyOf (input);
        return true;
    }

    // the network wants 44.1 kHz stereo
    juce::AudioBuffer<float> stereo (2, input.getNumSamples());
    for (int ch = 0; ch < 2; ++ch)
        stereo.copyFrom (ch, 0, input, juce::jmin (ch, input.getNumChannels() - 1), 0, input.getNumSamples());
    const auto x = resample (stereo, sampleRate, modelSampleRate);

    juce::AudioBuffer<float> separated;
    const bool done = processStft (x, separated,
                                   [&net] (const float* s, int T, int F, float* m) { runNet (*net, s, T, F, m); },
                                   progress);
    if (! done)
        return false;

    auto back = resample (separated, modelSampleRate, sampleRate);
    drums.setSize (input.getNumChannels(), input.getNumSamples());
    drums.clear();
    for (int ch = 0; ch < input.getNumChannels(); ++ch)
    {
        const int n = juce::jmin (input.getNumSamples(), back.getNumSamples());
        if (input.getNumChannels() == 1)
        {
            drums.addFrom (0, 0, back, 0, 0, n, 0.5f);
            drums.addFrom (0, 0, back, 1, 0, n, 0.5f);
        }
        else
        {
            drums.copyFrom (ch, 0, back, juce::jmin (ch, 1), 0, n);
        }
    }
    return true;
}
}
