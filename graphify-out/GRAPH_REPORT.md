# Graph Report - Bawmer  (2026-11-29)

## Corpus Check
- 54 files · ~79,581 words
- Verdict: corpus is large enough that graph structure adds value.
- Unclassified: 4 file(s) not represented in the graph (top: (none) 2, .webmanifest 1, .exe 1)

## Summary
- 1505 nodes · 2684 edges · 79 communities (66 shown, 13 thin omitted)
- Extraction: 93% EXTRACTED · 7% INFERRED · 0% AMBIGUOUS · INFERRED: 195 edges (avg confidence: 0.85)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `74767bbd`
- Run `git rev-parse HEAD` and compare to check if the graph is stale.
- Run `graphify update .` after code changes (no API cost).

## Community Hubs (Navigation)
- MainPanel
- CompressorEngine
- LumenAudioProcessor
- $
- TEST
- package.json
- Prompt: Mastering-Grade Compressor DSP Engine — Mathematical Design & Implementation
- PresetManager
- CompressorParams
- desktop/app.js
- ParameterReader
- Svf
- TestMain.cpp
- LevelDetector
- steps
- .refresh
- mobile.js
- server/app.js
- PluginProcessor.cpp
- LumenLookAndFeel
- e2e.js
- PluginEditor.h
- ColorStage
- MeterBus
- renderCam
- DspCommon.h
- exporter.js
- AnalogEnvelope
- stopRecording
- DigitalEnvelope
- PluginEditor.cpp
- init
- CrossfadingDelay
- Oversampler
- clampValue
- HalfbandStage
- Displays.cpp
- Parameters.cpp
- FeedbackSolver
- ReleaseShapeTable
- LevelMeter
- PluginTests.cpp
- SlidingMax
- Compositor
- core.test.js
- live.js
- LumenAudioProcessorEditor
- LookaheadShaper
- start
- MeterSnapshot
- CrestEstimator
- MovingAverage
- DAW LIVE CAM
- flushDenormal
- validCrop
- Store
- ColorSettings
- .setParams
- LinearSmoother
- ParameterSnapshotAction
- main.js
- DelayLine
- HalfbandDesign
- AnalogModel
- BallisticsSettings
- BrushedMetal
- State
- .prepare
- .process
- EngineMode
- ScopedNoDenormals
- WavWriter
- Topology
- AutoReleaseShape
- .get
- Capture

## God Nodes (most connected - your core abstractions)
1. `CompressorEngine` - 105 edges
2. `LumenAudioProcessor` - 94 edges
3. `MainPanel` - 89 edges
4. `$` - 79 edges
5. `TEST()` - 69 edges
6. `init()` - 53 edges
7. `CompressorParams` - 52 edges
8. `ParameterReader` - 38 edges
9. `AnalogEnvelope` - 28 edges
10. `ColorStage` - 26 edges

## Surprising Connections (you probably didn't know these)
- `Design` --references--> `CrossfadingDelay`  [INFERRED]
  mastering-compressor/docs/ENGINE_NOTES.md → mastering-compressor/dsp/include/lumen/Lookahead.h
- `createWindow()` --calls--> `start()`  [EXTRACTED]
  electron/main.js → server/app.js
- `0. Existing code (context)` --references--> `CompressorParams`  [INFERRED]
  mastering-compressor/docs/DSP_ENGINE_PROMPT.md → mastering-compressor/dsp/include/lumen/CompressorEngine.h
- `8. VCA / Opto / Vari-Mu / FET (`AnalogModel`)` --references--> `AnalogModel`  [INFERRED]
  mastering-compressor/docs/ENGINE_NOTES.md → mastering-compressor/dsp/include/lumen/Envelope.h
- `6. Adaptive auto-release (`ReleaseShapeTable`, `CrestEstimator`)` --references--> `CrestEstimator`  [INFERRED]
  mastering-compressor/docs/ENGINE_NOTES.md → mastering-compressor/dsp/include/lumen/Envelope.h

## Import Cycles
- None detected.

