#pragma once

#include <juce_audio_processors/juce_audio_processors.h>
#include <juce_dsp/juce_dsp.h>

#include <array>
#include <atomic>
#include <vector>

//==============================================================================
namespace voxdyn
{
    inline constexpr int kNumBands  = 6;
    inline constexpr int kDeEssBand = 4;            // zero-based index of Band 5
    inline constexpr int kFftOrder  = 11;
    inline constexpr int kFftSize   = 1 << kFftOrder;
    inline constexpr int kHopSize   = kFftSize / 4; // 75 % overlap
    inline constexpr int kNumBins   = kFftSize / 2;

    inline constexpr float kMaxLookaheadMs = 10.0f;
    inline constexpr float kMaxResoCutDb   = 12.0f;

    /** Q of the corner bell that carries Band 1's static and dynamic gain. */
    inline constexpr float kHighPassBellQ = 1.0f;

    enum class BandType { highPass, peak, highShelf };

    struct BandDefaults
    {
        const char* name;
        BandType type;
        float freq, gain, q, dynRange, thresh, attack, release;
    };

    inline constexpr std::array<BandDefaults, kNumBands> kBandDefaults
    { {
        { "HPF",      BandType::highPass,  90.0f,    0.0f, 0.707f,  0.0f, -24.0f, 10.0f, 120.0f },
        { "LOW-MID",  BandType::peak,      260.0f,   0.0f, 1.4f,   -4.5f, -28.0f, 15.0f, 150.0f },
        { "MID",      BandType::peak,      520.0f,   0.0f, 1.8f,   -3.5f, -30.0f, 12.0f, 130.0f },
        { "PRESENCE", BandType::peak,      2800.0f,  0.0f, 1.2f,    3.0f, -34.0f,  8.0f, 110.0f },
        { "DE-ESSER", BandType::peak,      6500.0f,  0.0f, 3.2f,   -6.0f, -36.0f,  1.0f,  60.0f },
        { "AIR",      BandType::highShelf, 12000.0f, 0.0f, 0.707f,  2.5f, -42.0f,  6.0f, 100.0f }
    } };

    /** Highest usable filter frequency at a given processing rate. */
    inline double limitFrequency (double frequency, double rate) noexcept
    {
        return juce::jlimit (10.0, rate * 0.49, frequency);
    }

    namespace ids
    {
        inline juce::String band (int index, const char* suffix)
        {
            return "band" + juce::String (index + 1) + "_" + suffix;
        }

        inline constexpr const char* active   = "active";
        inline constexpr const char* freq     = "freq";
        inline constexpr const char* gain     = "gain";
        inline constexpr const char* q        = "q";
        inline constexpr const char* dynRange = "dynRange";
        inline constexpr const char* thresh   = "thresh";
        inline constexpr const char* attack   = "attack";
        inline constexpr const char* release  = "release";

        inline constexpr const char* outputGain        = "outputGain";
        inline constexpr const char* oversampling2x    = "oversampling2x";
        inline constexpr const char* deEssLookahead    = "deEssLookahead";
        inline constexpr const char* deEssLookaheadMs  = "deEssLookaheadMs";
        inline constexpr const char* resoEnabled       = "resoEnabled";
        inline constexpr const char* resoDepth         = "resoDepth";
        inline constexpr const char* resoSharpness     = "resoSharpness";
        inline constexpr const char* resoSelectivity   = "resoSelectivity";
        inline constexpr const char* resoMinFreq       = "resoMinFreq";
        inline constexpr const char* resoMaxFreq       = "resoMaxFreq";
        inline constexpr const char* resoDelta         = "resoDelta";
    }

    //==============================================================================
    /** Two-channel state of a trapezoidal state-variable filter. Its magnitude response equals the
        bilinear biquad with the same settings, but it stays stable and click-free while its
        coefficients change on every sample. */
    struct StereoSvf
    {
        std::array<float, 2> s1 {}, s2 {};

