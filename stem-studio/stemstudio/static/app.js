import { Player } from './player.js';

const $ = (id) => document.getElementById(id);
const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const state = { info: null, chosen: new Set(), files: [], jobs: [], open: null, player: null, session: null, loading: null };

async function api(path, options = {}) {
  let response;
  try {
    response = await fetch(`/api${path}`, { ...options, headers: { 'X-Stem-Studio': '1', ...options.headers } });
  } catch {
    throw new Error('Stem Studio is not responding. Restart the app.');
  }
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(typeof body.detail === 'string' ? body.detail : 'Something went wrong.');
  return body;
}

let toastTimer;
function toast(message) {
  $('toast').textContent = message;
  $('toast').hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { $('toast').hidden = true; }, 7000);
}
const guard = (fn) => async (...args) => { try { await fn(...args); } catch (e) { toast(e.message); } };

// ---------- setup ----------

const stemById = (id) => state.info.stems.find((s) => s.id === id);

function related(id) { // stems that contain, or are contained in, this one
  const out = new Set(state.info.members[id] || []);
  for (const [family, members] of Object.entries(state.info.members)) if (members.includes(id)) out.add(family);
  return out;
}

function toggleStem(id) {
  if (state.chosen.has(id)) state.chosen.delete(id);
  else {
    const clash = [...related(id)].filter((x) => state.chosen.has(x));
    if (state.chosen.size - clash.length >= state.info.max_stems) {
      toast(`That is the maximum of ${state.info.max_stems} stems. Turn one off first.`);
      return;
    }
    clash.forEach((x) => state.chosen.delete(x));
    state.chosen.add(id);
    if (clash.length) toast(`${stemById(id).label} replaces ${clash.map((x) => stemById(x).label).join(', ')}: they share the same audio.`);
  }
  renderPicker();
}

function buildPicker() {
  for (const [name, ids] of Object.entries(state.info.presets)) {
    $('presets').append(el('button', { type: 'button', textContent: name, onclick: () => { state.chosen = new Set(ids); renderPicker(); } }));
  }
  const groups = Map.groupBy ? Map.groupBy(state.info.stems, (s) => s.group)
    : state.info.stems.reduce((m, s) => m.set(s.group, [...(m.get(s.group) || []), s]), new Map());
  for (const [group, list] of groups) {
    const chips = el('div', { className: 'chips' });
    for (const s of list) {
      const chip = el('button', { type: 'button', className: 'chip', textContent: s.label, onclick: () => toggleStem(s.id) });
      chip.dataset.stem = s.id;
      chip.style.setProperty('--c', s.color);
      chips.append(chip);
    }
    const row = el('div', { className: 'group' }, el('b', { textContent: group }), chips);
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', group);
    $('picker').append(row);
  }
}

function renderPicker() {
  for (const chip of document.querySelectorAll('.chip')) chip.setAttribute('aria-pressed', state.chosen.has(chip.dataset.stem));
  for (const b of $('presets').children) {
    const ids = state.info.presets[b.textContent];
    b.setAttribute('aria-pressed', ids.length === state.chosen.size && ids.every((i) => state.chosen.has(i)));
  }
  renderReady();
}

const HINTS = {
  fast: 'One pass. Good for a quick check.',
  studio: 'Two overlapping passes. The recommended balance.',
  max: 'Eight passes in full precision. At least four times as long as Studio.',
};

function renderReady() {
  const n = state.chosen.size;
  const fresh = [...state.chosen].some((id) => !stemById(id).ready);
  $('count').textContent = `${n} of ${state.info.max_stems} stems, plus a residual track${fresh ? '. New models are downloaded once.' : '.'}`;
  $('quality-hint').textContent = HINTS[document.querySelector('[name=quality]:checked').value];
  const button = $('split');
  button.disabled = !n || !state.files.length;
  button.textContent = !state.files.length ? 'Choose a mix first' : !n ? 'Choose a stem'
    : `Split into ${n} ${n === 1 ? 'stem' : 'stems'}`;
  const [title, hint] = $('drop').querySelectorAll('strong, span');
  if (state.files.length) {
    title.textContent = state.files.length === 1 ? state.files[0].name : `${state.files.length} files`;
    hint.textContent = state.files.length === 1 ? 'Click or drop to replace.' : state.files.map((f) => f.name).join(', ');
  } else {
    title.textContent = 'Drop your mix here';
    hint.textContent = 'or click to choose. WAV, AIFF, FLAC, MP3, M4A, video. Several files are processed in order.';
  }
}

