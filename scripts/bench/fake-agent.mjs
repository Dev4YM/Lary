// A stand-in for an agent on a long turn: prints Claude Code's stream-json
// (text, tool calls with output, subagents working at once, a background
// command) at a set rate, for a set time. No model, no network.
//   FAKE_RATE     lines a second (default 40)
//   FAKE_SUBS     subagents at once (default 6)
//   FAKE_OUT_KB   size of each tool result (default 4)
//   FAKE_SECONDS  how long the turn runs (default 120)
const RATE = Number(process.env.FAKE_RATE || 40);
const SUBS = Number(process.env.FAKE_SUBS || 6);
const OUT = Number(process.env.FAKE_OUT_KB || 4) * 1024;
const SECS = Number(process.env.FAKE_SECONDS || 120);
process.stdin.on('error', () => {});
process.stdin.resume();
const run = Date.now().toString(36);
const out = (o) => process.stdout.write(JSON.stringify(o) + '\n');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const words = 'the build passes once the migration runs and the cache is cleared before deploy so every worker picks up the new schema without a restart'.split(' ');
const text = (n) => { let s = ''; for (let i = 0; s.length < n; i++) s += words[(i * 7 + n) % words.length] + (i % 13 === 12 ? '\n' : ' '); return s.slice(0, n); };
const blob = text(OUT);
let mid = 0;
const assistant = (content, parent = null) => out({ type: 'assistant', parent_tool_use_id: parent, message: { id: `m${run}_${++mid}`, model: 'fake-1', role: 'assistant', content, usage: { input_tokens: 1200, output_tokens: 80, cache_read_input_tokens: 40000 } } });
const result = (id, content, parent = null) => out({ type: 'user', parent_tool_use_id: parent, message: { role: 'user', content: [{ type: 'tool_result', tool_use_id: id, content }] } });

out({ type: 'system', subtype: 'init', session_id: `fake-${run}`, model: 'fake-1', tools: ['Bash', 'Read', 'Edit', 'Task'], cwd: process.cwd() });
assistant([{ type: 'text', text: `Starting a long piece of work with ${SUBS} subagents.` }]);
const tasks = [];
for (let i = 0; i < SUBS; i++) tasks.push(`task_${run}_${i}`);
assistant(tasks.map((id, i) => ({ type: 'tool_use', id, name: 'Task', input: { description: `Review part ${i + 1}`, prompt: `Review part ${i + 1} of the project and report what you find.`, subagent_type: 'general-purpose' } })));
const bg = `bg_${run}`;
assistant([{ type: 'tool_use', id: bg, name: 'Bash', input: { command: 'npm run dev', run_in_background: true, description: 'Start the dev server' } }]);
result(bg, 'Command running in background with ID: bg_1');

const until = Date.now() + SECS * 1000;
const gap = 1000 / RATE;
let k = 0, sent = 0, t0 = Date.now();
while (Date.now() < until) {
  const i = k % SUBS, parent = tasks[i], id = `s${run}_${k}`;
  const kind = k % 5;
  if (kind === 0) assistant([{ type: 'text', text: text(160) }], parent);
  else if (kind === 3) {
    assistant([{ type: 'tool_use', id, name: 'Edit', input: { file_path: `/repo/src/part${i}/file${k % 40}.rs`, old_string: text(200), new_string: text(260) } }], parent);
    result(id, 'The file has been updated.', parent);
  } else {
    assistant([{ type: 'tool_use', id, name: kind === 1 ? 'Bash' : 'Read', input: kind === 1 ? { command: `cargo test -p part${i} -- test_${k}`, description: `Run test ${k}` } : { file_path: `/repo/src/part${i}/file${k % 40}.rs` } }], parent);
    result(id, blob, parent);
  }
  // The main thread works too, now and then.
  if (k % 12 === 11) {
    const mi = `main${run}_${k}`;
    assistant([{ type: 'text', text: text(220) }, { type: 'tool_use', id: mi, name: 'Bash', input: { command: `git status --short # ${k}`, description: 'Check the tree' } }]);
    result(mi, blob.slice(0, 1500));
  }
  k++;
  sent += 2;
  const due = t0 + sent * gap;
  const wait = due - Date.now();
  if (wait > 1) await sleep(wait);
}
for (const [i, id] of tasks.entries()) result(id, `Part ${i + 1} reviewed: ${text(400)}`);
assistant([{ type: 'text', text: `Done. ${k} steps across ${SUBS} subagents.\n\n${text(600)}` }]);
out({ type: 'result', subtype: 'success', is_error: false, result: 'Done.', session_id: `fake-${run}`, num_turns: 1, duration_ms: SECS * 1000, usage: { input_tokens: 5000, output_tokens: 900 } });
await sleep(200);
process.exit(0);
