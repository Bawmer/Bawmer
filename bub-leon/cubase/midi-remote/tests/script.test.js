// Node test harness for BubLeon_Bridge.js.
// A MOCK of the 'midiremote_api_v1' module records bindings and lets the test drive host callbacks.
// This verifies the script's own logic (protocol, routing, acks, feedback) — not Cubase itself.
'use strict'
const assert = require('assert')
const path = require('path')
const Module = require('module')

const sent = []
const bindings = []
const commandBindings = []
let sysexHandler = null

function hostValue(name) {
    return { _name: name, mOnDisplayValueChange: null }
}
function mixerChannel(i, prefix) {
    return {
        mValue: {
            mVolume: hostValue(prefix + i + '.vol'), mPan: hostValue(prefix + i + '.pan'),
            mMute: hostValue(prefix + i + '.mute'), mSolo: hostValue(prefix + i + '.solo'),
            mSelected: hostValue(prefix + i + '.sel'),
        },
        mOnTitleChange: null,
    }
}
const channels = []
const outputs = []
function zone(list, prefix) {
    return {
        includeAudioChannels() {}, includeInstrumentChannels() {}, includeOutputChannels() {},
        makeMixerBankChannel() { const ch = mixerChannel(list.length, prefix); list.push(ch); return ch },
        mAction: { mNextBank: {}, mPrevBank: {} },
    }
}
let zoneCount = 0
const locator = { mOnChange: null }
const band = (n) => ({ mOn: hostValue('eq' + n + 'on'), mGain: hostValue('eq' + n + 'gain'),
    mFreq: hostValue('eq' + n + 'freq'), mQ: hostValue('eq' + n + 'q') })

const mockApi = {
    makeDeviceDriver() {
        return {
            mPorts: {
                makeMidiInput(name) { return { name, set mOnSysex(fn) { sysexHandler = fn } } },
                makeMidiOutput(name) { return { name, sendMidi(dev, bytes) { sent.push(bytes) } } },
            },
            makeDetectionUnit() {
                const chain = { expectInputNameContains() { return chain }, expectOutputNameContains() { return chain } }
                return { detectPortPair() { return chain } }
            },
            mSurface: {
                makeCustomValueVariable(name) {
                    return { name, value: 0, setProcessValue(dev, v) {
                        this.value = v
                        this.history = (this.history || []).concat([v])
                    }, mOnProcessValueChange: null }
                },
            },
            mMapping: {
                makePage() {
                    return {
                        mHostAccess: {
                            mMixConsole: { makeMixerBankZone() { zoneCount++; return zoneCount === 1 ? zone(channels, 'c') : zone(outputs, 'o') } },
                            mTransport: {
                                mValue: { mStart: hostValue('play'), mStop: hostValue('stop'), mRecord: hostValue('rec'),
                                    mCycleActive: hostValue('cycle'), mRewind: hostValue('rew'), mForward: hostValue('ffwd') },
                                mTimeDisplay: { mPrimary: { mTransportLocator: locator } },
                            },
                            mTrackSelection: { mMixerChannel: { mChannelEQ: { mBand1: band(1), mBand2: band(2), mBand3: band(3), mBand4: band(4) } } },
                        },
                        makeValueBinding(sv, hv) { bindings.push({ sv, hv }); return {} },
                        makeCommandBinding(sv, cat, cmd) { commandBindings.push({ sv, cat, cmd }) },
                        mOnActivate: null,
                    }
                },
            },
        }
    },
}

const origLoad = Module._load
Module._load = function (request, parent, isMain) {
    if (request === 'midiremote_api_v1') return mockApi
    return origLoad.apply(this, arguments)
}
const script = require(path.join(__dirname, '..', 'BubLeon', 'Bridge', 'BubLeon_Bridge.js'))

function frame(obj) { return script.encodeJson(obj) }
function lastMsg() { return script.decodeJson(sent[sent.length - 1]) }
function msgs() { return sent.map(script.decodeJson) }
const dev = { id: 'device' }
let passed = 0
function test(name, fn) { fn(); passed++; console.log('ok -', name) }