async function split() {
  const bpm = $('bpm').value.trim();
  if (!$('bpm').checkValidity()) { toast('Tempo must be between 20 and 400 BPM.'); $('bpm').focus(); return; }
  const settings = JSON.stringify({
    stems: [...state.chosen], quality: document.querySelector('[name=quality]:checked').value, format: $('format').value,
    midi: $('midi').checked, bends: $('bends').checked, sensitivity: Number($('sensitivity').value), bpm: bpm ? Number(bpm) : null,
  });
  $('split').disabled = true;
  $('split').textContent = 'Loading file';
  let first = null;
  try {
    while (state.files.length) {
      const body = new FormData();
      body.append('settings', settings);
      body.append('file', state.files[0]);
      const job = await api('/jobs', { method: 'POST', body });
      first ??= job.id;
      state.files.shift();
    }
  } finally {
    $('file').value = '';
    renderReady();
  }
  await refresh();
  show(first);
}

// ---------- sessions ----------

async function refresh() {
  state.jobs = await api('/jobs');
  renderJobs();
  renderMain();
}

function renderJobs() {
  const list = $('jobs');
  const existing = new Map([...list.children].map((li) => [li.dataset.id, li]));
  state.jobs.forEach((job, index) => {
    let li = existing.get(job.id);
    existing.delete(job.id);
    if (!li) { // update in place afterwards, so focus and hover survive polling
      const open = el('button', { type: 'button', className: 'open', onclick: () => show(job.id) },
        el('strong', { textContent: job.title }), el('small'), el('progress', { max: 1 }));
      const remove = el('button', { type: 'button', className: 'remove', textContent: '×', onclick: guard(async () => {
        const current = state.jobs.find((j) => j.id === job.id);
        await api(`/jobs/${job.id}`, { method: 'DELETE' });
        if (state.open === job.id && !['queued', 'running'].includes(current?.state)) show(null);
        await refresh();
      }) });
      li = el('li', {}, open, remove);
      li.dataset.id = job.id;
    }
    if (list.children[index] !== li) list.insertBefore(li, list.children[index] || null);
    const active = job.state === 'running' || job.state === 'queued';
    li.className = job.state;
    const [open, remove] = li.children;
    open.toggleAttribute('aria-current', job.id === state.open);
    open.querySelector('small').textContent = job.state === 'running' ? `${Math.round(job.progress * 100)} % ${job.message}` : job.message;
    open.querySelector('progress').hidden = job.state !== 'running';
    open.querySelector('progress').value = job.progress;
    const label = active ? `Cancel ${job.title}` : `Remove ${job.title} from the list. Files stay on disk.`;
    remove.title = label;
    remove.setAttribute('aria-label', label);
  });
  existing.forEach((li) => li.remove());
}

function show(id) {
  if (state.open !== id) closeSession();
  state.open = id;
  renderJobs();
  renderMain();
}

function renderMain() {
  const job = state.jobs.find((j) => j.id === state.open);
  const done = job?.state === 'done';
  $('setup').hidden = Boolean(job);
  $('progress').hidden = !job || done;
  $('session').hidden = !done || !state.session;
  if (!job) return;
  if (done) { if (!state.session && state.loading !== job.id) loadSession(job.id); return; }
  $('p-title').textContent = job.title;
  $('p-bar').value = job.progress;
  $('p-bar').hidden = !['queued', 'running'].includes(job.state);
  const message = job.state === 'running' ? `${Math.round(job.progress * 100)} % ${job.message}` : job.message;
  if ($('p-message').textContent !== message) $('p-message').textContent = message;
  $('p-message').className = job.state;
  $('p-cancel').hidden = !['queued', 'running'].includes(job.state);
}

