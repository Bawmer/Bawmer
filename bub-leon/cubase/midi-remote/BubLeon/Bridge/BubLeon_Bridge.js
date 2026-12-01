// BUB LEON Bridge — Cubase MIDI Remote driver script (MIDI Remote API v1, Cubase 12.0.50+ / 13 / 14 / 15 / 16)
//
// Install: Documents\Steinberg\Cubase\MIDI Remote\Driver Scripts\Local\BubLeon\Bridge\BubLeon_Bridge.js
//          (or run `bubleon install-midi-remote`), then Studio > MIDI Remote Manager > Reload Scripts.
// Ports:   two loopMIDI ports named "BUB LEON Bridge In" (backend -> Cubase) and
//          "BUB LEON Bridge Out" (Cubase -> backend).
//
// The script exposes host values through invisible custom value variables bound to the mixer bank zone,
// the output channel, the transport and the selected channel's EQ/sends. Every value Cubase reports is
// forwarded to the backend as SysEx (F0 7D 42 4C 01 <ASCII JSON> F7). The backend never assumes a value:
// it only trusts what this script reports from Cubase's callbacks.

var midiremote_api = require('midiremote_api_v1')

var SCRIPT_VERSION = '1.0.0'
var BANK_SIZE = 64
var OUTPUTS = 2
var EQ_BANDS = 4
var SENDS = 8
var HEADER = [0xF0, 0x7D, 0x42, 0x4C, 0x01]

var deviceDriver = midiremote_api.makeDeviceDriver('BubLeon', 'Bridge', 'BUB LEON')
var midiInput = deviceDriver.mPorts.makeMidiInput('BUB LEON Bridge In')
var midiOutput = deviceDriver.mPorts.makeMidiOutput('BUB LEON Bridge Out')

deviceDriver.makeDetectionUnit().detectPortPair(midiInput, midiOutput)
    .expectInputNameContains('BUB LEON Bridge In')
    .expectOutputNameContains('BUB LEON Bridge Out')

var surface = deviceDriver.mSurface
var page = deviceDriver.mMapping.makePage('BUB LEON')
var host = page.mHostAccess

// Attach the bridge handlers first, so the backend link works even if a later host binding fails.
// handle() and dump() are function declarations (hoisted); they only run after the script has loaded.
midiInput.mOnSysex = function (activeDevice, message) {
    var msg = decodeJson(message)
    if (msg) handle(activeDevice, msg)
}

page.mOnActivate = function (activeDevice) {
    lastDevice = activeDevice
    dump(activeDevice)
}

// -------------------------------------------------------------------------------- utilities
function encodeJson(obj) {
    var s = JSON.stringify(obj)
    var out = HEADER.slice()
    for (var i = 0; i < s.length; i++) {
        var c = s.charCodeAt(i)
        if (c < 0x80) {
            out.push(c)
        } else {                                  // escape as \uXXXX to stay 7-bit
            var hex = ('0000' + c.toString(16)).slice(-4)
            var esc = '\\u' + hex
            for (var k = 0; k < esc.length; k++) out.push(esc.charCodeAt(k))
        }
    }
    out.push(0xF7)
    return out
}

function decodeJson(bytes) {
    var start = 0
    if (bytes[0] === 0xF0) start = 1
    if (bytes[start] !== 0x7D || bytes[start + 1] !== 0x42 || bytes[start + 2] !== 0x4C) return null
    if (bytes[start + 3] !== 0x01) return null
    var end = bytes.length
    if (bytes[end - 1] === 0xF7) end = end - 1
    var s = ''
    for (var i = start + 4; i < end; i++) s += String.fromCharCode(bytes[i])
    try { return JSON.parse(s) } catch (e) { return null }
}

var lastDevice = null
function send(activeDevice, obj) {
    var dev = activeDevice || lastDevice
    if (!dev) return
    midiOutput.sendMidi(dev, encodeJson(obj))
}

// targets: name -> { sv: surface value, kind: 'value'|'trigger', title: optional }
var targets = {}
var commands = {}
var lastValues = {}       // name -> {n, d, u} for 'dump'
var titles = {}           // 'c.3' -> title