        void reset() noexcept { s1.fill (0.0f); s2.fill (0.0f); }

        /** Advances one channel, giving the band-pass (v1) and low-pass (v2) outputs. */
        void tick (size_t ch, float in, float a1, float a2, float a3, float& v1, float& v2) noexcept
        {
            const auto v3 = in - s2[ch];
            v1 = a1 * s1[ch] + a2 * v3;
            v2 = s2[ch] + a2 * s1[ch] + a3 * v3;
            s1[ch] = 2.0f * v1 - s1[ch];
            s2[ch] = 2.0f * v2 - s2[ch];
        }
    };

    //==============================================================================
    /** One dynamic band: side-chain band-pass detector, envelope follower and modulated filter. */
    class DynamicBand
    {
    public:
        static constexpr int kTick = 16; // control interval, in processing-rate samples

        struct Settings
        {
            bool active = true;
            float freq = 1000.0f, gain = 0.0f, q = 1.0f, dynRange = 0.0f;
            float thresh = -24.0f, attack = 10.0f, release = 100.0f;
        };

        void prepare (BandType newType, double newRate) noexcept;
        void reset() noexcept;
        void setSettings (const Settings& s) noexcept { settings = s; }

        /** Recomputes ramp targets. Call once every kTick samples. */
        void beginTick() noexcept;

        /** Filters audio in place, taking its detector signal from the key inputs. */
        void process (float* left, float* right,
                      const float* keyLeft, const float* keyRight, int numSamples) noexcept;

        float getDynamicGainDb() const noexcept { return dynamicDb; }

    private:
        struct Ramp
        {
            float value = 0.0f, target = 0.0f, step = 0.0f;
            void snap (float v) noexcept { value = target = v; step = 0.0f; }
            void aim (float v) noexcept  { value = target; target = v; step = (v - value) / (float) kTick; }
            float next() noexcept        { value += step; return value; }
        };

        void updateSmoothedSettings (bool snap) noexcept;

        BandType type = BandType::peak;
        double rate = 48000.0;
        Settings settings;
        bool needsSnap = true;

        float smoothing = 1.0f;
        float logFreq = 0.0f, gainDb = 0.0f, logQ = 0.0f, rangeDb = 0.0f, threshDb = 0.0f, activeMix = 1.0f;

        float lastAttack = -1.0f, lastRelease = -1.0f, attackCoeff = 1.0f, releaseCoeff = 1.0f;
        float envelope = 0.0f, dynamicDb = 0.0f;
        float keyA1 = 0.0f, keyA2 = 0.0f, keyA3 = 0.0f, keyK = 1.0f;

        Ramp g, invQ, amp, sqrtAmp, mix;
        StereoSvf key, main, bell;
    };

    //==============================================================================
    /** Adaptive resonance suppressor: a 2048-point Hann STFT with 75 % overlap-add. Its latency is
        exactly kFftSize samples while enabled, and zero while disabled. */
    class ResonanceSuppressor
    {
    public:
        struct Settings
        {
            bool enabled = true, delta = false;
            float depth = 0.35f, sharpness = 0.65f, selectivity = 0.55f;
            float minFreq = 300.0f, maxFreq = 10000.0f;
        };

        ResonanceSuppressor();

        /** Must be followed by reset(). */
        void prepare (double sampleRate) noexcept;
        void reset (const Settings& s) noexcept;
        void process (float* left, float* right, int numSamples, const Settings& s) noexcept;

        /** Live attenuation per bin, in positive dB. Written by the audio thread, read by the UI. */
        float getAttenuationDb (int bin) const noexcept
        {
            return attenuation[(size_t) bin].load (std::memory_order_relaxed);
        }

    private:
        void processFrame() noexcept;
        void updateGainReduction() noexcept;
        void stop() noexcept;

        using Complex = juce::dsp::Complex<float>;