const loadSession = async (id) => {
  state.loading = id;
  try {
    const session = await api(`/jobs/${id}/session`);
    if (state.open !== id) return;
    state.session = session;
    state.player = new Player(id, session, (e) => toast(e.message));
    buildSession(id, session);
    $('session').hidden = false;
    drawAll();
  } catch (e) {
    if (state.open === id) { toast(e.message); state.open = null; renderJobs(); renderMain(); }
  } finally {
    if (state.loading === id) state.loading = null;
  }
};

function closeSession() {
  state.player?.close();
  state.player = null;
  state.session = null;
  $('lanes').replaceChildren();
}

const time = (s, digits = 0) => {
  const unit = 10 ** digits;
  const total = Math.floor(s * unit) / unit;
  return `${Math.floor(total / 60)}:${(total % 60).toFixed(digits).padStart(digits ? 3 + digits : 2, '0')}`;
};

function buildSession(id, s) {
  $('s-title').textContent = s.title;
  const bpm = { manual: 'BPM', detected: 'BPM detected', default: 'BPM (no clear pulse found)' }[s.bpm_source];
  $('s-meta').textContent = [
    `${s.bpm} ${bpm}`, ...(s.key ? [s.key] : []), `${s.sample_rate / 1000} kHz`, time(s.duration), `${s.elapsed} s on ${s.device === 'cuda' ? 'GPU' : 'CPU'}`,
    ...(s.gain_db < -0.01 ? [`all files ${s.gain_db} dB to avoid clipping`] : []),
    ...(s.warnings || []),
  ].join('  ·  ');

  const lanes = $('lanes');
  lanes.replaceChildren(el('div', { id: 'head' }));
  if (s.chords?.length) lanes.append(chordLane(id, s)); // sessions from before 1.2 have none
  const add = (t) => lanes.append(lane(id, t, s.tracks.indexOf(t)));
  s.tracks.filter((t) => !t.silent).forEach(add);
  const silent = s.tracks.filter((t) => t.silent);
  if (silent.length) {
    lanes.append(el('p', { className: 'silent-title', textContent: 'Not present in this song (files contain only faint bleed)' }));
    silent.forEach(add);
  }
}

function chordLane(id, s) {
  const row = el('div', { className: 'row' });
  for (const c of s.chords) {
    const b = el('button', { type: 'button', textContent: c.name, title: `${c.name}, ${time(c.start, 1)}`, onclick: () => state.player.seek(c.start / s.duration * state.player.length) });
    b.style.left = `${c.start / s.duration * 100}%`;
    b.style.width = `${(c.end - c.start) / s.duration * 100}%`;
    row.append(b);
  }
  const buttons = el('div', { className: 'buttons' });
  if (s.chords_midi) {
    const link = el('a', { className: 'midi', href: `/api/jobs/${id}/chords`, download: '', textContent: 'MIDI', title: 'Save chords as MIDI' });
    link.setAttribute('aria-label', 'Save chords as MIDI');
    buttons.append(link);
  }
  return el('div', { className: 'lane chords' }, el('div', { className: 'strip' }, el('b', { textContent: 'Chords' }), buttons), row);
}

function showChord(seconds) {
  const list = state.session.chords || [];
  const index = list.findIndex((c) => seconds >= c.start - 0.001 && seconds < c.end);
  const name = list[index]?.name ?? (list.length ? '–' : '');
  if ($('chord').textContent !== name) $('chord').textContent = name;
  const buttons = document.querySelectorAll('.chords .row button');
  if (buttons[index]?.classList.contains('now')) return;
  buttons.forEach((b, i) => b.classList.toggle('now', i === index));
}