## Communities (79 total, 13 thin omitted)

### Community 0 - "MainPanel"
Cohesion: 0.03
Nodes (61): MainPanel, amplifier, analogModel, analogSection, attack, autoGain, blend, bypass (+53 more)

### Community 1 - "CompressorEngine"
Cohesion: 0.03
Nodes (59): CompressorEngine, adaptCountdown, antiMod, antiModCoeff, autoGainCoeff, autoGainS, avgReduction, avgReductionAccum (+51 more)

### Community 2 - "LumenAudioProcessor"
Cohesion: 0.04
Nodes (24): LumenAudioProcessor, abLock, abSlots, activeSlot, applyingSnapshot, apvts, batchDepth, currentSampleRate (+16 more)

### Community 3 - "$"
Cohesion: 0.12
Nodes (47): dawPanelAspect(), goLive(), openDawGuide(), openPair(), readLiveForm(), refreshState(), syncBusy(), audio() (+39 more)

### Community 5 - "package.json"
Cohesion: 0.05
Nodes (42): { contextBridge, ipcRenderer }, isMini, build, appId, asarUnpack, files, mac, productName (+34 more)

### Community 6 - "Prompt: Mastering-Grade Compressor DSP Engine — Mathematical Design & Implementation"
Cohesion: 0.05
Nodes (41): 10. Verification and acceptance criteria, 11. Deliverables, 1. Signal model and notation, 2. Level detection, 3. Static gain computer, 4. Adaptive attack / release (the core of this task), 5. Gain-trajectory shaping and modulation distortion, 6. Lookahead (+33 more)

### Community 7 - "PresetManager"
Cohesion: 0.09
Nodes (11): MainPanel::MainPanel(), PresetManager, currentIndex, factory, FactoryPreset, name, values, onBeginLoad (+3 more)

### Community 8 - "CompressorParams"
Cohesion: 0.06
Nodes (35): CompressorParams, amplifier, analogModel, attackMs, autoGain, autoRelease, autoReleaseShape, bypass (+27 more)

### Community 9 - "desktop/app.js"
Cohesion: 0.10
Nodes (32): camSetSoon, compositor, defaultTitle(), drawMeters(), drawWave(), engine, liveLayout(), liveSources() (+24 more)

### Community 10 - "ParameterReader"
Cohesion: 0.06
Nodes (34): ParameterReader, amplifier, analogModel, attack, autoGain, blend, bypass, channelMode (+26 more)

### Community 11 - "Svf"
Cohesion: 0.09
Nodes (21): dbToGain(), DetectorTilt, gHigh, gLow, high, low, KWeighting, hp (+13 more)

### Community 12 - "TestMain.cpp"
Cohesion: 0.11
Nodes (20): main(), makeEngine(), modelParams(), noise(), peakAbs(), recoveryMs(), Registrar, registry() (+12 more)

### Community 13 - "LevelDetector"
Cohesion: 0.09
Nodes (19): DetectionMode, hybrid, peak, rms, truePeak, LevelDetector, kTruePeakDelay, meanSquare (+11 more)

### Community 14 - "steps"
Cohesion: 0.07
Nodes (29): defaults, runs-on, steps, strategy, run, env, PLUGINVAL_VERSION, jobs (+21 more)

### Community 15 - ".refresh"
Cohesion: 0.08
Nodes (20): GainHistoryView, gr, head, kPoints, level, GainReductionMeter, a, b (+12 more)

### Community 16 - "mobile.js"
Cohesion: 0.16
Nodes (28): applyCam(), begin(), calStart(), caps(), clock, connect(), gate(), keepAwake() (+20 more)

### Community 17 - "server/app.js"
Cohesion: 0.09
Nodes (24): crypto, fs, http, https, KIND, MODE_DEFAULTS, os, path (+16 more)