function makeVar(name) {
    var sv = surface.makeCustomValueVariable(name)
    sv.mOnProcessValueChange = function (activeDevice, value) {
        lastDevice = activeDevice
        var lv = lastValues[name] || {}
        lv.n = value
        lastValues[name] = lv
        send(activeDevice, { ev: 'val', t: name, n: Math.round(value * 1000000) / 1000000 })
    }
    return sv
}

function logSkip(what, e) {
    if (typeof console !== 'undefined' && console.log) console.log('BUB LEON: skipped ' + what + ': ' + e)
}

function bindValue(name, hostValue, kind) {
    if (!hostValue) return
    var sv
    try {
        sv = makeVar(name)
        page.makeValueBinding(sv, hostValue)
    } catch (e) { logSkip('value ' + name, e); return }
    // Assign without reading first: reading an unset native callback throws "DukValue is uninitialized" in Cubase.
    try {
        hostValue.mOnDisplayValueChange = function (activeDevice, activeMapping, value, units) {
            lastDevice = activeDevice
            var lv = lastValues[name] || {}
            lv.d = value
            lv.u = units
            lastValues[name] = lv
            send(activeDevice, { ev: 'val', t: name, d: value, u: units, n: lv.n })
        }
    } catch (e) { logSkip('display value ' + name, e) }
    targets[name] = { sv: sv, kind: kind || 'value' }
}

function bindCommand(category, command) {
    var key = category + '|' + command
    try {
        var sv = surface.makeCustomValueVariable('cmd:' + key)
        page.makeCommandBinding(sv, category, command)
        commands[key] = sv
    } catch (e) { logSkip('command ' + key, e) }
}

function reportTitle(name, title, activeDevice) {
    titles[name] = title
    send(activeDevice, { ev: 'title', t: name, s: title })
}

// -------------------------------------------------------------------------------- mixer bank
var zone = host.mMixConsole.makeMixerBankZone('BUB LEON Bank')
var includes = ['includeAudioChannels', 'includeInstrumentChannels', 'includeSamplerChannels',
    'includeMIDIChannels', 'includeGroupChannels', 'includeFXChannels']
for (var ii = 0; ii < includes.length; ii++) {
    if (typeof zone[includes[ii]] === 'function') zone[includes[ii]]()
}
for (var c = 0; c < BANK_SIZE; c++) {
    (function (idx) {
        var ch = zone.makeMixerBankChannel()
        var p = 'c.' + idx
        bindValue(p + '.vol', ch.mValue.mVolume)
        bindValue(p + '.pan', ch.mValue.mPan)
        bindValue(p + '.mute', ch.mValue.mMute)
        bindValue(p + '.solo', ch.mValue.mSolo)
        bindValue(p + '.sel', ch.mValue.mSelected)
        ch.mOnTitleChange = function (activeDevice, activeMapping, title) {
            lastDevice = activeDevice
            reportTitle(p, title, activeDevice)
        }
    })(c)
}

var outZone = host.mMixConsole.makeMixerBankZone('BUB LEON Outputs')
if (typeof outZone.includeOutputChannels === 'function') outZone.includeOutputChannels()
for (var o = 0; o < OUTPUTS; o++) {
    (function (idx) {
        var ch = outZone.makeMixerBankChannel()
        var p = 'o.' + idx
        bindValue(p + '.vol', ch.mValue.mVolume)
        ch.mOnTitleChange = function (activeDevice, activeMapping, title) {
            reportTitle(p, title, activeDevice)
        }
    })(o)
}

// -------------------------------------------------------------------------------- transport
var tv = host.mTransport.mValue
bindValue('t.play', tv.mStart, 'trigger')
bindValue('t.stop', tv.mStop, 'trigger')
bindValue('t.rec', tv.mRecord, 'trigger')
bindValue('t.cycle', tv.mCycleActive, 'trigger')
bindValue('t.rew', tv.mRewind, 'trigger')
bindValue('t.ffwd', tv.mForward, 'trigger')

try {
    var locator = host.mTransport.mTimeDisplay.mPrimary.mTransportLocator
    locator.mOnChange = function (activeDevice, activeMapping, time, format) {
        lastDevice = activeDevice
        send(activeDevice, { ev: 'pos', s: time, f: format })
    }
} catch (e) { /* older API: position read-back unavailable (reported as unknown) */ }

