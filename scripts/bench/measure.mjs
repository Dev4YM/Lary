// Measures the window of a running Lary (run.ps1) for N seconds without
// touching the page: how busy its main thread is and on what (style, layout,
// paint, layers, script), how many frames it prepares and the engine draws a
// second, and its stalls (tasks over 50 ms). Everything is read from the
// engine's own trace. The page gets no observer and no frame loop of the
// measurement's: a requestAnimationFrame counter would itself make the page
// prepare a frame at the display's rate, and every running animation would
// then be restyled each frame, which is not what the user's window does.
// With a stylesheet, it's added for the measurement and taken out again:
// the quickest way to find what costs ("what if this animation didn't run?").
//   node --experimental-websocket measure.mjs <label> <seconds> [css-file] [keep]
import fs from 'node:fs';
const [label = 'base', secs = '8', cssFile = '', keep = ''] = process.argv.slice(2);
const targets = await (await fetch(`http://127.0.0.1:${process.env.LARY_DEVTOOLS_PORT || 9337}/json`)).json();
const page = targets.find(t => t.type === 'page' && !/^devtools:/.test(t.url));
const ws = new WebSocket(page.webSocketDebuggerUrl); let id = 0; const pending = new Map();
const trace = []; let done = null;
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } else if (d.method === 'Tracing.dataCollected') { for (const e of d.params.value) trace.push(e); } else if (d.method === 'Tracing.tracingComplete' && done) done(); };
await new Promise(r => ws.onopen = r);
const send = (method, params = {}) => new Promise(r => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
const ev = async (e) => (await send('Runtime.evaluate', { expression: e, returnByValue: true, awaitPromise: true })).result?.result?.value;
const css = cssFile && cssFile !== '-' ? fs.readFileSync(cssFile, 'utf8') : '';
if (css) {
  await ev(`(() => { document.getElementById('exp-css')?.remove(); const s = document.createElement('style'); s.id = 'exp-css'; s.textContent = ${JSON.stringify(css)}; document.head.appendChild(s); return 1; })()`);
  await new Promise(r => setTimeout(r, 2000));
}
await send('Tracing.start', { categories: 'devtools.timeline,disabled-by-default-devtools.timeline,disabled-by-default-devtools.timeline.frame', transferMode: 'ReportEvents' });
await new Promise(r => setTimeout(r, Number(secs) * 1000));
const fin = new Promise(r => done = r);
await send('Tracing.end');
await fin;
if (css && !keep) await ev(`document.getElementById('exp-css')?.remove(), 1`);
const state = await ev(`JSON.stringify({ elements: document.getElementsByTagName('*').length, animations: document.getAnimations().length, browserPage: !!document.getElementById('lb-area') })`);
const names = new Map();
for (const e of trace) if (e.ph === 'M' && e.name === 'thread_name') names.set(e.pid + ':' + e.tid, e.args.name);
const main = new Set([...names].filter(([, n]) => n === 'CrRendererMain').map(([k]) => k));
const on = trace.filter(e => e.ph === 'X' && e.dur && main.has(e.pid + ':' + e.tid));
const sum = (n) => Math.round(on.filter(e => e.name === n).reduce((a, e) => a + e.dur, 0) / 1000);
const cnt = (n) => on.filter(e => e.name === n).length;
const any = (n) => trace.filter(e => e.name === n).length;
const per = (n) => Math.round(n / Number(secs));
const long = on.filter(e => e.name === 'RunTask' && e.dur > 50000);
console.log(`${label}: busy ${sum('RunTask')} of ${secs * 1000} ms | frames prepared ${per(any('BeginMainThreadFrame'))}/s, drawn ${per(any('DrawFrame'))}/s | stalls ${long.length} (${Math.round(long.reduce((a, e) => a + e.dur, 0) / 1000)} ms) | style ${sum('UpdateLayoutTree')} (${per(cnt('UpdateLayoutTree'))}/s) layout ${sum('Layout')} prepaint ${sum('PrePaint')} paint ${sum('Paint')} layers ${sum('Layerize')} script ${sum('FunctionCall')} (${per(cnt('FunctionCall'))}/s, ${per(cnt('FireAnimationFrame'))}/s from requestAnimationFrame) | ${state}`);
process.exit(0);