### Community 18 - "PluginProcessor.cpp"
Cohesion: 0.09
Nodes (12): LumenAudioProcessor::beginUndoBatch(), LumenAudioProcessor::captureParameters(), LumenAudioProcessor::commitUndoStepIfChanged(), LumenAudioProcessor::copyActiveToOther(), LumenAudioProcessor::createEditor(), LumenAudioProcessor::endUndoBatch(), LumenAudioProcessor::getActiveSlot(), LumenAudioProcessor::getBypassParameter() (+4 more)

### Community 20 - "e2e.js"
Cohesion: 0.09
Nodes (14): fs, lanAddresses(), loadCertificate(), os, path, fs, path, fs (+6 more)

### Community 21 - "PluginEditor.h"
Cohesion: 0.10
Nodes (11): Choice, attachment, box, caption, Knob, attachment, caption, slider (+3 more)

### Community 22 - "ColorStage"
Cohesion: 0.10
Nodes (16): ColorStage, amountSmoother, charSmoother, dcBlock, driveSmoother, fs, grState, kSubBlock (+8 more)

### Community 23 - "MeterBus"
Cohesion: 0.10
Nodes (16): GrHistory, gr, kSize, level, writeIndex, MeterBus, autoGainDb, detectorDb (+8 more)

### Community 24 - "renderCam"
Cohesion: 0.17
Nodes (22): camSet(), connectWs(), listUsb(), onLiveEnded(), onLiveStarted(), onMessage(), onOffer(), onShellCommand() (+14 more)

### Community 25 - "DspCommon.h"
Cohesion: 0.12
Nodes (7): ChannelMode, dualMono, midSide, stereo, LookaheadMode, classic, exact

### Community 26 - "exporter.js"
Cohesion: 0.20
Nodes (20): runExport(), buildMp4Args(), buildWavArgs(), canvasSize(), clamp(), cropFilter(), even(), f() (+12 more)

### Community 27 - "AnalogEnvelope"
Cohesion: 0.12
Nodes (14): AnalogEnvelope, attackCoeffFast, attackCoeffSlow, fastReleaseCoeff, fs, holdSamples, loopK, model (+6 more)

### Community 28 - "stopRecording"
Cohesion: 0.14
Nodes (9): calibrationFor(), elapsed(), renderRec(), stopRecording(), stopScreenRecorder(), stopUsbRecorder(), togglePause(), waitFor() (+1 more)

### Community 29 - "DigitalEnvelope"
Cohesion: 0.13
Nodes (12): DigitalEnvelope, attackCoeff, fast, fastReleaseCoeff, fs, holdCount, holdSamples, releaseScale (+4 more)

### Community 30 - "PluginEditor.cpp"
Cohesion: 0.16
Nodes (5): Choice::Choice(), MainPanel::resized(), Knob::Knob(), LumenAudioProcessorEditor::LumenAudioProcessorEditor(), Toggle::Toggle()

### Community 31 - "init"
Cohesion: 0.29
Nodes (19): chooseRegion(), composite(), connectAudio(), init(), instagramSplit(), layoutPreview(), listDevices(), loadLivePlatform() (+11 more)

### Community 32 - "CrossfadingDelay"
Cohesion: 0.13
Nodes (10): CrossfadingDelay, buffer, delay, fadeLength, fadePos, fadeSamples, hasPending, oldDelay (+2 more)

### Community 33 - "Oversampler"
Cohesion: 0.13
Nodes (11): Oversampler, designs, kMaxPad, kMaxStages, latencyBase, maxBlockSize, numStages, pad (+3 more)

### Community 35 - "HalfbandStage"
Cohesion: 0.17
Nodes (8): FirHistory, data, pos, HalfbandStage, design, downEven, downOdd, upHist

### Community 36 - "Displays.cpp"
Cohesion: 0.25
Nodes (4): drawScreen(), LevelMeter::LevelMeter(), toDb(), uiFont()

### Community 37 - "Parameters.cpp"
Cohesion: 0.20
Nodes (11): APB, APC, APF, createParameterLayout(), floatParam(), fmtDb(), fmtHz(), fmtMs() (+3 more)

### Community 38 - "FeedbackSolver"
Cohesion: 0.16
Nodes (7): FeedbackSolver, kMaxIterations, kTolerance, Result, evaluations, r, GainComputer

