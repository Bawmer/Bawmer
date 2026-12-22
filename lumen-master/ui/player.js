// Wraps the AudioWorklet player. One AudioContext per sample rate, so preview is never resampled by us.
export class Player extends EventTarget {
  constructor() { super(); this.ctx = null; this.volume = 1; this.rate = 0; this.state = { pos: 0, playing: false }; }
  async _setup(rate) {
    if (this.rate === rate) return;
    const ctx = new AudioContext({ sampleRate: rate, latencyHint: 'playback' }); await ctx.audioWorklet.addModule('/dsp/player-worklet.js');
    const node = new AudioWorkletNode(ctx, 'lumen-player', { numberOfInputs: 0, outputChannelCount: [2] });
    const analyser = new AnalyserNode(ctx, { fftSize: 8192, smoothingTimeConstant: 0.8 }), gain = new GainNode(ctx, { gain: this.volume });
    node.connect(analyser); node.connect(gain).connect(ctx.destination);
    node.port.onmessage = (e) => { if (e.data.ended) this.dispatchEvent(new Event('ended')); else { this.state = e.data; this.dispatchEvent(new Event('state')); } };
    await this.ctx?.close(); Object.assign(this, { ctx, node, analyser, gain, rate });
  }
  async load(rate, tracks, { pos = 0, playing = false } = {}) {
    await this._setup(rate); this.state = { ...this.state, pos, playing };
    this.node.port.postMessage({ type: 'load', tracks, pos, playing }, tracks.flatMap((t) => [t.L.buffer, t.R.buffer]));
    if (playing) await this.ctx.resume();
  }
  send(type, data = {}) { this.node?.port.postMessage({ type, ...data }); }
  async play(on) { if (!this.ctx) return; if (on) await this.ctx.resume(); this.send('play', { on }); this.state = { ...this.state, playing: on }; }
  setVolume(v) { this.volume = v; if (this.gain) this.gain.gain.setTargetAtTime(v, this.ctx.currentTime, 0.01); }
}

/** Loads a cached 32-bit float stereo WAV as two channels. */
export async function fetchWav(file) {
  const res = await fetch('/media?f=' + encodeURIComponent(file)); if (!res.ok) throw new Error('The cached audio is missing. Add the file again.');
  // Read as a stream: long files would not fit into one buffer next to their two channels.
  const reader = res.body.getReader(); let rest = new Uint8Array(0), rate = 44100, L = null, R = null, at = 0, end = false; const length = +res.headers.get('content-length') || 0; let seen = 0;
  const more = async () => { const { done, value } = await reader.read(); if (done) { end = true; return; } seen += value.length; if (!rest.length) rest = value; else { const j = new Uint8Array(rest.length + value.length); j.set(rest); j.set(value, rest.length); rest = j; } };
  const need = async (n) => { while (rest.length < n && !end) await more(); return rest.length >= n; }, skip = (n) => { rest = rest.subarray(n); }, u32 = (o) => new DataView(rest.buffer, rest.byteOffset).getUint32(o, true);
  await need(12); skip(12);
  while (await need(8)) {
    const id = String.fromCharCode(...rest.subarray(0, 4)); let size = u32(4);
    if (id !== 'data') { await need(8 + size + (size & 1)); if (id === 'fmt ') rate = u32(12); skip(8 + size + (size & 1)); continue; }
    skip(8); const left = length ? length - (seen - rest.length) : size; if (size >= 0xffffff00 || size > left) size = left;
    const n = Math.floor(size / 8); L = new Float32Array(n); R = new Float32Array(n);
    while (at < n && await need(8)) {
      const m = Math.min(n - at, rest.length >> 3), f = rest.byteOffset % 4 ? new Float32Array(rest.slice(0, m * 8).buffer) : new Float32Array(rest.buffer, rest.byteOffset, m * 2);
      for (let i = 0; i < m; i++) { L[at + i] = f[2 * i]; R[at + i] = f[2 * i + 1]; } at += m; skip(m * 8);
    }
    if (at === n) { reader.cancel(); return { rate, L, R }; } break;
  }
  throw new Error('The cached audio is damaged. Add the file again.');
}
