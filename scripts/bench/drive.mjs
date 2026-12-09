// Drives a Lary started by run.ps1 through the heavy case: two long chats
// ("Bench 1", "Bench 2") running at once side by side, the side panel open,
// focus switched back and forth. Reports how long the window froze (long
// tasks), how long a chat took to open and how switching felt.
//   node --experimental-websocket drive.mjs <seconds> [label]
const [secs = '60', label = 'run'] = process.argv.slice(2);
const targets = await (await fetch(`http://127.0.0.1:${process.env.LARY_DEVTOOLS_PORT || 9337}/json`)).json();
const page = targets.find(t => t.type === 'page' && !/^devtools:/.test(t.url));
const ws = new WebSocket(page.webSocketDebuggerUrl); let id = 0; const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } };
await new Promise(r => ws.onopen = r);
const send = (method, params = {}) => new Promise(r => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
const ev = async (e) => { const r = await send('Runtime.evaluate', { expression: e, returnByValue: true, awaitPromise: true, timeout: 180000 }); if (r.result?.exceptionDetails) console.log('JS error', r.result.exceptionDetails.exception?.description); return r.result?.result?.value; };
const sleep = (ms) => new Promise(r => setTimeout(r, ms));
const click = async (x, y) => { for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons: type === 'mousePressed' ? 1 : 0, clickCount: 1 }); };
await ev(`(() => { [...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Got it')?.click(); if (window.__probe) return 1; const p = window.__probe = { long: [], t0: 0 }; new PerformanceObserver((l) => { for (const e of l.getEntries()) p.long.push(Math.round(e.duration)); }).observe({ entryTypes: ['longtask'] }); p.take = () => { const l = p.long; p.long = []; return { stalls: l.length, stallMs: l.reduce((a, b) => a + b, 0), longest: Math.max(0, ...l) }; }; return 1; })()`);
const out = { label };
const openChat = (title) => ev(`(async () => { const t0 = performance.now(); const r = [...document.querySelectorAll('.chat-row')].find(x => x.textContent.trim().startsWith(${JSON.stringify(title)})); if (!r) return -1; r.click(); for (let i = 0; i < 4000; i++) { await new Promise(r => setTimeout(r, 25)); if (document.querySelector('.chat-col .transcript .turn') && !document.querySelector('.open-wait')) break; } return Math.round(performance.now() - t0); })()`);
const paneOf = (t) => `[...document.querySelectorAll('.pane.chat-col, .chat-col')].find(p => (p.querySelector('.pane-head .ctab .t, .ctab.on .t')?.textContent || '').startsWith(${JSON.stringify(t)}))`;
const say = async (title, text) => {
  const box = await ev(`(() => { const p = ${paneOf(title)}; const t = p && p.querySelector('.composer textarea.c-text'); if (!t) return null; const r = t.getBoundingClientRect(); return [r.left + 30, r.top + r.height / 2]; })()`);
  if (!box) return false;
  await click(box[0], box[1]); await sleep(400); await click(box[0], box[1]); await sleep(250);
  await send('Input.insertText', { text });
  await sleep(150);
  for (const type of ['keyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: type === 'keyDown' ? '\r' : undefined });
  return true;
};
out.open1 = await openChat('Bench 1');
await sleep(1500);
// Side by side with Bench 2, the side panel open.
if (!(await ev(`document.querySelectorAll('.pane').length`))) {
  await ev(`(async () => { const b = document.querySelector('.agent-frame .main-head .menu-anchor .icon-btn[title="More"]'); b.click(); await new Promise(r => setTimeout(r, 400)); [...document.querySelectorAll('.menu .menu-item')].find(x => x.textContent.trim() === 'Split right')?.click(); await new Promise(r => setTimeout(r, 800)); [...document.querySelectorAll('.pane.pick .pick-row')].find(x => x.textContent.includes('Bench 2'))?.click(); return 1; })()`);
  await sleep(3000);
}
await ev(`(async () => { if (!document.querySelector('.right-pane')) { document.querySelector('.agent-frame > .pane-toggle.panel')?.click(); await new Promise(r => setTimeout(r, 600)); } return 1; })()`);
out.started = [await say('Bench 1', 'go'), await say('Bench 2', 'go')];
await sleep(5000);
await ev(`window.__probe.take()`);
// While both run: switch focus every few seconds, change the panel's tab.
const t0 = Date.now(); const switches = []; let n = 0;
while (Date.now() - t0 < Number(secs) * 1000) {
  await sleep(4000);
  const ms = await ev(`(async () => { const p = [...document.querySelectorAll('.pane.chat-col')].find(x => !x.classList.contains('active')); if (!p) return -1; const t0 = performance.now(); p.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 0 })); for (let i = 0; i < 2000 && !p.classList.contains('active'); i++) await new Promise(r => setTimeout(r, 5)); await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return Math.round(performance.now() - t0); })()`);
  switches.push(ms);
  if (++n % 3 === 0) await ev(`(() => { const tabs = [...document.querySelectorAll('.rp-tabs .rp-tab')]; const i = tabs.findIndex(t => t.classList.contains('active')); tabs[(i + 1) % tabs.length]?.click(); return 1; })()`);
}
out.switchMs = switches;
out.window = await ev(`window.__probe.take()`);
out.state = await ev(`({ panes: document.querySelectorAll('.pane').length, nodes: document.querySelectorAll('*').length, running: document.querySelectorAll('.ink-orbit').length, lastTurnChars: [...document.querySelectorAll('.pane.chat-col')].map(p => (p.querySelector('.transcript .turn:last-child')?.innerText.length || 0)) })`);
console.log(JSON.stringify(out));
process.exit(0);