### Community 39 - "ReleaseShapeTable"
Cohesion: 0.14
Nodes (13): 4. True-peak detection (`TruePeak.h`), 5. Smooth hybrid detector, 6. Adaptive auto-release (`ReleaseShapeTable`, `CrestEstimator`), 7. Hold, Round 2: true peak, adaptive release, hold, smooth hybrid detector, ReleaseShapeTable, crestWeight, depthWeight (+5 more)

### Community 40 - "LevelMeter"
Cohesion: 0.14
Nodes (12): LevelMeter, clipA, clipB, holdA, holdB, holdTimeA, holdTimeB, labelA (+4 more)

### Community 41 - "PluginTests.cpp"
Cohesion: 0.33
Nodes (11): guiEdit(), hostAutomate(), main(), pump(), testGuiEditsAreUndoable(), testHistoryIndexWraps(), testPresetLoadAndABAreSingleSteps(), testStateRoundTrip() (+3 more)

### Community 42 - "SlidingMax"
Cohesion: 0.18
Nodes (8): SlidingMax, head, index, kSize, stamps, tail, values, window

### Community 43 - "Compositor"
Cohesion: 0.19
Nodes (3): Compositor, cover(), FrameSource

### Community 44 - "core.test.js"
Cohesion: 0.19
Nodes (8): clockModel(), computeSync(), fitLine(), assert, fs, os, path, test

### Community 45 - "live.js"
Cohesion: 0.23
Nodes (7): ffmpegPath(), buildLiveArgs(), explain(), LiveSession, { spawn }, targetUrl(), validTarget()

### Community 46 - "LumenAudioProcessorEditor"
Cohesion: 0.17
Nodes (4): LumenAudioProcessorEditor::resized(), LumenAudioProcessorEditor, lnf, panel

### Community 47 - "LookaheadShaper"
Cohesion: 0.18
Nodes (7): LookaheadShaper, boxA, boxB, exact, kernel, lookahead, slidingMax

### Community 48 - "start"
Cohesion: 0.32
Nodes (9): start(), attach(), finishVideo(), onBinary(), onDesktopMessage(), onPhoneMessage(), openVideo(), startRecording() (+1 more)

### Community 49 - "MeterSnapshot"
Cohesion: 0.18
Nodes (11): MeterSnapshot, autoGainDb, detectorLevelDb, gainReductionDb, inMidPeak, inputPeak, inSidePeak, loudnessMatchDb (+3 more)

### Community 50 - "CrestEstimator"
Cohesion: 0.20
Nodes (8): timeConstantToCoeff(), CrestEstimator, crestDb, meanSquare, msCoeff, peakCoeff, peakPow, smoothCoeff

### Community 51 - "MovingAverage"
Cohesion: 0.20
Nodes (7): MovingAverage, buffer, comp, length, pos, primed, sum

### Community 52 - "DAW LIVE CAM"
Cohesion: 0.18
Nodes (10): Architecture, DAW LIVE CAM, Download, Instagram 16:9 split: phone 2/3 + DAW timeline 1/3, Known limits, Live on Instagram or TikTok, Mobile 9:16 split (Reels, TikTok, Shorts), Run it (+2 more)

### Community 53 - "flushDenormal"
Cohesion: 0.22
Nodes (4): flushDenormal(), OnePole, G, s

### Community 54 - "validCrop"
Cohesion: 0.31
Nodes (5): contain(), ScreenRelay, build(), selectRegion(), validCrop()

### Community 57 - "ColorSettings"
Cohesion: 0.22
Nodes (7): ColorSettings, amount, amplifier, character, driveDb, model, transformer

### Community 58 - ".setParams"
Cohesion: 0.22
Nodes (4): OnePoleSmoother, coeff, target, value

### Community 59 - "LinearSmoother"
Cohesion: 0.22
Nodes (6): LinearSmoother, countdown, current, rampSamples, step, target

### Community 60 - "ParameterSnapshotAction"
Cohesion: 0.25
Nodes (3): ParameterSnapshotAction, after, before

