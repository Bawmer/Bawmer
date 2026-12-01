// WCAG 2.2 contrast gate for design tokens (AA: 4.5:1 for text). Used in CI.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
const t = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'tokens.json'), 'utf8'));
const lum = (hex) => {
  const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
};
const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((m, n) => n - m); return (x + 0.05) / (y + 0.05); };
const pairs = [
  ['text', 'bg'], ['text', 'surface'], ['text-muted', 'surface'], ['text-muted', 'bg'],
  ['on-brand', 'brand'], ['brand', 'surface'], ['protected', 'surface'], ['warning', 'surface'],
  ['danger', 'surface'], ['vpn', 'surface'], ['text-muted', 'surface-2'],
];
let fail = 0;
for (const mode of ['light', 'dark']) {
  for (const [fg, bg] of pairs) {
    const r = ratio(t.color[mode][fg], t.color[mode][bg]);
    const ok = r >= 4.5;
    if (!ok) fail++;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${mode.padEnd(5)} ${fg.padEnd(10)} on ${bg.padEnd(9)} ${r.toFixed(2)}:1`);
  }
}
process.exit(fail ? 1 : 0);