        juce::dsp::FFT fft { kFftOrder };
        Settings settings;
        double rate = 48000.0;

        std::array<float, kFftSize> window {};
        std::array<std::array<float, kFftSize>, 2> inputRing {}, outputRing {};
        std::array<Complex, kFftSize> frame {}, spectrum {};
        std::array<float, kNumBins> levelDb {}, peakDb {}, target {}, reduction {};
        std::array<double, kNumBins + 1> prefix {};

        struct Reference { int leftLo = 0, leftHi = 0, rightLo = 0, rightHi = 0; };
        std::array<Reference, kNumBins> reference {};
        int bridgeBins = 9;

        int position = 0, hopCounter = 0, primed = 0;
        bool running = false;
        float attackCoeff = 1.0f, releaseCoeff = 1.0f;
        juce::SmoothedValue<float> wetMix, deltaMix;

        std::array<std::atomic<float>, kNumBins> attenuation {};
        static_assert (std::atomic<float>::is_always_lock_free);
    };

    //==============================================================================
    /** Learns the programme level around each Smart Auto-EQ target so that the trigger can place
        its thresholds relative to the voice actually being played. */
    class LevelLearner
    {
    public:
        struct Target { float freq, q, gain, dynRange, thresholdOffset; };

        static const std::array<Target, kNumBands> targets;

        void prepare (double sampleRate) noexcept;
        void process (const float* left, const float* right, int numSamples) noexcept;

        bool hasLearned() const noexcept { return learned.load (std::memory_order_relaxed); }
        float getLevelDb (int band) const noexcept { return levels[(size_t) band].load (std::memory_order_relaxed); }

    private:
        struct Detector
        {
            float a1 = 0.0f, a2 = 0.0f, a3 = 0.0f, k = 1.0f, envelope = 0.0f, average = 0.0f;
            int updates = 0;
            StereoSvf filter;
        };

        static constexpr int kInterval = 64;
        static constexpr float kGateDb = -60.0f;

        std::array<Detector, kNumBands> detectors;
        float attackCoeff = 1.0f, releaseCoeff = 1.0f, averageCoeff = 1.0f;
        int counter = 0, updatesNeeded = 1;
        std::array<std::atomic<float>, kNumBands> levels {};
        std::atomic<bool> learned { false };
    };

    //==============================================================================
    /** Single-producer, single-consumer mono sample stream from the audio thread to the message thread. */
    template <int capacity>
    class SampleFifo
    {
    public:
        /** Stores what fits and drops the rest, so an unread FIFO never blocks the audio thread. */
        void push (const float* left, const float* right, int numSamples) noexcept
        {
            const auto scope = fifo.write (numSamples);
            int source = 0;

            scope.forEach ([&] (int index) noexcept
            {
                samples[(size_t) index] = 0.5f * (left[source] + right[source]);
                ++source;
            });
        }

        int pull (float* destination, int maxSamples) noexcept
        {
            const auto scope = fifo.read (maxSamples);
            int count = 0;
            scope.forEach ([&] (int index) noexcept { destination[count++] = samples[(size_t) index]; });
            return count;
        }

    private:
        juce::AbstractFifo fifo { capacity };
        std::array<float, (size_t) capacity> samples {};
    };

    using AnalyserFifo = SampleFifo<kFftSize * 4>;

    //==============================================================================
    /** Listens to a few seconds of the unprocessed voice and works out EQ settings for it.

        The audio thread only calls push(). Everything else, including all analysis, runs on the
        message thread. Pauses between phrases are not counted. */
    class VocalAnalyser
    {
    public:
        static constexpr float kSecondsNeeded = 8.0f;

        struct BandSettings { float freq, gain, q, dynRange, thresh; };
        using Settings = std::array<BandSettings, kNumBands>;

        void push (const float* left, const float* right, int numSamples) noexcept
        {
            if (listening.load (std::memory_order_acquire))
                fifo.push (left, right, numSamples);
        }