function lane(id, track, index) {
  const player = state.player;
  const strip = player.mix[index];
  const gain = el('output', { textContent: '0.0 dB' });
  const fader = el('input', { type: 'range', min: -40, max: 6, step: 0.5, value: 0, oninput: () => {
    const db = Number(fader.value);
    strip.gain = db <= -40 ? 0 : 10 ** (db / 20);
    gain.textContent = db <= -40 ? 'Off' : `${db > 0 ? '+' : ''}${db.toFixed(1)} dB`;
    player.applyMix();
  } });
  fader.setAttribute('aria-label', `${track.label} volume`);
  fader.ondblclick = () => { fader.value = 0; fader.oninput(); };
  const toggle = (key, letter, name) => {
    const b = el('button', { type: 'button', className: key, textContent: letter, title: name, onclick: () => {
      strip[key] = !strip[key];
      b.setAttribute('aria-pressed', strip[key]);
      player.applyMix();
      renderAudible();
    } });
    b.setAttribute('aria-pressed', false);
    b.setAttribute('aria-label', `${name} ${track.label}`);
    return b;
  };
  const buttons = el('div', { className: 'buttons' }, toggle('mute', 'M', 'Mute'), toggle('solo', 'S', 'Solo'));
  const canvas = el('canvas');
  canvas.addEventListener('pointerdown', (event) => {
    if (event.button) return;
    const box = canvas.getBoundingClientRect();
    player.seek((event.clientX - box.left) / box.width * player.length);
  });
  const row = el('div', { className: 'lane' },
    el('div', { className: 'strip' }, el('b', { textContent: track.label, title: `${track.label}, loudest moment ${track.level_db} dB relative to the mix` }), buttons, fader, gain), canvas);
  if (track.midi) {
    const link = el('a', { className: 'midi', href: `/api/jobs/${id}/file/${index}/midi`, download: '', textContent: 'MIDI', title: `Save MIDI (${track.notes.length} notes)` });
    link.setAttribute('aria-label', `Save ${track.label} MIDI, ${track.notes.length} notes`);
    buttons.prepend(link);
  }
  row.style.setProperty('--c', track.color);
  row.dataset.index = index;
  return row;
}

const renderAudible = () => document.querySelectorAll('.lane:not(.chords)').forEach((row) => row.classList.toggle('off', !state.player.audible(Number(row.dataset.index))));

function draw(row) {
  const canvas = row.querySelector('canvas');
  const track = state.session.tracks[row.dataset.index];
  const ratio = devicePixelRatio || 1;
  const w = canvas.width = Math.round(canvas.clientWidth * ratio);
  const h = canvas.height = Math.round(canvas.clientHeight * ratio);
  if (!w) return;
  const g = canvas.getContext('2d');
  const notes = $('show-notes').checked && track.notes.length;
  const n = track.peaks.length;
  g.fillStyle = track.color;
  g.globalAlpha = notes ? 0.32 : 0.9;
  // Every lane is scaled to its own peak; real level differences are in the faders and files.
  const top = Math.max(0.02, ...track.peaks.map(([a, b]) => Math.max(-a, b)));
  for (let x = 0; x < w; x++) {
    const from = Math.floor(x / w * n);
    const to = Math.max(from + 1, Math.floor((x + 1) / w * n));
    let lo = 0, hi = 0;
    for (let i = from; i < to && i < n; i++) { lo = Math.min(lo, track.peaks[i][0]); hi = Math.max(hi, track.peaks[i][1]); }
    const y = h / 2 - hi / top * h * 0.44;
    g.fillRect(x, y, 1, Math.max(ratio * 0.6, (hi - lo) / top * h * 0.44));
  }
  if (!notes) return;
  const pitches = track.notes.map((x) => x[2]);
  const low = Math.min(...pitches), span = Math.max(7, Math.max(...pitches) - low);
  const size = Math.max(2 * ratio, Math.min(5 * ratio, h * 0.8 / (span + 1)));
  g.fillStyle = '#fff';
  for (const [a, b, pitch, velocity] of track.notes) {
    g.globalAlpha = 0.45 + 0.55 * velocity / 127;
    g.fillRect(a / state.session.duration * w, h * 0.9 - (pitch - low) / span * (h * 0.8 - size) - size, Math.max(1.5 * ratio, (b - a) / state.session.duration * w - ratio * 0.5), size);
  }
}
function fitChordNames() { // hide what does not fit: "Am" cut to "A" would be another chord
  const names = [...document.querySelectorAll('.chords .row button')];
  names.forEach((b) => { b.style.color = ''; });
  const cut = names.map((b) => b.scrollWidth > b.clientWidth);
  names.forEach((b, i) => { if (cut[i]) b.style.color = 'transparent'; });
}
const drawAll = () => {
  if (!state.session || $('session').hidden) return;
  document.querySelectorAll('.lane:not(.chords)').forEach(draw);
  fitChordNames();
};