### Community 61 - "main.js"
Cohesion: 0.25
Nodes (3): { app, BrowserWindow, desktopCapturer, globalShortcut, ipcMain, screen, session, shell, powerSaveBlocker, systemPreferences }, createWindow(), path

### Community 62 - "DelayLine"
Cohesion: 0.25
Nodes (4): DelayLine, buffer, delay, writePos

### Community 63 - "HalfbandDesign"
Cohesion: 0.29
Nodes (6): HalfbandDesign, k, kMaxTaps, latencyAtInputRate, polyTaps, taps

### Community 64 - "AnalogModel"
Cohesion: 0.29
Nodes (6): AnalogModel, fet, opto, variMu, vca, analogModelKnee()

### Community 65 - "BallisticsSettings"
Cohesion: 0.29
Nodes (7): BallisticsSettings, attackMs, autoRelease, holdMs, model, releaseMs, shape

### Community 66 - "BrushedMetal"
Cohesion: 0.33
Nodes (4): BrushedMetal, cache, cacheArea, cacheScale

### Community 67 - "State"
Cohesion: 0.33
Nodes (6): State, combined, fast, hold, rc, slow

### Community 71 - "EngineMode"
Cohesion: 0.40
Nodes (5): EngineMode, analog, digital, hybrid, ultraTransparent

### Community 75 - "Topology"
Cohesion: 0.50
Nodes (4): Topology, feedBack, feedForward, feedbackParams()

### Community 76 - "AutoReleaseShape"
Cohesion: 0.50
Nodes (4): AutoReleaseShape, fast, program, smooth

## Knowledge Gaps
- **466 isolated node(s):** `transformer`, `amplifier`, `driveDb`, `character`, `amount` (+461 more)
  These have ≤1 connection - possible missing edges or undocumented components. (Counts symbols only; 810 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **13 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `CompressorEngine` connect `CompressorEngine` to `LumenAudioProcessor`, `CompressorParams`, `Svf`, `TestMain.cpp`, `LevelDetector`, `ColorStage`, `MeterBus`, `DspCommon.h`, `AnalogEnvelope`, `DigitalEnvelope`, `CrossfadingDelay`, `clampValue`, `FeedbackSolver`, `ReleaseShapeTable`, `LookaheadShaper`, `MeterSnapshot`, `CrestEstimator`, `.setParams`, `LinearSmoother`, `AnalogModel`, `.prepare`?**
  _High betweenness centrality (0.288) - this node is a cross-community bridge._
- **Are the 2 inferred relationships involving `TEST()` (e.g. with `dbToGain()` and `analogModelKnee()`) actually correct?**
  _`TEST()` has 2 INFERRED edges - model-reasoned connections that need verification._
- **What connects `transformer`, `amplifier`, `driveDb` to the rest of the system?**
  _466 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `MainPanel` be split into smaller, more focused modules?**
  _Cohesion score 0.030303030303030304 - nodes in this community are weakly interconnected._
- **Why does `LumenAudioProcessor` connect `LumenAudioProcessor` to `MainPanel`, `CompressorEngine`, `.processInternal`, `PresetManager`, `PluginTests.cpp`, `ParameterReader`, `LumenAudioProcessorEditor`, `.refresh`, `PluginProcessor.cpp`, `MeterBus`, `PluginProcessor.h`, `ParameterSnapshotAction`, `PluginEditor.cpp`?**
  _High betweenness centrality (0.218) - this node is a cross-community bridge._
- **Should `CompressorEngine` be split into smaller, more focused modules?**
  _Cohesion score 0.03125 - nodes in this community are weakly interconnected._
- **Why does `MainPanel` connect `MainPanel` to `BrushedMetal`, `LumenAudioProcessor`, `PresetManager`, `LevelMeter`, `LumenAudioProcessorEditor`, `.refresh`, `PluginEditor.h`, `PluginEditor.cpp`?**
  _High betweenness centrality (0.111) - this node is a cross-community bridge._