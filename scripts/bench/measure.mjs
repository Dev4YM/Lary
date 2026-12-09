// Measures the window of a running Lary (run.ps1) for N seconds: how busy its
// main thread is and on what (style, layout, paint, layers, script), frames a
// second, stalls, and how much of the page changes. With a stylesheet, it's
// added for the measurement and taken out again: the quickest way to find
// what costs ("what if this animation didn't run?").
//   node --experimental-websocket measure.mjs <label> <seconds> [css-file] [keep]
import fs from 'node:fs';
const [label = 'base', secs = '8', cssFile = '', keep = ''] = process.argv.slice(2);
const targets = await (await fetch(`http://127.0.0.1:${process.env.LARY_DEVTOOLS_PORT || 9337}/json`)).json();
const page = targets.find(t => t.type === 'page' && !/^devtools:/.test(t.url));
const ws = new WebSocket(page.webSocketDebuggerUrl); let id = 0; const pending = new Map();
const trace = []; let done = null;
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } else if (d.method === 'Tracing.dataCollected') { for (const e of d.params.value) if (e.ph === 'X' || e.ph === 'M') trace.push(e); } else if (d.method === 'Tracing.tracingComplete' && done) done(); };
await new Promise(r => ws.onopen = r);
const send = (method, params = {}) => new Promise(r => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
const ev = async (e) => (await send('Runtime.evaluate', { expression: e, returnByValue: true, awaitPromise: true })).result?.result?.value;
const css = cssFile && cssFile !== '-' ? fs.readFileSync(cssFile, 'utf8') : '';
await ev(`(() => { document.getElementById('exp-css')?.remove(); const css = ${JSON.stringify(css)}; if (css) { const s = document.createElement('style'); s.id = 'exp-css'; s.textContent = css; document.head.appendChild(s); } return 1; })()`);
await new Promise(r => setTimeout(r, 2500));
await ev(`(() => { const c = window.__mut = { add: 0, del: 0, attr: 0, text: 0, by: {}, frames: 0, t0: performance.now(), long: 0, longMs: 0 }; const key = (n) => { const e = n.nodeType === 1 ? n : n.parentElement; let k = ''; for (let x = e, i = 0; x && i < 3; x = x.parentElement, i++) k = ((typeof x.className === 'string' && x.className.split(' ')[0]) || x.tagName.toLowerCase()) + (k ? '>' + k : ''); return k; }; c.mo = new MutationObserver((l) => { for (const m of l) { const k = m.type[0] + ':' + key(m.target) + (m.type === 'attributes' ? '@' + m.attributeName : ''); c.by[k] = (c.by[k] || 0) + 1; if (m.type === 'childList') { c.add += m.addedNodes.length; c.del += m.removedNodes.length; } else if (m.type === 'attributes') c.attr++; else c.text++; } }); c.mo.observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true }); const f = () => { c.frames++; if (window.__mut === c) requestAnimationFrame(f); }; requestAnimationFrame(f); c.po = new PerformanceObserver((l) => { for (const e of l.getEntries()) { c.long++; c.longMs += e.duration; } }); c.po.observe({ entryTypes: ['longtask'] }); return 1; })()`);
await send('Tracing.start', { categories: 'devtools.timeline,disabled-by-default-devtools.timeline', transferMode: 'ReportEvents' });
await new Promise(r => setTimeout(r, Number(secs) * 1000));
const fin = new Promise(r => done = r);
await send('Tracing.end');
await fin;
const mut = await ev(`(() => { const c = window.__mut; c.mo.disconnect(); c.po.disconnect(); window.__mut = null; const s = (performance.now() - c.t0) / 1000; return { perSec: { added: Math.round(c.add / s), removed: Math.round(c.del / s), attrs: Math.round(c.attr / s), texts: Math.round(c.text / s) }, fps: Math.round(c.frames / s), stalls: c.long, stallMs: Math.round(c.longMs), top: Object.entries(c.by).sort((a, b) => b[1] - a[1]).slice(0, 14).map(([k, v]) => k + ' ' + Math.round(v / s) + '/s') }; })()`);
if (!keep) await ev(`document.getElementById('exp-css')?.remove(), 1`);
const names = new Map();
for (const e of trace) if (e.ph === 'M' && e.name === 'thread_name') names.set(e.pid + ':' + e.tid, e.args.name);
const main = new Set([...names].filter(([, n]) => n === 'CrRendererMain').map(([k]) => k));
const on = trace.filter(e => e.ph === 'X' && e.dur && main.has(e.pid + ':' + e.tid));
const sum = (n) => Math.round(on.filter(e => e.name === n).reduce((a, e) => a + e.dur, 0) / 1000);
const cnt = (n) => on.filter(e => e.name === n).length;
const busy = sum('RunTask');
const st = on.filter(e => e.name === 'UpdateLayoutTree').map(e => e.args?.elementCount || 0);
console.log(`${label}: busy ${busy} of ${secs * 1000} ms | fps ${mut.fps} | stalls ${mut.stalls} (${mut.stallMs} ms) | prepaint ${sum('PrePaint')} style ${sum('UpdateLayoutTree')} layout ${sum('Layout')} paint ${sum('Paint')} script ${sum('FunctionCall')} layerize ${sum('Layerize')} | restyles ${cnt('UpdateLayoutTree')} avg ${Math.round(st.reduce((a, b) => a + b, 0) / (st.length || 1))} els | dom/s +${mut.perSec.added} -${mut.perSec.removed} attr ${mut.perSec.attrs} text ${mut.perSec.texts}`);
if (process.env.EXP_TOP) console.log('  ' + mut.top.join('\n  '));
process.exit(0);
