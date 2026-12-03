import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NativeLink } from '../../src/lib/native.js';

/** A fake runtime whose host answers with `handler(msg)` (or never). */
function fakeRuntime(handler, { fail = false } = {}) {
  const rt = { lastError: undefined, ports: [] };
  rt.connectNative = (name) => {
    if (fail) throw new Error('no host');
    assert.equal(name, 'com.secureshield.webhost');
    const msgL = [], discL = [];
    const port = {
      onMessage: { addListener: (f) => msgL.push(f) },
      onDisconnect: { addListener: (f) => discL.push(f) },
      postMessage: (m) => {
        const r = handler(m);
        if (r) setTimeout(() => msgL.forEach((f) => f({ id: m.id, ...r })), 1);
      },
      disconnect: () => {},
      drop: () => discL.forEach((f) => f()),
    };
    rt.ports.push(port);
    return port;
  };
  return rt;
}

test('connects, relays and tracks state', async () => {
  const states = [];
  const rt = fakeRuntime((m) => {
    if (m.type === 'hello') return { ok: true, protocol: 1 };
    if (m.type === 'status') return { ok: true, web: { blocked_24h: 2, tier: 'trial' } };
    if (m.type === 'check') return { ok: true, verdict: { action: 'block' } };
    return null; // never answers
  });
  const link = new NativeLink(rt, { timeout: 30, onState: (o, i) => states.push([o, i?.blocked_24h]) });
  assert.equal(await link.connect(), true);
  assert.deepEqual(states, [[true, 2]]);
  assert.equal((await link.request({ type: 'check', url: 'x' })).verdict.action, 'block');
  await assert.rejects(link.request({ type: 'report' }), /timeout/);
  const pending = link.request({ type: 'report' });
  rt.ports[0].drop();
  await assert.rejects(pending, /disconnected/);
  assert.equal(link.online, false);
  assert.deepEqual(states.at(-1), [false, undefined]);
  await assert.rejects(link.request({ type: 'check' }), /offline/);
});

test('missing host or refusal means offline', async () => {
  const none = new NativeLink(fakeRuntime(() => null, { fail: true }));
  assert.equal(await none.connect(), false);
  const refused = new NativeLink(fakeRuntime(() => ({ ok: false, message: 'no' })), { timeout: 20 });
  assert.equal(await refused.connect(), false);
  const silent = new NativeLink(fakeRuntime(() => null), { timeout: 20 });
  assert.equal(await silent.connect(), false);
});