test('binds a 64-channel bank, outputs, transport, EQ and key commands', () => {
    assert.strictEqual(channels.length, 64)
    assert.strictEqual(outputs.length, 2)
    const names = bindings.map(b => b.sv.name)
    for (const t of ['c.0.vol', 'c.63.solo', 'o.0.vol', 't.play', 't.cycle', 's.eq.1.gain', 's.eq.4.q']) {
        assert.ok(names.includes(t), t)
    }
    const cmds = commandBindings.map(c => c.cat + '|' + c.cmd)
    assert.ok(cmds.includes('Transport|Locate Next Marker'))
    assert.ok(cmds.includes('File|Save'))
})

test('frames are 7-bit and round-trip, including non-ASCII titles', () => {
    const f = frame({ ev: 'title', t: 'c.1', s: 'Bäss' })
    assert.deepStrictEqual(f.slice(0, 5), [0xF0, 0x7D, 0x42, 0x4C, 0x01])
    assert.strictEqual(f[f.length - 1], 0xF7)
    assert.ok(f.slice(1, -1).every(b => b < 0x80))
    assert.strictEqual(script.decodeJson(f).s, 'Bäss')
    assert.strictEqual(script.decodeJson([0xF0, 0x43, 0x10, 0xF7]), null)
})

test('set -> setProcessValue on the bound variable + ack', () => {
    sysexHandler(dev, frame({ id: 5, op: 'set', t: 'c.3.vol', v: 0.42 }))
    assert.strictEqual(script.targets['c.3.vol'].sv.value, 0.42)
    assert.deepStrictEqual(lastMsg(), { ack: 5, ok: true })
})

test('rejects unknown targets and out-of-range values', () => {
    sysexHandler(dev, frame({ id: 6, op: 'set', t: 'c.99.vol', v: 0.5 }))
    assert.strictEqual(lastMsg().ok, false)
    sysexHandler(dev, frame({ id: 7, op: 'set', t: 'c.1.vol', v: 1.5 }))
    assert.strictEqual(lastMsg().err, 'value out of range')
})

test('trigger presses and releases', () => {
    sysexHandler(dev, frame({ id: 8, op: 'trig', t: 't.play' }))
    assert.deepStrictEqual(script.targets['t.play'].sv.history.slice(-2), [1, 0])
})

test('key command trigger', () => {
    sysexHandler(dev, frame({ id: 9, op: 'cmd', t: 'Transport|Locate Next Marker' }))
    const c = commandBindings.find(x => x.cmd === 'Locate Next Marker')
    assert.deepStrictEqual(c.sv.history.slice(-2), [1, 0])
    sysexHandler(dev, frame({ id: 10, op: 'cmd', t: 'Project|Delete Everything' }))
    assert.strictEqual(lastMsg().ok, false)
})

test('host feedback (value, display, title, position) is forwarded', () => {
    sent.length = 0
    const b = bindings.find(x => x.sv.name === 'c.2.vol')
    b.sv.mOnProcessValueChange(dev, 0.7)
    b.hv.mOnDisplayValueChange(dev, {}, '-2.04', 'dB')
    channels[2].mOnTitleChange(dev, {}, 'Bass')
    locator.mOnChange(dev, {}, '33. 1. 1.   0', 'Bars+Beats')
    const m = msgs()
    assert.deepStrictEqual(m[0], { ev: 'val', t: 'c.2.vol', n: 0.7 })
    assert.deepStrictEqual(m[1], { ev: 'val', t: 'c.2.vol', d: '-2.04', u: 'dB', n: 0.7 })
    assert.deepStrictEqual(m[2], { ev: 'title', t: 'c.2', s: 'Bass' })
    assert.deepStrictEqual(m[3], { ev: 'pos', s: '33. 1. 1.   0', f: 'Bars+Beats' })
})

test('dump replays the latest state', () => {
    sent.length = 0
    sysexHandler(dev, frame({ id: 11, op: 'dump' }))
    const m = msgs()
    assert.deepStrictEqual(m[0], { ack: 11, ok: true })
    assert.strictEqual(m[1].ev, 'hello')
    assert.ok(m.some(x => x.ev === 'title' && x.s === 'Bass'))
    assert.ok(m.some(x => x.ev === 'val' && x.t === 'c.2.vol' && x.d === '-2.04'))
})

console.log(`\n${passed} tests passed`)