        void start (double sampleRate);
        void cancel() noexcept                { listening = false; }
        bool isListening() const noexcept     { return listening.load(); }

        /** Fraction of the voice needed that has been heard so far. */
        float getProgress() const noexcept;

        /** Analyses newly arrived audio. Returns true once, when enough voice has been heard. */
        bool update (double sampleRate);

        /** The settings that suit the voice heard. Valid after update() has returned true. */
        Settings calculateSettings() const;

    private:
        static constexpr int kBandsPerOctave = 12;
        static constexpr int kNumPowerBands  = 108;   // 40 Hz to about 20 kHz
        static constexpr float kLowestBandHz = 40.0f;

        struct Frame
        {
            std::array<float, kNumPowerBands> power {};
            float level = 0.0f, pitch = 0.0f; // pitch is 0 where none was found
            bool sibilant = false;
        };

        static float bandFrequency (float index) noexcept;
        void analyseFrame();
        float findPitch();
        float getLoudest() const noexcept;
        std::vector<const Frame*> getUsableFrames() const;
        static float detectorLevelDb (const Frame&, float frequency, float q) noexcept;

        SampleFifo<1 << 16> fifo;
        std::atomic<bool> listening { false };

        double rate = 0.0;
        int size = 0, filled = 0;
        std::unique_ptr<juce::dsp::FFT> fft;
        std::vector<float> window, history, transform;
        std::vector<double> cumulative;
        std::vector<Frame> frames;
        int usableFrames = 0;
    };
}

