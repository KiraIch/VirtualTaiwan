// Measures a web build; serve.py puts it in front of the page, the published site never contains it.
//   await vtb.bench()      processor time per frame (10th, 50th, 95th percentile, maximum), draw calls, triangles,
//                          and when the program started and the picture appeared, in milliseconds
//   vtb.sum(await vtb.prof(20000))   samples per function, inclusive and self; needs a build with function names
//   ?prof in the address   samples the start instead: vtb.sum(vtb.boot)
(() => {
  // Automatic quality off, otherwise the two builds would draw different scenes.
  localStorage.setItem('virtual-taiwan-quality', '[1,0,2,1,2,1,0,1,2,2]');
  const B = window.vtb = { frames: [], on: false, t0: performance.now(), marks: {}, c: null, startSlow: [] };
  const zero = () => ({ draw: 0, tris: 0, pipe: 0, bind: 0, wbuf: 0, wbytes: 0, cbuf: 0, ctex: 0, cbg: 0, submit: 0, pass: 0, vb: 0 });
  B.c = zero();
  // Frames come from a message loop at 60 Hz: unlike the real thing it does not stop when the pane is covered.
  const pace = new MessageChannel(); let queue = new Map(), last = 0, spinning = false, id = 0;
  pace.port1.onmessage = () => {
    const now = performance.now();
    if (now - last < 16.6) { pace.port2.postMessage(0); return; }
    last = now; spinning = false; const q = queue; queue = new Map(); for (const f of q.values()) f(now); B.look?.();
  };
  const raf = (f) => { queue.set(++id, f); if (!spinning) { spinning = true; pace.port2.postMessage(0); } return id; };
  // Without this, a request that was taken back would run a second loop.
  window.cancelAnimationFrame = (i) => { queue.delete(i); };
  const ch = new MessageChannel(); let open = null;
  ch.port1.onmessage = () => { if (open) { open.task = performance.now() - open.at; if (B.on) B.frames.push(open); else if (open.task > 50) B.startSlow.push([Math.round(open.at - B.t0), Math.round(open.task)]); open = null; } };
  window.requestAnimationFrame = (f) => raf((t) => {
    const at = performance.now(); if (!open) { B.c = zero(); open = { at, cpu: 0 }; ch.port2.postMessage(0); }
    f(t); if (open) { open.cpu += performance.now() - at; open.c = B.c; }
  });
  const wrap = (cls, name, fn) => { const P = window[cls]?.prototype; if (!P || !P[name]) return; const o = P[name]; P[name] = function (...a) { fn(a); return o.apply(this, a); }; };
  for (const cls of ["GPURenderPassEncoder", "GPURenderBundleEncoder"]) {
    wrap(cls, "drawIndexed", (a) => { B.c.draw++; if (B.on) { const k = "p:" + B.cur; B.passes[k] = (B.passes[k] || 0) + 1; } B.c.tris += a[0] / 3 * (a[1] ?? 1); });
    wrap(cls, "draw", (a) => { B.c.draw++; B.c.tris += a[0] / 3 * (a[1] ?? 1); });
    wrap(cls, "drawIndexedIndirect", () => { B.c.draw++; });
    wrap(cls, "drawIndirect", () => { B.c.draw++; });
    wrap(cls, "setPipeline", () => { B.c.pipe++; });
    wrap(cls, "setBindGroup", () => { B.c.bind++; });
    wrap(cls, "setVertexBuffer", () => { B.c.vb++; });
  }
  { const P = GPUCommandEncoder.prototype, o = P.beginRenderPass; P.beginRenderPass = function (d) { B.c.pass++; B.cur = d.label || "?"; return o.call(this, d); }; }
  wrap("GPUQueue", "writeBuffer", (a) => { B.c.wbuf++; B.c.wbytes += a[4] ?? a[2].byteLength ?? 0; });
  wrap("GPUQueue", "submit", () => { B.c.submit++; });
  wrap("GPUDevice", "createBuffer", () => { B.c.cbuf++; });
  wrap("GPUDevice", "createTexture", () => { B.c.ctex++; });
  wrap("GPUDevice", "createBindGroup", () => { B.c.cbg++; });
  for (const n of ["createRenderPipeline", "createShaderModule"]) { const P = GPUDevice.prototype, o = P[n]; B[n] = [0, 0]; P[n] = function (...a) { const t = performance.now(); const r = o.apply(this, a); B[n][0]++; B[n][1] += performance.now() - t; return r; }; }
  const watch = () => {
    if (!B.marks.loader && !document.getElementById("loader")) B.marks.loader = performance.now();
    const f = document.getElementById("hud-fade");
    if (B.marks.loader && !B.marks.light && f && (parseFloat(getComputedStyle(f).opacity) < 0.5)) B.marks.light = performance.now();
    if (B.marks.light) B.look = null;
  };
  B.look = watch;
  const q = (a, p) => { const s = [...a].sort((x, y) => x - y); return s.length ? +s[Math.min(s.length - 1, Math.floor(s.length * p))].toFixed(2) : null; };
  B.run = async (n = 300) => {
    B.frames = []; B.passes = {}; B.on = true; while (B.frames.length < n) await new Promise((r) => setTimeout(r, 50)); B.on = false;
    const F = B.frames, g = (k) => F.map((f) => f.c[k]), iv = F.slice(1).map((f, i) => f.at - F[i].at);
    const c = Object.fromEntries(Object.keys(F[0].c).map((k) => [k, q(g(k), .5)]));
    return { cpu50: q(F.map((f) => f.cpu), .5), cpu10: q(F.map((f) => f.cpu), .1), cpu95: q(F.map((f) => f.cpu), .95), cpuMax: q(F.map((f) => f.cpu), 1), task50: q(F.map((f) => f.task), .5), iv50: q(iv, .5), iv95: q(iv, .95), ...c, passes: Object.fromEntries(Object.entries(B.passes).map(([k, v]) => [k, +(v / F.length).toFixed(1)])) };
  };
})();
// Sampling profiler: inclusive and self shares per function.
(() => {
  const B = window.vtb;
  const nice = (n) => n.replace(/\[[0-9a-f]{12,}\]/g, "").replace(/::h[0-9a-f]{16}/, "");
  B.sum = (t, from = 0, to = 1e12, k = 45) => {
    const self = {}, incl = {}; let n = 0, idle = 0;
    for (const s of t.samples) {
      if (s.timestamp < from || s.timestamp > to) continue; n++;
      if (s.stackId === undefined) { idle++; continue; }
      const seen = new Set(); let id = s.stackId, first = true;
      while (id !== undefined) { const st = t.stacks[id], name = nice(t.frames[st.frameId].name || "(anon)"); if (first) { self[name] = (self[name] || 0) + 1; first = false; } if (!seen.has(name)) { seen.add(name); incl[name] = (incl[name] || 0) + 1; } id = st.parentId; }
    }
    const top = (o, k) => Object.entries(o).sort((a, b) => b[1] - a[1]).slice(0, k).map(([a, b]) => b + " " + a.slice(0, 170));
    return { n, idle, self: top(self, k), incl: top(incl, k * 3) };
  };
  B.prof = async (ms) => { const p = new Profiler({ sampleInterval: 1, maxBufferSize: 100000 }); await new Promise((r) => setTimeout(r, ms)); return B.last = await p.stop(); };
  if (location.search.includes("prof")) { const p = new Profiler({ sampleInterval: 1, maxBufferSize: 100000 }); const go = () => B.marks.light ? setTimeout(async () => { B.boot = await p.stop(); }, 300) : setTimeout(go, 100); go(); }
})();

vtb.bench = async (n = 300) => {
  const T = performance.now();
  const rest = async (ms) => { const t = performance.now(); while (performance.now() - t < ms) await new Promise((r) => setTimeout(r, 20)); };
  while (!vtb.marks.light && performance.now() - T < 25000) await rest(50);
  await rest(4000); const r = await vtb.run(n);
  return JSON.stringify({ m: [Math.round(vtb.marks.loader), Math.round(vtb.marks.light)], first: vtb.startSlow.slice(0, 2).map((x) => x[1]), longest: Math.max(...vtb.startSlow.slice(2).map((x) => x[1])), c: [r.cpu10, r.cpu50, r.cpu95, r.cpuMax], d: r.draw, tris: r.tris, p: r.passes });
};
