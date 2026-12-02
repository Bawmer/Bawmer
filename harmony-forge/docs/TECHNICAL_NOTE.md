# HarmonyForge — technical note: pitch shifting and formant preservation

## 1. Choice of algorithm

HarmonyForge shifts a *monophonic voice*, which is the case where time-domain
pitch-synchronous overlap-add (**TD-PSOLA**) does best:

| Method | Voice quality | Latency | CPU | Formants | Licence risk |
|---|---|---|---|---|---|
| **TD-PSOLA (chosen)** | Natural; keeps transients and breathiness | about 2 periods + analysis | very low | **preserved by construction** | none (own code) |
| Phase vocoder + phase locking | Phasey on voice unless very large FFTs; smears plosives | 2048–4096 samples+ | medium | needs separate envelope estimation (LPC/cepstrum) | none |
| WSOLA + resampling | Good for time-stretch; pitch shift = resample, so formants shift | low | low | not preserved (needs extra stage) | none |
| Rubber Band | Excellent | medium | medium–high | yes (R3) | **GPL** (excluded by spec) |
| SoundTouch | Fair on voice ("chorusy") | low | low | no | LGPL (needs dynamic linking) |

PSOLA cuts the signal into grains of two pitch periods, centred on glottal closure instants. Each
grain holds one impulse response of the vocal tract, which is the spectral envelope, i.e. the
formants. Re-spacing those grains changes the fundamental while leaving each grain's envelope as
it was. Formants are therefore preserved by construction, with no envelope estimation, no FFT and
very little CPU. This leaves room for four voices plus analysis well under the CPU budget.

## 2. Analysis

### 2.1 Pitch tracker (`src/analysis/PitchTracker.h`)
* The input is low-passed (two TPT SVF stages) and decimated to an analysis rate of ~11–12 kHz
  (factor `round(fs / 12000)`, so 4 at 44.1/48 kHz and 16 at 176.4/192 kHz).
* **YIN:** every ~4 ms the tracker evaluates the difference function over a sliding window. The
  window is 23.5 ms in Fast, 34 ms in Balanced and 60 ms in High, and is long enough for two
  periods of the lowest F0 in that mode. It then computes the cumulative-mean-normalised
  difference, applies the absolute threshold (0.15) with a walk to the local minimum, and does
  parabolic interpolation.
* **PYIN-style decisions:**
  * Voicing uses hysteresis on aperiodicity (enter at < 0.20, stay while < 0.35) plus an energy
    gate (about −52 dBFS).
  * Continuity: if the new lag is a 2× or 3× multiple of the previous period and that period
    still has a good dip, the tracker keeps it. A move to a *shorter* lag, such as an octave jump
    up, is trusted.
  * A 3-point median removes isolated spikes.
* Each frame is time-stamped at its window centre. `at(t)` interpolates F0 between frames.
* Measured accuracy on synthetic vowels: ≤ 6 cents from 70 Hz to 1 kHz (unit test
  `PitchTracker.TracksVocalRangeWithin10Cents`).

### 2.2 Pitch marks (`AnalysisBuffer::extendMarks`)
* In voiced regions, the next mark is predicted one period after the previous one. It is then
  refined by **maximising the normalised cross-correlation** between one period of a 900 Hz
  low-passed copy around the previous mark and the candidate position (±P/8). This keeps the
  marks phase-consistent from period to period, which removes the period-doubling ("growl") that
  simple peak picking produces on formant-rich vowels. The inner loop runs on contiguous scratch
  buffers so it vectorises, and the window energy is updated incrementally.
* At voiced onsets, the first mark anchors on the strongest positive peak.
* In unvoiced regions, marks lie on a fixed 4 ms grid and are flagged unvoiced.

### 2.3 Key detection (`src/analysis/KeyDetector.h`)
* Voiced frames are added to a pitch-class histogram, weighted by duration × confidence × how
  close the note is to its semitone centre. The histogram has a 25 s memory.
* The histogram is correlated with the 24 Krumhansl–Kessler major/minor profiles. A new key
  replaces the current one only if its correlation is ≥ 0.04 higher (hysteresis).
* Confidence combines the correlation margin with the amount of evidence. The detected key
  drives diatonic intervals once confidence reaches 0.12; until then the manual Root/Scale is
  used.

## 3. Synthesis (`PsolaVoice`)
For each harmony voice and each **synthesis mark** `s` (in output time):
1. `ta = s − D` is the analysis time being reproduced, where `D` is the plug-in latency.
2. Take the analysis mark nearest `ta` whose grain is already fully available. Its period is `Pa`.
3. **Voiced:** cut a Hann-windowed grain of half-length `Lh = min(Pa, LhMax)` around that mark and
   overlap-add it at `s`. The next synthesis mark goes at `s + Pa / ratio`. For downward shifts
   the grains are spaced wider than they are long, which leaves clean gaps (a longer closed
   phase). This is the physically right result, and it avoids the residue of the original pitch
   that longer grains would leave behind.
4. **Unvoiced:** take the grain at exactly `ta` with a constant hop equal to its half-length.
   This is an identity overlap-add, so **consonants and breaths pass through unshifted**. A
   per-voice crossfade (about 5 ms) between the PSOLA output and the delayed source, at −3 dB,
   switches on the tracker's voicing flag. Lyrics stay intelligible, and a sibilant is not
   multiplied by four at full level.