//==============================================================================
class VoxDynAudioProcessor final : public juce::AudioProcessor,
                                   private juce::Timer
{
public:
    VoxDynAudioProcessor();
    ~VoxDynAudioProcessor() override;

    void prepareToPlay (double sampleRate, int maximumBlockSize) override;
    void releaseResources() override;
    void reset() override;
    bool isBusesLayoutSupported (const BusesLayout& layouts) const override;

    using juce::AudioProcessor::processBlock;
    using juce::AudioProcessor::processBlockBypassed;
    void processBlock (juce::AudioBuffer<float>&, juce::MidiBuffer&) override;
    void processBlockBypassed (juce::AudioBuffer<float>&, juce::MidiBuffer&) override;

    juce::AudioProcessorEditor* createEditor() override;
    bool hasEditor() const override                             { return true; }

    const juce::String getName() const override                 { return "VoxDyn EQ"; }
    bool acceptsMidi() const override                           { return false; }
    bool producesMidi() const override                          { return false; }
    bool isMidiEffect() const override                          { return false; }
    double getTailLengthSeconds() const override;

    int getNumPrograms() override                               { return 1; }
    int getCurrentProgram() override                            { return 0; }
    void setCurrentProgram (int) override                       {}
    const juce::String getProgramName (int) override            { return {}; }
    void changeProgramName (int, const juce::String&) override  {}

    void getStateInformation (juce::MemoryBlock& destData) override;
    void setStateInformation (const void* data, int sizeInBytes) override;

    //==============================================================================
    /** Applies the vocal targets, with thresholds set from the learned levels when audio has been
        heard. Message thread only. */
    void applySmartAutoEq();

    /** Starts listening for ANALYZE VOCAL, or cancels if it is already listening. The settings are
        applied automatically once enough voice has been heard. Message thread only. */
    void toggleVocalAnalysis();
    bool isAnalysingVocal() const noexcept                      { return vocalAnalyser.isListening(); }
    float getVocalAnalysisProgress() const noexcept             { return vocalAnalyser.getProgress(); }

    /** Counts completed analyses, so that the editor can tell when one has just been applied. */
    int getNumVocalAnalyses() const noexcept                    { return numVocalAnalyses; }

    /** Total latency implied by the current parameter values, in samples at the host rate. */
    int calculateLatency() const noexcept;

    float getBandDynamicGainDb (int band) const noexcept;
    float getResonanceAttenuationDb (int bin) const noexcept    { return suppressor.getAttenuationDb (bin); }

    /** Rate at which the EQ filters run (twice the host rate while oversampling). */
    double getFilterRate() const noexcept                       { return filterRate.load(); }

    juce::AudioProcessorValueTreeState apvts;
    voxdyn::AnalyserFifo analyserFifo;

    /** Remembered here so that reopening the editor keeps the selection. */
    std::atomic<int> selectedBand { 3 };

private:
    static constexpr int kChunk     = 256;        // host-rate samples per internal block
    static constexpr int kOsChunk   = kChunk * 2; // the same at the oversampled rate

    struct BandParameters
    {
        std::atomic<float> *active, *freq, *gain, *q, *dynRange, *thresh, *attack, *release;
    };

    static juce::AudioProcessorValueTreeState::ParameterLayout createLayout();
    void timerCallback() override;
    void setParameter (const juce::String& parameterID, float value);
    void applyVocalAnalysis();

    void processInternal (juce::AudioBuffer<float>&, bool bypassed) noexcept;
    void processChunk (int numSamples, bool bypassed) noexcept;
    void processEq (float* left, float* right, int numSamples) noexcept;
    void configureFilterRate (bool oversampled) noexcept;
    void pushBandSettings() noexcept;
    int getLookaheadSamples() const noexcept;
    voxdyn::ResonanceSuppressor::Settings getResonanceSettings() const noexcept;
    void resetDsp() noexcept;

    std::array<BandParameters, voxdyn::kNumBands> bandParams {};
    std::atomic<float> *outputGainParam = nullptr, *oversamplingParam = nullptr,
                       *lookaheadParam = nullptr, *lookaheadMsParam = nullptr,
                       *resoEnabledParam = nullptr, *resoDepthParam = nullptr,
                       *resoSharpnessParam = nullptr, *resoSelectivityParam = nullptr,
                       *resoMinFreqParam = nullptr, *resoMaxFreqParam = nullptr,
                       *resoDeltaParam = nullptr;

    juce::dsp::Oversampling<float> oversampler;
    const int oversamplerLatency;

    std::array<voxdyn::DynamicBand, voxdyn::kNumBands> bands;
    voxdyn::ResonanceSuppressor suppressor;
    voxdyn::LevelLearner learner;
    voxdyn::VocalAnalyser vocalAnalyser;
    int numVocalAnalyses = 0;

    // Host-rate working buffers.
    std::array<std::array<float, kChunk>, 2> work {}, dry {};

    // Filter-rate copies: what the detectors see before and after the look-ahead delay.
    std::array<std::array<float, kOsChunk>, 2> undelayed {}, delayed {};

    // Look-ahead ring (filter rate), with a cross-fade between the old and new tap.
    std::array<std::vector<float>, 2> lookaheadRing;
    int lookaheadWrite = 0, lookaheadDelay = 0, lookaheadNextDelay = 0;
    float lookaheadFade = 1.0f, lookaheadFadeStep = 1.0f;

    // Dry ring (host rate) for latency-aligned bypass.
    std::array<std::vector<float>, 2> bypassRing;
    int bypassWrite = 0;

    // Mutes around an oversampling switch, when the filter rate changes and states are rebuilt.
    bool oversamplingActive = false;
    float duckGain = 1.0f, duckStep = 0.01f;
    int duckHold = 0;

    int tickPhase = 0;
    std::atomic<double> currentRate { 48000.0 }, filterRate { 48000.0 };
    juce::SmoothedValue<float, juce::ValueSmoothingTypes::Multiplicative> outputGain;
    juce::SmoothedValue<float> bypassMix;

    std::array<std::atomic<float>, voxdyn::kNumBands> bandDynamicDb {};
    int pendingLatency = -1;

    JUCE_DECLARE_NON_COPYABLE_WITH_LEAK_DETECTOR (VoxDynAudioProcessor)
};
