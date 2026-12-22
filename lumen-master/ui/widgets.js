export const $ = (s, root = document) => root.querySelector(s);
export function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) { if (k.startsWith('on')) e.addEventListener(k.slice(2), v); else if (k in e && k !== 'list') e[k] = v; else e.setAttribute(k, v); }
  e.append(...children.filter((c) => c != null)); return e;
}
export const clock = (s) => { s = Math.max(0, s); return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`; };
export const num = (v, d = 1) => Number.isFinite(v) ? v.toFixed(d).replace('-', '−') : '–';

export function toast(text, { bad = false, action = null } = {}) {
  const t = el('div', { className: 'toast' + (bad ? ' bad' : '') }, el('span', {}, text), action && el('button', { className: 'btn small', onclick: () => { action[1](); t.remove(); } }, action[0]));
  $('#toasts').append(t); setTimeout(() => t.remove(), bad ? 12000 : 7000);
}

/** Sizes a canvas to its box; returns null while hidden. */
export function surface(c) {
  const r = c.getBoundingClientRect(), k = devicePixelRatio || 1, w = Math.round(r.width * k), h = Math.round(r.height * k); if (!w || !h) return null;
  if (c.width !== w || c.height !== h) { c.width = w; c.height = h; } const g = c.getContext('2d'); g.setTransform(k, 0, 0, k, 0, 0); g.clearRect(0, 0, r.width, r.height); return { g, w: r.width, h: r.height };
}

const polar = (a, r) => [30 + r * Math.sin(a), 30 - r * Math.cos(a)];
const arc = (a, b, r) => { const [x, y] = polar(a, r), [u, v] = polar(b, r); return `M${x} ${y}A${r} ${r} 0 ${Math.abs(b - a) > Math.PI ? 1 : 0} ${b > a ? 1 : 0} ${u} ${v}`; };
/** Drag up/down, wheel, arrow keys; double-click returns to the version's own value. */
export function knob({ label, title, min, max, step = 1, origin = min, format, onInput, reset }) {
  const A = 2.36, span = max - min; let value = min;
  const root = el('div', { className: 'knob', tabIndex: 0, role: 'slider', title: title + '\nDouble-click to reset.', 'aria-label': label, 'aria-valuemin': min, 'aria-valuemax': max });
  root.innerHTML = `<svg viewBox="0 0 60 60" fill="none" stroke-width="4" stroke-linecap="round"><path class="track" d="${arc(-A, A, 26)}"/><path class="arc"/><circle class="cap" cx="30" cy="30" r="18"/><path class="dot" stroke-width="2.5"/></svg>`;
  const out = el('output'); root.append(el('label', {}, label), out); const angle = (v) => -A + (v - min) / span * 2 * A;
  const draw = () => {
    const a = angle(value), o = angle(origin), [x, y] = polar(a, 15), [u, v] = polar(a, 9); $('.dot', root).setAttribute('d', `M${x} ${y}L${u} ${v}`); $('.arc', root).setAttribute('d', Math.abs(a - o) < 0.02 ? '' : arc(o, a, 26));
    out.textContent = format(value); root.setAttribute('aria-valuenow', value); root.setAttribute('aria-valuetext', format(value));
  };
  const set = (v, user) => { v = Math.max(min, Math.min(max, Math.round(v / step) * step)); v = +v.toFixed(3); if (v === value && user) return; value = v; draw(); if (user) onInput(v); };
  let from = null;
  root.addEventListener('pointerdown', (e) => { if (e.button) return; root.setPointerCapture(e.pointerId); from = { y: e.clientY, v: value }; root.focus({ focusVisible: false }); });
  root.addEventListener('pointermove', (e) => { if (!from) return; const k = e.shiftKey ? 0.2 : 1; from.v += (from.y - e.clientY) * span / 180 * k; from.y = e.clientY; from.v = Math.max(min, Math.min(max, from.v)); set(from.v, true); });
  for (const t of ['pointerup', 'pointercancel']) root.addEventListener(t, () => { from = null; });
  root.addEventListener('dblclick', () => set(reset(), true));
  root.addEventListener('wheel', (e) => { e.preventDefault(); set(value - Math.sign(e.deltaY) * step * (e.shiftKey ? 1 : Math.max(1, Math.round(span / step / 50))), true); }, { passive: false });
  root.addEventListener('keydown', (e) => { const d = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 }[e.key]; if (d) { e.preventDefault(); e.stopPropagation(); set(value + d * step, true); } });
  draw(); return { root, set: (v) => set(v, false) };
}