function animate() {
  const p = state.player;
  if (p && !$('session').hidden) {
    const lane = document.querySelector('.lane canvas');
    if (lane) $('head').style.transform = `translateX(${lane.offsetLeft + p.frame / p.length * lane.clientWidth}px)`;
    showChord(p.frame / p.rate);
    const text = time(p.frame / p.rate, 1);
    if ($('clock').textContent !== text) $('clock').textContent = text;
    if ($('play').classList.contains('playing') !== p.playing) {
      $('play').classList.toggle('playing', p.playing);
      $('play').setAttribute('aria-label', p.playing ? 'Pause' : 'Play');
    }
  }
  requestAnimationFrame(animate);
}

// ---------- wiring ----------

const choose = (files) => { if (files.length) { state.files = [...files]; show(null); renderReady(); } };
$('file').onchange = (e) => choose(e.target.files);
addEventListener('dragover', (e) => { e.preventDefault(); $('drop').classList.add('over'); });
addEventListener('dragleave', (e) => { if (!e.relatedTarget) $('drop').classList.remove('over'); });
addEventListener('drop', (e) => { e.preventDefault(); $('drop').classList.remove('over'); choose(e.dataTransfer.files); });
$('quality').onchange = renderReady;
$('split').onclick = guard(split);
$('new').onclick = () => show(null);
$('p-cancel').onclick = guard(async () => { await api(`/jobs/${state.open}`, { method: 'DELETE' }); await refresh(); });
const playPause = () => { const p = state.player; if (p?.playing) p.stop(); else p?.play(); };
$('play').onclick = playPause;
$('reveal').onclick = guard(() => api(`/jobs/${state.open}/reveal`, { method: 'POST' }));
$('reset').onclick = () => {
  state.player.mix.forEach((m) => Object.assign(m, { gain: 1, mute: false, solo: false }));
  document.querySelectorAll('.strip [aria-pressed]').forEach((b) => b.setAttribute('aria-pressed', false));
  document.querySelectorAll('.strip input').forEach((f) => { f.value = 0; f.oninput(); });
  state.player.applyMix();
  renderAudible();
};
$('show-notes').onchange = drawAll;
$('output').onclick = guard(async () => {
  if (!state.info.can_pick_folder) { toast(`Files are saved in ${state.info.output}`); return; }
  const { output } = await api('/output', { method: 'POST' });
  setOutput(output);
  await refresh();
});
const setOutput = (path) => { state.info.output = path; $('output').textContent = path; $('output').title = `Output folder: ${path}`; };
addEventListener('resize', drawAll);
addEventListener('keydown', (e) => {
  if ($('session').hidden || !state.player || e.target.matches('button, a, select, input:not([type=range]):not([type=checkbox])')) return;
  if (e.code === 'Space') { e.preventDefault(); playPause(); }
  if (e.code === 'Home') { e.preventDefault(); state.player.seek(0); }
});

async function start() {
  state.info = await api('/info');
  const { gpu } = state.info;
  const device = gpu.devices[0];
  $('gpu').className = `gpu ${gpu.cuda ? 'on' : 'off'}`;
  $('gpu').querySelector('span').textContent = gpu.cuda ? `${device.name}, ${device.total_gb} GB` : 'Running on CPU (slow)';
  $('gpu-hint').textContent = $('gpu-hint').title = gpu.hint || '';
  setOutput(state.info.output);
  buildPicker();
  state.chosen = new Set(Object.values(state.info.presets)[0]);
  renderPicker();
  await refresh();
  animate();
  let failures = 0;
  setInterval(async () => {
    try { await refresh(); failures = 0; } catch (e) { if (++failures === 3) toast(e.message); }
  }, 700);
}
guard(start)();