// -------------------------------------------------------------------------------- selected channel
var sel = host.mTrackSelection.mMixerChannel
if (sel && sel.mChannelEQ) {
    var bands = [sel.mChannelEQ.mBand1, sel.mChannelEQ.mBand2, sel.mChannelEQ.mBand3, sel.mChannelEQ.mBand4]
    for (var b = 0; b < EQ_BANDS; b++) {
        var band = bands[b]
        if (!band) continue
        bindValue('s.eq.' + (b + 1) + '.on', band.mOn)
        bindValue('s.eq.' + (b + 1) + '.gain', band.mGain)
        bindValue('s.eq.' + (b + 1) + '.freq', band.mFreq)
        bindValue('s.eq.' + (b + 1) + '.q', band.mQ)
    }
}
if (sel && sel.mSends) {
    for (var s = 0; s < SENDS; s++) {
        var slot = sel.mSends.getByIndex ? sel.mSends.getByIndex(s) : null
        if (!slot) continue
        bindValue('s.send.' + (s + 1) + '.lvl', slot.mLevel)
        bindValue('s.send.' + (s + 1) + '.on', slot.mOn)
    }
}

// -------------------------------------------------------------------------------- key commands
var COMMANDS = [
    ['Transport', 'To Project Start'], ['Transport', 'To Project End'],
    ['Transport', 'Locate Next Marker'], ['Transport', 'Locate Previous Marker'],
    ['Transport', 'Set Left Locator'], ['Transport', 'Set Right Locator'],
    ['Transport', 'Insert Marker'], ['Edit', 'Undo'], ['Edit', 'Redo'], ['File', 'Save'],
]
for (var k = 0; k < COMMANDS.length; k++) bindCommand(COMMANDS[k][0], COMMANDS[k][1])

// -------------------------------------------------------------------------------- incoming commands
function ack(activeDevice, id, ok, err) {
    if (!id) return
    var m = { ack: id, ok: ok }
    if (err) m.err = err
    send(activeDevice, m)
}

function dump(activeDevice) {
    send(activeDevice, { ev: 'hello', script: SCRIPT_VERSION, api: 'midiremote_api_v1', channels: BANK_SIZE })
    for (var t in titles) send(activeDevice, { ev: 'title', t: t, s: titles[t] })
    for (var n in lastValues) {
        var lv = lastValues[n]
        send(activeDevice, { ev: 'val', t: n, n: lv.n, d: lv.d, u: lv.u })
    }
}

function handle(activeDevice, msg) {
    lastDevice = activeDevice
    var op = msg.op
    if (op === 'ping') {
        send(activeDevice, { ev: 'hello', script: SCRIPT_VERSION, api: 'midiremote_api_v1', channels: BANK_SIZE })
        return
    }
    if (op === 'dump') { ack(activeDevice, msg.id, true); dump(activeDevice); return }
    if (op === 'set') {
        var t = targets[msg.t]
        if (!t) { ack(activeDevice, msg.id, false, 'unknown target ' + msg.t); return }
        var v = Number(msg.v)
        if (!(v >= 0 && v <= 1)) { ack(activeDevice, msg.id, false, 'value out of range'); return }
        t.sv.setProcessValue(activeDevice, v)
        ack(activeDevice, msg.id, true)
        return
    }
    if (op === 'trig') {
        var tt = targets[msg.t]
        if (!tt) { ack(activeDevice, msg.id, false, 'unknown target ' + msg.t); return }
        tt.sv.setProcessValue(activeDevice, 1)
        tt.sv.setProcessValue(activeDevice, 0)
        ack(activeDevice, msg.id, true)
        return
    }
    if (op === 'cmd') {
        var sv = commands[msg.t]
        if (!sv) { ack(activeDevice, msg.id, false, 'command not bound: ' + msg.t); return }
        sv.setProcessValue(activeDevice, 1)
        sv.setProcessValue(activeDevice, 0)
        ack(activeDevice, msg.id, true)
        return
    }
    if (op === 'bank') {
        ack(activeDevice, msg.id, false, 'bank paging is not available in v1.0 (first 64 mixer channels)')
        return
    }
    ack(activeDevice, msg.id, false, 'unknown op ' + op)
}

// Exports for the Node test harness (ignored by Cubase).
if (typeof module !== 'undefined' && module.exports !== undefined) {
    module.exports = { encodeJson: encodeJson, decodeJson: decodeJson, handle: handle, targets: targets,
        commands: commands, titles: titles }
}