5. The output is normalised by the overlap-window sum wherever the sum exceeds 1 (upward shifts).
   It is never boosted in gaps. A tabulated Hann window replaces per-sample `cos()`.

### 3.1 Formant preservation and formant shift
* **Preserved (default):** each grain is copied sample for sample, so its spectral envelope is
  unchanged while the grain spacing sets the new F0.
* **Formant shift (±4 st per voice):** the grain is **resampled** with cubic Hermite
  interpolation (linear in Fast mode) by `2^(shift/12)`. The envelope moves without changing the
  pitch, because pitch still comes from the grain spacing. The grain half-length is reduced so
  that `Lh × factor` stays inside the latency budget.
* **Formant Preservation off:** the resampling factor is multiplied by the pitch ratio, which
  gives the classic "chipmunk / monster" resampling sound.
* Humanize adds a small random formant offset per note (±0.35 st × amount), so doubles sound like
  different throats.

Unit tests check this behaviour (`Engine.FormantsArePreserved`, `Engine.FormantShiftMovesEnvelope`):
* With formant lock, the spectral centroid stays within 10 % of the input for a +7 st shift.
* With formant lock off, the centroid rises by more than 12 % relative to the locked result.
* A ±4 st formant shift moves the centroid by ±8 % or more with the pitch unchanged.

## 4. Latency and quality modes
The latency is `D = max(2·LhMax, LhMax + W/2) + 1 ms`. The first term is the grain reach (look
back by `D`, read forward by up to `LhMax`). The second is the pitch-tracker window centre. The
value is reported exactly through `getLatencySamples()`, and the dry path is delayed by the same
amount, so the lead and the harmonies stay sample-aligned. Unit test
`Engine.LatencyIsExactAndBypassIsDelayCompensated` places an impulse exactly at `D`.

| Mode | min F0 | LhMax | YIN window | Interpolation | Latency |
|---|---|---|---|---|---|
| Fast | 85 Hz | 11.8 ms | 23.5 ms | linear | 24.6 ms |
| Balanced | 60 Hz | 25 ms | 34 ms | cubic | 51.0 ms |
| High | 50 Hz | 50 ms | 60 ms | cubic | 101.0 ms |

A quality change fades the output down over 6 ms, reconfigures and restarts analysis and
synthesis (keeping the key estimate), then fades up. The controller notifies the processor first,
so `getLatencySamples()` already reports the new value, and then calls
`restartComponent(kLatencyChanged)`.

## 5. Control path
Every 16 samples the engine reads the lead pitch at `n − D` and splits it into two parts:
* `leadSlow`: the note centre, tracked by a one-pole filter with a time constant of 80–300 ms set
  by *Tracker Smoothing*.
* `dev`: vibrato and glide, equal to `raw − slow`.

Intervals are computed relative to `leadSlow`:
* **Semitone mode:** a fixed interval.
* **Diatonic mode:** a hysteretic scale-tone tracker finds the lead's scale degree, then steps
  `n` degrees in the effective key.
* **Chord mode:** the chord-preset table (diatonic or chromatic entries).
* **MIDI Chord Follow:** the nearest held chord tones above and below the lead (V1 = nearest
  above, V2 = nearest below, V3/V4 = second nearest).
* **MIDI Fixed Notes:** the k-th held note as an absolute pitch.

The final shift is `rel − (1 − follow)·dev + own vibrato + humanize drift + ensemble`.
* Changes in interval glide over 4–54 ms, also set by *Tracker Smoothing*.
* Own vibrato fades in over about 350 ms after each note starts.
* Humanize adds up to ±12 cents of slow drift, 0–6 ms of timing offset (slew-limited to under
  ~5 cents of disturbance), ±1.5 dB of level and ±0.35 st of formant variation. All of these are
  drawn **per note** from an xorshift RNG seeded by `hash(preset seed, voice, note index)`.
  The RNG restarts on `reset()` and when the transport starts, so offline bounces repeat exactly.
  Unit test `Engine.OutputIsDeterministic` also checks that 256-sample and 37-sample blocks give
  identical output.

## 6. Real-time safety
* All buffers are allocated in `setupProcessing()`, sized for the High mode at the current rate.
  Static tables (parameters, presets, Hann window) are built before processing starts.
* `process()` performs no allocation, takes no locks and does no I/O. Parameter changes are read
  from the host queues (last point per block) and smoothed per sample (gains, pans, delays) or at
  control rate (filter frequencies in the log domain, intervals).
* Display data (pitch contour, meters, key, CPU) reaches the editor through the VST 3
  **DataExchange** API. Hosts without it get an automatic fallback to timer-driven messages
  that run off the audio thread.
* The ASan/UBSan run of the DSP test suite is clean (CI job "linux").

## 7. Known limitations
* PSOLA assumes a single voice: harmonies from polyphonic or reverberant input will warble.
  Use a dry vocal stem.
* Very breathy or creaky phonation can flip between voiced and unvoiced. The voicing crossfade
  hides most of this, and raising *Smooth* helps.
* Shifts of −24 st or more produce audible gaps (pulse-train character); that is inherent to
  PSOLA. The "Octave Doubling" chord uses ±12 st.
* There is no automatic CPU-based quality fallback: changing the quality changes the latency,
  and doing that silently mid-session would desynchronise the host.
