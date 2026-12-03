// Anti-fingerprinting (page world, document_start). Makes the common
// fingerprinting sources useless for tracking without breaking pages:
// canvas and audio readouts get invisible per-page noise, WebGL reports a
// generic GPU, and hardware details report common values.
(() => {
  if (window.__secureshieldAntiFp) return;
  Object.defineProperty(window, '__secureshieldAntiFp', { value: true });
  const seed = (Math.random() * 0xffffffff) >>> 0;
  const noise = (i) => ((Math.imul(i ^ seed, 2654435761) >>> 0) % 7 === 0 ? 1 : 0);

  const wrap = (proto, name, make) => {
    const orig = proto && proto[name];
    if (typeof orig !== 'function') return;
    const fn = make(orig);
    Object.defineProperty(fn, 'name', { value: name });
    Object.defineProperty(proto, name, { value: fn, writable: true, configurable: true });
  };

  const perturb = (data) => {
    for (let i = 0; i < data.length; i += 4) data[i] ^= noise(i); // red channel, lowest bit
    return data;
  };

  wrap(CanvasRenderingContext2D.prototype, 'getImageData', (orig) => function (...a) {
    const img = orig.apply(this, a);
    perturb(img.data);
    return img;
  });

  const noisyCopy = (canvas) => {
    const w = canvas.width, h = canvas.height;
    if (!w || !h || w * h > 4_000_000) return canvas;
    const c = document.createElement('canvas');
    c.width = w;
    c.height = h;
    const ctx = c.getContext('2d');
    ctx.drawImage(canvas, 0, 0);
    const img = CanvasRenderingContext2D.prototype.getImageData.call(ctx, 0, 0, w, h); // already noisy
    ctx.putImageData(img, 0, 0);
    return c;
  };
  wrap(HTMLCanvasElement.prototype, 'toDataURL', (orig) => function (...a) {
    return orig.apply(noisyCopy(this), a);
  });
  wrap(HTMLCanvasElement.prototype, 'toBlob', (orig) => function (...a) {
    return orig.apply(noisyCopy(this), a);
  });

  const UNMASKED_VENDOR = 0x9245, UNMASKED_RENDERER = 0x9246;
  for (const P of [globalThis.WebGLRenderingContext, globalThis.WebGL2RenderingContext]) {
    wrap(P?.prototype, 'getParameter', (orig) => function (p) {
      if (p === UNMASKED_VENDOR) return 'Google Inc.';
      if (p === UNMASKED_RENDERER) return 'ANGLE (Generic GPU)';
      return orig.call(this, p);
    });
  }

  const seen = new WeakSet();
  wrap(globalThis.AudioBuffer?.prototype, 'getChannelData', (orig) => function (...a) {
    const d = orig.apply(this, a);
    if (!seen.has(d)) {
      seen.add(d);
      for (let i = 0; i < d.length; i += 97) d[i] += noise(i) * 1e-7;
    }
    return d;
  });

  const fixed = { hardwareConcurrency: 4, deviceMemory: 8 };
  for (const [k, v] of Object.entries(fixed)) {
    if (k in Navigator.prototype) {
      Object.defineProperty(Navigator.prototype, k, { get: () => v, configurable: true });
    }
  }
})();
