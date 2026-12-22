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
  const b = await res.arrayBuffer(), v = new DataView(b); let p = 12, rate = 44100;
  while (p + 8 <= b.byteLength) {
    const id = String.fromCharCode(...new Uint8Array(b, p, 4)), size = v.getUint32(p + 4, true), d = p + 8;
    if (id === 'fmt ') rate = v.getUint32(d + 4, true);
    if (id === 'data') {
      const n = Math.floor(Math.min(size, b.byteLength - d) / 8), src = d % 4 ? new Float32Array(b.slice(d, d + n * 8)) : new Float32Array(b, d, n * 2), L = new Float32Array(n), R = new Float32Array(n);
      for (let i = 0; i < n; i++) { L[i] = src[2 * i]; R[i] = src[2 * i + 1]; } return { rate, L, R };
    }
    p = d + size + (size & 1);
  }
  throw new Error('The cached audio is damaged. Add the file again.');
}
