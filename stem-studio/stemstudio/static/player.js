// Plays all stems of a session sample-locked. Audio is fetched in short slices for all
// tracks at once, so 18 stems of a long song never have to fit into memory.
const SLICE_SECONDS = 2;
const AHEAD_SECONDS = 5;

export class Player {
  constructor(id, session, onError) {
    this.id = id;
    this.session = session;
    this.onError = onError;
    this.rate = session.sample_rate;
    this.length = session.samples;
    this.slice = Math.round(SLICE_SECONDS * this.rate);
    this.position = 0; // frames, while stopped
    this.playing = false;
    this.run = 0; // invalidates slices still loading after a stop or seek
    this.sources = new Set();
    this.mix = session.tracks.map(() => ({ gain: 1, mute: false, solo: false }));
  }

  open() {
    if (this.context) return;
    this.context = new AudioContext({ sampleRate: this.rate, latencyHint: 'playback' });
    this.master = this.context.createGain();
    // Undo the level trim that kept the exported files from clipping.
    this.master.gain.value = Math.min(1, 10 ** (-this.session.gain_db / 20));
    this.master.connect(this.context.destination);
    this.gains = this.session.tracks.map(() => {
      const g = this.context.createGain();
      g.connect(this.master);
      return g;
    });
    this.applyMix(true);
  }

  audible(i) {
    const m = this.mix[i];
    return !m.mute && (m.solo || !this.mix.some((t) => t.solo));
  }

  applyMix(now = false) {
    if (!this.context) return;
    this.gains.forEach((g, i) => {
      const value = this.audible(i) ? this.mix[i].gain : 0;
      if (now) g.gain.value = value;
      else g.gain.setTargetAtTime(value, this.context.currentTime, 0.012);
    });
  }

  get frame() {
    if (!this.playing || this.startTime === undefined) return this.position;
    const latency = this.context.outputLatency || 0;
    const played = (this.context.currentTime - latency - this.startTime) * this.rate;
    return Math.min(this.length, Math.max(this.position, this.position + played));
  }

  async play() {
    if (this.playing) return;
    this.open();
    if (this.position >= this.length) this.position = 0;
    this.playing = true;
    this.startTime = undefined;
    const run = ++this.run;
    try {
      await this.context.resume();
      let next = this.position;
      while (run === this.run && next < this.length) {
        const buffers = await this.fetch(next);
        if (run !== this.run) return;
        const now = this.context.currentTime;
        if (this.startTime === undefined) this.startTime = now + 0.08;
        let at = this.startTime + (next - this.position) / this.rate;
        if (at < now + 0.01) { // the disk was too slow: continue in sync a moment later
          this.startTime += now + 0.08 - at;
          at = now + 0.08;
        }
        buffers.forEach((buffer, i) => this.schedule(buffer, i, at));
        next += this.slice;
        while (run === this.run && this.startTime + (next - this.position) / this.rate - this.context.currentTime > AHEAD_SECONDS) {
          await new Promise((r) => setTimeout(r, 150));
        }
      }
      while (run === this.run && this.frame < this.length) await new Promise((r) => setTimeout(r, 50));
      if (run === this.run) { this.stop(); this.position = 0; }
    } catch (error) {
      if (run === this.run) { this.stop(); this.onError(error); }
    }
  }

  async fetch(start) {
    const response = await fetch(`/api/jobs/${this.id}/pcm?start=${start}&frames=${this.slice}`);
    if (!response.ok) throw new Error((await response.json().catch(() => ({}))).detail || 'Playback failed.');
    const pcm = new Int16Array(await response.arrayBuffer());
    const count = this.session.tracks.length;
    const frames = pcm.length / count / 2;
    return this.session.tracks.map((_, t) => {
      const buffer = this.context.createBuffer(2, frames, this.rate);
      for (let c = 0; c < 2; c++) {
        const out = buffer.getChannelData(c);
        const offset = (t * 2 + c) * frames;
        for (let i = 0; i < frames; i++) out[i] = pcm[offset + i] / 32767;
      }
      return buffer;
    });
  }

  schedule(buffer, track, at) {
    const source = this.context.createBufferSource();
    source.buffer = buffer;
    source.connect(this.gains[track]);
    source.onended = () => this.sources.delete(source);
    source.start(at);
    this.sources.add(source);
  }

  stop() {
    this.position = Math.round(this.frame);
    this.playing = false;
    this.run++;
    for (const s of this.sources) { s.onended = null; s.stop(); }
    this.sources.clear();
  }

  seek(frame) {
    const resume = this.playing;
    if (resume) this.stop();
    this.position = Math.max(0, Math.min(this.length - 1, Math.round(frame)));
    if (resume) this.play();
  }

  close() {
    this.stop();
    this.context?.close();
    this.context = undefined;
  }
}
