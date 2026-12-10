//! Claude Code (`claude -p --output-format stream-json --verbose
//! --include-partial-messages`, prompt on stdin), plus the agents that speak
//! the same event shapes: Amp (`amp -x --stream-json`) and Qwen Code
//! (`qwen -p --output-format stream-json`).

use std::collections::{HashMap, HashSet};

use lary_core::{lsf::{is_narration_block, is_narration_signature, MediaSource}, AgentKind, FileDiff, Message, Part, PlanEntry, PlanStatus, ToolCall, ToolKind, ToolStatus, Usage};
use lary_formats::claude::{fix_tool_kind, loaded_tools, server_tool_result};
use lary_formats::util::image_parts;
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedReceiver;

use super::{content_text, json_line, plan_entries, run_stream, s, tool, u, usage_from, with_file_mentions, LineParser};
use crate::events::{AgentEvent, AskOption, AskQuestion, EventSink, PermissionOption, PermissionRequest, Reply, RequestKind, TurnCommand};
use crate::request::TurnRequest;

pub async fn run(req: TurnRequest, sink: EventSink, control: UnboundedReceiver<TurnCommand>) {
    if req.agent == AgentKind::ClaudeCode {
        return run_live(req, sink, control).await;
    }
    run_print(req, sink, control).await
}

/// Claude Code over its stdio control protocol (what the Agent SDK uses):
/// the prompt goes in as a stream-json line and stdin stays open, so the
/// approvals, questions and plans Claude asks for reach the user live,
/// messages can be added to the running turn, and a stop is a clean
/// interrupt.
async fn run_live(req: TurnRequest, sink: EventSink, mut control: UnboundedReceiver<TurnCommand>) {
    // The user's agents, skills and commands, in a folder of Lary's too.
    crate::user_items::bring_for(&req.launch.env);
    let mut cmd = req.launch.command();
    cmd.current_dir(&req.cwd);
    cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
    cmd.args(["--input-format", "stream-json", "--permission-prompt-tool", "stdio", "--replay-user-messages"]);
    // Its thinking, as it shows it (otherwise it comes empty).
    if shows_thinking(&req.launch).await {
        cmd.args(["--thinking-display", "summarized"]);
    }
    if let Some(target) = req.resume_path.as_ref().or(req.resume_id.as_ref()) {
        cmd.args(["--resume", target]);
        if let Some(at) = &req.resume_at {
            cmd.args(["--resume-session-at", at, "--fork-session"]);
        }
    }
    if let Some(m) = &req.model {
        cmd.args(["--model", m]);
    }
    // The chat runs as one of the user's agents (its prompt, tools and
    // MCP servers) rather than as Claude Code itself.
    if let Some(a) = &req.run_as {
        cmd.args(["--agent", a]);
    }
    browser_args(&mut cmd, &req);
    for d in &req.extra_dirs {
        cmd.args(["--add-dir", d]);
    }
    cmd.args(&req.modes.args);
    cmd.env_remove("CLAUDECODE");
    cmd.env("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1");
    cmd.args(&req.launch.extra_args);
    let mut live = ClaudeLive::default();
    live.inner.state_file = state_file(&req);
    live.inner.seed_tasks(&req.history);
    let id = uuid::Uuid::new_v4().to_string();
    let first = live.user_line(&req.full_prompt(), &req.attachments, false, Some(&id));
    live.prompt = Some(id);
    let outcome = super::process::run_interactive(cmd, vec![first], &sink, &mut control, &mut live).await;
    if live.inner.done {
        return;
    }
    // The reply was done; only background work kept Claude running.
    if live.waiting {
        sink.done(true, Some("end_turn".into()));
        return;
    }
    if outcome.cancelled {
        sink.done(false, Some("cancelled".into()));
    } else if outcome.success() && !live.inner.failed() {
        sink.done(true, None);
    } else {
        sink.error(outcome.error_message("Claude Code"));
        sink.done(false, Some("error".into()));
    }
}

async fn run_print(req: TurnRequest, sink: EventSink, mut control: UnboundedReceiver<TurnCommand>) {
    if req.agent == AgentKind::ClaudeCode {
        crate::user_items::bring_for(&req.launch.env);
    }
    let mut cmd = req.launch.command();
    cmd.current_dir(&req.cwd);
    cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
    if req.agent == AgentKind::ClaudeCode && shows_thinking(&req.launch).await {
        cmd.args(["--thinking-display", "summarized"]);
    }
    if !matches!(req.agent, AgentKind::Custom(_)) {
        cmd.arg("--include-partial-messages");
        // Resuming from the file path is the most robust form (works for
        // sessions Lary wrote and avoids cross-project id clashes).
        if let Some(target) = req.resume_path.as_ref().or(req.resume_id.as_ref()) {
            cmd.args(["--resume", target]);
            // An earlier prompt was edited: continue from just before it, in
            // a new session file (the original stays as it was).
            if let Some(at) = &req.resume_at {
                cmd.args(["--resume-session-at", at, "--fork-session"]);
            }
        }
        if let Some(m) = &req.model {
            cmd.args(["--model", m]);
        }
        if let Some(a) = &req.run_as {
            cmd.args(["--agent", a]);
        }
        browser_args(&mut cmd, &req);
        for d in &req.extra_dirs {
            cmd.args(["--add-dir", d]);
        }
        // --permission-mode from the chosen mode (Auto unless picked otherwise).
        cmd.args(&req.modes.args);
        // Claude Code refuses to start nested inside another Claude Code session.
        cmd.env_remove("CLAUDECODE");
        // Subagents' own text and thinking, not just their tool calls
        // (`--forward-subagent-text`; older CLIs ignore the variable).
        cmd.env("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1");
    }
    cmd.args(&req.launch.extra_args);
    let prompt = with_file_mentions(&req, req.full_prompt());
    let mut parser = ClaudeStream { state_file: state_file(&req), ..Default::default() };
    parser.seed_tasks(&req.history);
    run_stream("Claude Code", cmd, Some(prompt), &sink, &mut control, &mut parser).await;
}

pub async fn run_amp(req: TurnRequest, sink: EventSink, mut control: UnboundedReceiver<TurnCommand>) {
    let mut cmd = req.launch.command();
    cmd.current_dir(&req.cwd);
    if let Some(id) = &req.resume_id {
        cmd.args(["threads", "continue", id]);
    }
    let prompt = with_file_mentions(&req, req.prompt_for_arg(24_000));
    cmd.args(["-x", &prompt, "--stream-json"]);
    cmd.args(&req.modes.args);
    cmd.args(&req.launch.extra_args);
    let mut parser = ClaudeStream::default();
    run_stream("Amp", cmd, None, &sink, &mut control, &mut parser).await;
}

pub async fn run_qwen(req: TurnRequest, sink: EventSink, mut control: UnboundedReceiver<TurnCommand>) {
    let mut cmd = req.launch.command();
    cmd.current_dir(&req.cwd);
    let prompt = with_file_mentions(&req, req.prompt_for_arg(24_000));
    cmd.args(["--output-format", "stream-json"]);
    if let Some(id) = &req.resume_id {
        cmd.args(["--resume", id]);
    }
    if let Some(m) = &req.model {
        cmd.args(["--model", m]);
    }
    cmd.args(&req.modes.args);
    cmd.args(&req.launch.extra_args);
    cmd.args(["-p", &prompt]);
    let mut parser = ClaudeStream::default();
    run_stream("Qwen Code", cmd, None, &sink, &mut control, &mut parser).await;
}

/// Lary's browser as an MCP server for this run, its tools allowed.
/// Claude Code's own breakdown of a chat's context window (what its
/// `/context` shows: system prompt, tools, MCP tools, memory files, skills,
/// messages, free space…), from a short-lived Claude on the chat's session
/// asked over the control protocol. No prompt is sent: no turn runs and
/// nothing is added to the chat.
pub async fn context_usage(req: TurnRequest) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let Some(target) = req.resume_path.as_ref().or(req.resume_id.as_ref()) else {
        return Err("This chat hasn't run in Claude Code yet.".into());
    };
    crate::user_items::bring_for(&req.launch.env);
    let mut cmd = req.launch.command();
    cmd.current_dir(&req.cwd);
    cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--input-format", "stream-json", "--resume", target]);
    if let Some(m) = &req.model {
        cmd.args(["--model", m]);
    }
    if let Some(a) = &req.run_as {
        cmd.args(["--agent", a]);
    }
    browser_args(&mut cmd, &req);
    cmd.args(&req.modes.args);
    // Only asked, never run: the user's hooks (a resume runs SessionStart
    // hooks) stay out of it.
    cmd.args(["--settings", r#"{"disableAllHooks":true}"#]);
    cmd.env_remove("CLAUDECODE");
    cmd.args(&req.launch.extra_args);
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("Couldn't talk to Claude Code.".into());
    };
    let ask = |id: &str, request: Value| format!("{}\n", json!({"type": "control_request", "request_id": id, "request": request}));
    let asked = async {
        stdin.write_all(ask("lary_init", json!({"subtype": "initialize"})).as_bytes()).await?;
        stdin.write_all(ask("lary_context", json!({"subtype": "get_context_usage"})).as_bytes()).await?;
        stdin.flush().await
    };
    if asked.await.is_err() {
        let _ = child.kill().await;
        return Err("Claude Code closed before it could be asked.".into());
    }
    let mut lines = BufReader::new(stdout).lines();
    let answer = async {
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let r = &v["response"];
            if v["type"] == "control_response" && r["request_id"] == "lary_context" {
                return match s(r, "subtype") {
                    Some("success") => Ok(r["response"].clone()),
                    _ => Err(s(r, "error").unwrap_or("Claude Code couldn't say.").to_string()),
                };
            }
        }
        Err("Claude Code closed without answering.".to_string())
    };
    let r = tokio::time::timeout(std::time::Duration::from_secs(90), answer).await.unwrap_or_else(|_| Err("Claude Code took too long to answer.".into()));
    drop(stdin);
    let _ = child.kill().await;
    r
}

fn browser_args(cmd: &mut tokio::process::Command, req: &TurnRequest) {
    if let Some(b) = &req.browser {
        cmd.arg("--mcp-config").arg(b.mcp_json().to_string());
        cmd.arg("--allowedTools").arg(format!("mcp__{}", crate::browser::SERVER_NAME));
    }
}

/// A request Claude is waiting on.
struct Ask {
    kind: RequestKind,
    input: Value,
    suggestions: Value,
    tool_use_id: Option<String>,
    questions: Vec<String>,
}

/// One Claude Code process over the control protocol: the stream parser,
/// plus the requests, replies and messages that go back over stdin.
#[derive(Default)]
pub struct ClaudeLive {
    pub inner: ClaudeStream,
    out: Vec<String>,
    asks: HashMap<String, Ask>,
    /// Messages sent during the turn, by uuid, until Claude takes them in.
    steers: HashMap<String, (String, Vec<Part>, u64)>,
    /// `cancel_async_message` requests in flight: request id → steer key.
    unsteers: HashMap<String, u64>,
    host_requests: u64,
    stop_at: Option<std::time::Instant>,
    finished: bool,
    /// Cost reported so far: `total_cost_usd` adds up over a process's turns.
    cost_so_far: f64,
    /// The permission mode Claude reports it runs in.
    mode: Option<String>,
    /// The prompt this run started with, until Claude takes it in: a
    /// resumed session may first finish something queued before it (the
    /// notice about a background command the last run left behind).
    prompt: Option<String>,
    /// Background tasks running, as Claude counts them.
    background: usize,
    /// Those tasks: Claude's task id, and what each said it does.
    tasks: Vec<(String, Option<String>)>,
    /// `stop_task` requests in flight, by request id.
    stopping: HashSet<String>,
    /// Tasks the user stopped (Claude's task ids): Claude doesn't report
    /// back on these in a turn of its own.
    stopped_tasks: HashSet<String>,
    /// Claude Code's process id (its background shells are its children).
    agent_pid: Option<u32>,
    /// The reply is done and background tasks still run: the turn goes on
    /// until they end (Claude reports back on them), or the user stops it.
    /// Claude is idle meanwhile and takes new messages.
    waiting: bool,
    /// The stop under way is the reply's alone (`TurnCommand::Interrupt`):
    /// background work keeps running after it.
    reply_only: bool,
}

impl ClaudeLive {
    /// Claude's task id for the work tool call `tool_id` started: from its
    /// result (a background command's or agent's id), else the one running
    /// task that says the same as the call.
    fn task_of(&self, tool_id: &str, description: Option<&str>) -> Option<String> {
        if let Some((task, _)) = self.inner.bg_by_task.iter().find(|(_, t)| *t == tool_id) {
            return Some(task.clone());
        }
        let d = description?.trim();
        let mut same = self.tasks.iter().filter(|(_, x)| x.as_deref().map(str::trim) == Some(d));
        match (same.next(), same.next()) {
            (Some((task, _)), None) => Some(task.clone()),
            _ => None,
        }
    }
}

/// Images Claude takes inline (the API's limit is 5 MB each).
const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

impl ClaudeLive {
    /// A prompt line: text, attached images as image blocks, other files as
    /// `@path` mentions.
    fn user_line(&mut self, text: &str, attachments: &[Part], now: bool, uuid: Option<&str>) -> String {
        let mut blocks: Vec<Value> = Vec::new();
        let mut mentions: Vec<String> = Vec::new();
        for a in attachments {
            match a {
                Part::Image { mime, source: MediaSource::Path { path } } => match image_block(path, mime.as_deref()) {
                    Some(b) => blocks.push(b),
                    None => mentions.push(path.clone()),
                },
                Part::Image { mime, source: MediaSource::Base64 { data } } => {
                    blocks.push(json!({"type": "image", "source": {"type": "base64", "media_type": mime.clone().unwrap_or_else(|| "image/png".into()), "data": data}}))
                }
                Part::File { path, text: None, .. } => mentions.push(path.clone()),
                _ => {}
            }
        }
        let mut text = text.to_string();
        if !mentions.is_empty() {
            text.push_str("\n\nAttached files:\n");
            for m in mentions {
                text.push_str(&format!("- @{m}\n"));
            }
        }
        blocks.insert(0, json!({"type": "text", "text": text}));
        let mut line = json!({"type": "user", "session_id": "", "message": {"role": "user", "content": blocks}, "parent_tool_use_id": null});
        if let Some(u) = uuid {
            line["uuid"] = json!(u);
        }
        if now {
            line["priority"] = json!("now");
        }
        line.to_string()
    }

    /// Claude took in the message line `uuid` (the prompt, or one sent
    /// during the turn). Once per message, whichever sign comes first.
    fn taken_in(&mut self, uuid: &str, sink: &EventSink) {
        if self.prompt.as_deref() == Some(uuid) {
            self.prompt = None;
        } else if let Some((text, parts, _)) = self.steers.remove(uuid) {
            self.waiting = false;
            sink.send(AgentEvent::Steered { text, attachments: parts });
        }
    }

    fn reply(&mut self, request_id: &str, response: Value) {
        self.out.push(json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}}).to_string());
    }

    fn on_request(&mut self, v: &Value, sink: &EventSink) {
        let Some(rid) = s(v, "request_id").map(String::from) else { return };
        let r = &v["request"];
        match s(r, "subtype").unwrap_or("") {
            "can_use_tool" => self.can_use_tool(rid, r, sink),
            // Only sent for hooks a host registers; Lary registers none.
            "hook_callback" => self.reply(&rid, json!({"continue": true})),
            other => self.out.push(json!({"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": format!("Lary doesn't handle {other}")}}).to_string()),
        }
    }

    fn can_use_tool(&mut self, rid: String, r: &Value, sink: &EventSink) {
        let name = s(r, "tool_name").unwrap_or("tool").to_string();
        let input = r.get("input").cloned().unwrap_or(json!({}));
        let tool_use_id = s(r, "tool_use_id").map(String::from);
        let suggestions = r.get("permission_suggestions").cloned().unwrap_or(Value::Null);
        let mut req = PermissionRequest { id: rid.clone(), tool_call_id: tool_use_id.clone(), ..Default::default() };
        let mut questions = Vec::new();
        match name.as_str() {
            "AskUserQuestion" => {
                req.kind = RequestKind::Question;
                req.title = "Claude has a question".into();
                for q in input["questions"].as_array().into_iter().flatten() {
                    let text = s(q, "question").unwrap_or("").to_string();
                    questions.push(text.clone());
                    req.questions.push(AskQuestion {
                        id: None,
                        header: s(q, "header").map(String::from),
                        question: text,
                        multi: q["multiSelect"].as_bool().unwrap_or(false),
                        options: q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|o| Some(AskOption { label: s(o, "label")?.to_string(), description: s(o, "description").map(String::from) }))
                            .collect(),
                    });
                }
            }
            "ExitPlanMode" => {
                req.kind = RequestKind::Plan;
                req.title = "Claude's plan is ready".into();
                req.plan = s(&input, "plan").map(String::from);
                req.options = vec![
                    PermissionOption { id: "approve_edits".into(), label: "Approve and auto-accept edits".into(), kind: "allow_always".into() },
                    PermissionOption { id: "approve".into(), label: "Approve, ask before edits".into(), kind: "allow_once".into() },
                    PermissionOption { id: "keep".into(), label: "Keep planning".into(), kind: "reject_once".into() },
                ];
            }
            _ => {
                let call = claude_tool(tool_use_id.clone().unwrap_or_default(), &name, input.clone());
                // What it is about to do, not a log line ("Ran …").
                req.title = match call.kind {
                    ToolKind::Shell => s(&input, "command").map(String::from),
                    ToolKind::Write => call.locations.first().map(|p| format!("Write {p}")),
                    ToolKind::Edit => call.locations.first().map(|p| format!("Edit {p}")),
                    _ => None,
                }
                .or_else(|| call.title.clone())
                .unwrap_or_else(|| name.clone());
                let reason = s(r, "decision_reason").map(super::process::strip_ansi);
                req.detail = [s(r, "description").map(String::from), reason, s(r, "blocked_path").map(|p| format!("Path: {p}"))]
                    .into_iter()
                    .flatten()
                    .filter(|d| !d.trim().is_empty() && Some(d.as_str()) != call.title.as_deref())
                    .reduce(|a, b| format!("{a}\n{b}"));
                req.options.push(PermissionOption { id: "allow_once".into(), label: "Allow".into(), kind: "allow_once".into() });
                let always = suggestions.as_array().is_some_and(|a| !a.is_empty()) && r["suppress_always_allow_rule"].as_bool() != Some(true);
                if always {
                    req.options.push(PermissionOption { id: "allow_always".into(), label: always_label(&suggestions), kind: "allow_always".into() });
                }
                req.options.push(PermissionOption { id: "reject".into(), label: "Deny".into(), kind: "reject_once".into() });
                if let Some(id) = &tool_use_id {
                    sink.send(AgentEvent::ToolUpdate { id: id.clone(), status: Some(ToolStatus::Approval), output: None, diffs: Vec::new(), is_error: false, title: None });
                }
            }
        }
        self.asks.insert(rid, Ask { kind: req.kind, input, suggestions, tool_use_id, questions });
        sink.send(AgentEvent::Permission { request: req });
    }

    fn answer(&mut self, request_id: &str, reply: Reply, sink: &EventSink) {
        let Some(ask) = self.asks.remove(request_id) else { return };
        let deny = |message: String| json!({"behavior": "deny", "message": message});
        let response = match ask.kind {
            RequestKind::Question if reply.answers.iter().all(|a| a.is_empty()) => deny(reply.message.unwrap_or_else(|| "The user dismissed the question.".into())),
            RequestKind::Question => {
                let mut input = ask.input.clone();
                let answers: serde_json::Map<String, Value> = ask.questions.iter().zip(&reply.answers).map(|(q, a)| (q.clone(), json!(a.join(", ")))).collect();
                input["answers"] = Value::Object(answers);
                json!({"behavior": "allow", "updatedInput": input})
            }
            RequestKind::Plan => match reply.option_id.as_deref() {
                Some("approve_edits") => {
                    json!({"behavior": "allow", "updatedInput": ask.input, "updatedPermissions": [{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]})
                }
                Some("approve") => json!({"behavior": "allow", "updatedInput": ask.input}),
                _ => deny(reply.message.filter(|m| !m.trim().is_empty()).unwrap_or_else(|| "Keep planning: the user isn't ready for you to start yet.".into())),
            },
            RequestKind::Tool => match reply.option_id.as_deref() {
                Some("allow_once") => json!({"behavior": "allow", "updatedInput": ask.input}),
                Some("allow_always") => json!({"behavior": "allow", "updatedInput": ask.input, "updatedPermissions": ask.suggestions}),
                _ => deny(reply.message.filter(|m| !m.trim().is_empty()).unwrap_or_else(|| "The user denied this.".into())),
            },
        };
        let allowed = response["behavior"] == "allow";
        if let Some(id) = &ask.tool_use_id {
            if allowed && ask.kind == RequestKind::Tool {
                sink.send(AgentEvent::ToolUpdate { id: id.clone(), status: Some(ToolStatus::Running), output: None, diffs: Vec::new(), is_error: false, title: None });
            }
            if !allowed {
                self.inner.user_denied.insert(id.clone());
            }
        }
        self.reply(request_id, response);
    }

    fn on_result(&mut self, v: &Value, sink: &EventSink) {
        let total = v["total_cost_usd"].as_f64();
        let cost = total.map(|t| (t - self.cost_so_far).max(0.0));
        if let Some(t) = total {
            self.cost_so_far = t;
        }
        let stopped = self.stop_at.is_some();
        // Not our turn: Claude finished something queued before our prompt,
        // which it hasn't taken in yet. Its turn comes next.
        if self.prompt.is_some() && !stopped && v["is_error"].as_bool() != Some(true) {
            sink.log(format!("claude: a turn ended before the prompt was taken in ({} turns)", v["num_turns"]));
            return;
        }
        if stopped {
            for (id, ask) in self.asks.drain() {
                if let Some(t) = ask.tool_use_id {
                    self.inner.user_denied.insert(t);
                }
                sink.send(AgentEvent::PermissionClosed { id });
            }
        }
        let (ok, subtype) = self.inner.turn_end(v, sink, cost, stopped);
        // A message sent during the turn that Claude has not taken in yet
        // starts another turn in this process.
        if !stopped && !self.steers.is_empty() {
            return;
        }
        // Background commands still run: keep Claude going so they finish
        // (closing it would kill them) and it hears when they do; stopping
        // just the reply leaves them running too.
        if self.background > 0 && (if stopped { self.reply_only } else { ok }) {
            self.waiting = true;
            self.stop_at = None;
            self.reply_only = false;
            sink.send(AgentEvent::Waiting);
            return;
        }
        self.inner.done = true;
        self.finished = true;
        sink.done(ok, Some(subtype));
    }
}

impl super::process::Interactive for ClaudeLive {
    fn handle(&mut self, line: &str, sink: &EventSink) {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            self.inner.handle(line, sink);
            return;
        };
        // Replying again after waiting (to a message, or about finished
        // background work): a stop now is the reply's.
        if self.waiting && matches!(s(&v, "type"), Some("assistant" | "stream_event")) && v["parent_tool_use_id"].is_null() {
            self.waiting = false;
        }
        // Claude asks the model with these messages now: they're taken in.
        // (It echoes them back only once the reply starts, seconds later
        // with thinking; the message would wait greyed out until then.)
        if s(&v, "type") == Some("system") && s(&v, "subtype") == Some("status") {
            for u in v["user_message_uuids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                self.taken_in(u, sink);
            }
        }
        match s(&v, "type").unwrap_or("") {
            "control_request" => self.on_request(&v, sink),
            "control_cancel_request" => {
                if let Some(id) = s(&v, "request_id") {
                    if self.asks.remove(id).is_some() {
                        sink.send(AgentEvent::PermissionClosed { id: id.to_string() });
                    }
                }
            }
            // Claude's answer to taking a message back, or to stopping a task.
            "control_response" => {
                let r = &v["response"];
                if let Some(id) = s(r, "request_id").filter(|id| self.stopping.remove(*id)) {
                    if s(r, "subtype") == Some("error") {
                        sink.notice(format!("Couldn't stop that task: {}", s(r, "error").unwrap_or("Claude Code refused")));
                    }
                    let _ = id;
                    return;
                }
                if let Some(key) = s(r, "request_id").and_then(|id| self.unsteers.remove(id)) {
                    let taken_back = s(r, "subtype") == Some("success") && r["response"]["cancelled"].as_bool() == Some(true);
                    if taken_back {
                        self.steers.retain(|_, (_, _, k)| *k != key);
                    }
                    sink.send(AgentEvent::Unsteered { key, taken_back });
                }
            }
            "keep_alive" => {}
            // A prompt line taken in: messages sent during the turn are
            // recorded where Claude read them.
            "user" if v["isReplay"].as_bool() == Some(true) => {
                if let Some(u) = s(&v, "uuid") {
                    self.taken_in(u, sink);
                }
            }
            "system" if s(&v, "subtype") == Some("background_tasks_changed") => {
                let before: Vec<String> = self.tasks.iter().map(|(t, _)| t.clone()).collect();
                self.background = v["tasks"].as_array().map(|a| a.len()).unwrap_or(0);
                self.tasks = v["tasks"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|t| Some((s(t, "task_id")?.to_string(), s(t, "description").map(String::from)))).collect())
                    .unwrap_or_default();
                // Claude reports back on finished work in a turn of its own,
                // however long that takes: no limit of Lary's.
                self.inner.handle(line, sink);
                // But not on work the user stopped (it only notes it for the
                // next message): with the last of it stopped while the reply
                // was done, the turn is over.
                let gone: Vec<&String> = before.iter().filter(|t| !self.tasks.iter().any(|(n, _)| n == *t)).collect();
                if self.waiting && !self.finished && self.background == 0 && !gone.is_empty() && gone.iter().all(|t| self.stopped_tasks.contains(*t)) {
                    self.waiting = false;
                    self.inner.done = true;
                    self.finished = true;
                    sink.done(true, Some("success".into()));
                }
            }
            // The mode Claude runs in; it changes when a plan is approved.
            "system" if s(&v, "permissionMode").is_some() => {
                let mode = s(&v, "permissionMode").unwrap_or("default").to_string();
                if s(&v, "subtype") == Some("status") && self.mode.as_deref().is_some_and(|m| m != mode) {
                    sink.send(AgentEvent::Mode { id: mode.clone() });
                }
                self.mode = Some(mode);
                self.inner.handle(line, sink);
            }
            "result" => self.on_result(&v, sink),
            _ => self.inner.handle(line, sink),
        }
    }

    fn command(&mut self, cmd: TurnCommand, sink: &EventSink) {
        match cmd {
            TurnCommand::Cancel | TurnCommand::Interrupt => {
                let all = matches!(cmd, TurnCommand::Cancel);
                // Only background work was left: there's no reply to stop,
                // and stopping everything ends it with Claude.
                if self.waiting && !self.finished {
                    if all {
                        self.inner.done = true;
                        self.finished = true;
                        sink.done(false, Some("cancelled".into()));
                    }
                    return;
                }
                // Stopping everything wins over stopping just the reply.
                if all {
                    self.reply_only = false;
                } else if self.stop_at.is_none() {
                    self.reply_only = true;
                }
                if self.stop_at.is_none() && !self.finished {
                    self.host_requests += 1;
                    self.out.push(json!({"type": "control_request", "request_id": format!("lary_{}", self.host_requests), "request": {"subtype": "interrupt"}}).to_string());
                    self.stop_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
                }
            }
            TurnCommand::Permission { request_id, reply } => self.answer(&request_id, reply, sink),
            TurnCommand::StopTask { tool_id, description } => match self.task_of(&tool_id, description.as_deref()) {
                Some(task) => {
                    // What a command started can outlive its shell (an
                    // emulator, a server): noted now, ended if it does.
                    let tree = self.agent_pid.zip(self.inner.bg_commands.get(&tool_id)).and_then(|(pid, c)| crate::task_tree::note(pid, c));
                    if let Some(tree) = tree {
                        crate::task_tree::end_later(tree, std::time::Duration::from_millis(2500));
                    }
                    self.host_requests += 1;
                    let rid = format!("lary_{}", self.host_requests);
                    self.stopping.insert(rid.clone());
                    self.stopped_tasks.insert(task.clone());
                    self.out.push(json!({"type": "control_request", "request_id": rid, "request": {"subtype": "stop_task", "task_id": task}}).to_string());
                }
                None => sink.notice("Claude Code doesn't list that task as running, so it couldn't be stopped on its own"),
            },
            TurnCommand::Steer { text, attachments, now, key } => {
                if self.finished {
                    return;
                }
                let id = uuid::Uuid::new_v4().to_string();
                let line = self.user_line(&text, &attachments, now, Some(&id));
                self.steers.insert(id, (text, attachments, key));
                self.out.push(line);
            }
            TurnCommand::Unsteer { key } => {
                let uuid = self.steers.iter().find(|(_, (_, _, k))| *k == key).map(|(u, _)| u.clone());
                match uuid {
                    // Claude holds it until its next step: ask for it back.
                    Some(uuid) if !self.finished => {
                        self.host_requests += 1;
                        let rid = format!("lary_{}", self.host_requests);
                        self.unsteers.insert(rid.clone(), key);
                        self.out.push(json!({"type": "control_request", "request_id": rid, "request": {"subtype": "cancel_async_message", "message_uuid": uuid}}).to_string());
                    }
                    _ => sink.send(AgentEvent::Unsteered { key, taken_back: false }),
                }
            }
        }
    }

    fn take_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.out)
    }

    fn finished(&self) -> bool {
        self.finished
    }

    fn stop_deadline(&self) -> Option<std::time::Instant> {
        self.stop_at
    }

    fn started(&mut self, pid: u32) {
        self.agent_pid = Some(pid);
    }
}

/// An inline image block for an attached image file.
fn image_block(path: &str, mime: Option<&str>) -> Option<Value> {
    use base64::Engine;
    let lower = path.to_ascii_lowercase();
    let media = mime.map(String::from).or_else(|| {
        [("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp")]
            .iter()
            .find(|(e, _)| lower.ends_with(&format!(".{e}")))
            .map(|(_, m)| m.to_string())
    })?;
    if !matches!(media.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp") || std::fs::metadata(path).ok()?.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(path).ok()?);
    Some(json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}}))
}

/// The "always allow" choice, named by the rule Claude Code would add.
fn always_label(suggestions: &Value) -> String {
    let rules: Vec<String> = suggestions
        .as_array()
        .into_iter()
        .flatten()
        .filter(|u| s(u, "type") == Some("addRules"))
        .flat_map(|u| u["rules"].as_array().cloned().unwrap_or_default())
        .filter_map(|r| s(&r, "ruleContent").map(|c| format!("{}({c})", s(&r, "toolName").unwrap_or(""))).or_else(|| s(&r, "toolName").map(String::from)))
        .collect();
    let mode = suggestions.as_array().into_iter().flatten().find(|u| s(u, "type") == Some("setMode")).and_then(|u| s(u, "mode"));
    match (rules.first(), mode) {
        (Some(r), _) => format!("Always allow {r}"),
        (None, Some("acceptEdits")) => "Allow all edits this session".into(),
        _ => "Always allow".into(),
    }
}

/// Incremental parser for Claude Code stream-json.
#[derive(Default)]
pub struct ClaudeStream {
    pub done: bool,
    failed: bool,
    /// The model last reported for the chat itself: an answer from another
    /// (a fallback mid-turn) is reported again.
    model: Option<String>,
    /// Message ids whose text/thinking already arrived as partial deltas.
    streamed: HashSet<String>,
    current_msg: Option<String>,
    seen_tools: HashSet<String>,
    /// Background task id (shell id / async agent id) → tool call id.
    bg_by_task: HashMap<String, String>,
    /// Each task's run going now (`run_id`): a task taken up again (a
    /// finished subagent sent a message) runs anew under the same task id,
    /// and what an earlier run reports late is stale.
    task_runs: HashMap<String, String>,
    /// Tool calls started with `run_in_background`.
    bg_tools: HashSet<String>,
    /// The command each background shell call runs (its tool call id).
    bg_commands: HashMap<String, String>,
    /// TaskStop / KillShell call id → task id it targets.
    stop_calls: HashMap<String, String>,
    /// BashOutput / TaskOutput call id → task id it reads.
    output_calls: HashMap<String, String>,
    /// SendMessage calls: a message to a subagent, which runs it again. The
    /// work is the subagent's (its own row), never the call's.
    msg_calls: HashSet<String>,
    /// Tool ids already seen inside subagents.
    side_tools: HashSet<String>,
    /// The model each subagent (by parent tool id) was last seen on.
    side_models: HashMap<String, String>,
    /// Subagent message ids whose usage was recorded.
    side_usage: HashSet<String>,
    /// Tool calls already marked denied by a `permission_denied` event.
    pub(crate) denied: HashSet<String>,
    /// Tool calls the user denied (or stopped while they waited): not
    /// "denied without asking".
    pub(crate) user_denied: HashSet<String>,
    /// An API retry streak was announced (until the next response starts).
    retrying: bool,
    /// A safeguard refusal was announced (its `fallback` block and the
    /// result's `refusal` stop reason need no second notice).
    refusal_noted: bool,
    switch_noted: bool,
    /// The output-token cut-off was announced.
    cutoff_noted: bool,
    /// Tool calls the model is still writing, by content block index.
    writing: HashMap<u64, Writing>,
    /// Tool calls shown while being written: their full input still has
    /// to replace the partial one.
    partial_tools: HashSet<String>,
    /// Claude Code's task list (TaskCreate, TaskUpdate), shown as the
    /// chat's to-dos as it stands: (task id, subject, status).
    tasks: Vec<(String, String, PlanStatus)>,
    /// TaskCreate calls waiting for their task's id: call id → subject.
    creating: HashMap<String, String>,
    /// Thinking blocks of the message being streamed, by content index.
    thinking_blocks: HashSet<u64>,
    /// Streamed thinking blocks already turned into text as narration, by
    /// the start of their signature.
    narrated: HashSet<String>,
    /// Claude Code's own state file for this run (`.claude.json`): the
    /// plan's per-model weekly window is named from its list there.
    pub(crate) state_file: Option<std::path::PathBuf>,
    /// That window's name ("Fable"), once read.
    bucket: Option<String>,
}

/// A tool call whose input is still streaming in.
struct Writing {
    id: String,
    name: String,
    json: String,
    shown_len: usize,
    shown_at: Option<std::time::Instant>,
}

/// How often a tool call being written is redrawn.
const WRITING_EVERY: std::time::Duration = std::time::Duration::from_millis(120);

impl LineParser for ClaudeStream {
    fn handle(&mut self, line: &str, sink: &EventSink) {
        let Some(v) = json_line(line, sink) else { return };
        // Subagent (Task / Agent) traffic carries parent_tool_use_id: record
        // it into the parent tool's nested transcript.
        if let Some(parent) = s(&v, "parent_tool_use_id").filter(|p| !p.is_empty()) {
            let parent = parent.to_string();
            self.side(&v, &parent, sink);
            return;
        }
        match s(&v, "type").unwrap_or("") {
            "system" => self.system(&v, sink),
            "stream_event" => self.stream_event(&v["event"], sink),
            "assistant" => self.assistant(&v, sink),
            "user" => self.user(&v, sink),
            "result" => self.result(&v, sink),
            "rate_limit_event" => {
                let info = &v["rate_limit_info"];
                let bucket = info["unifiedWindows"]["seven_day_overage_included"].is_object().then(|| self.bucket_name());
                rate_limit(info, bucket.as_deref(), sink)
            }
            // Heartbeats, tool-use summaries, prompt suggestions, auth
            // progress and /clear resets carry nothing a transcript keeps.
            "tool_progress" | "tool_use_summary" | "prompt_suggestion" | "auth_status" | "conversation_reset" => {}
            _ => sink.log(line),
        }
    }

    fn done(&self) -> bool {
        self.done
    }

    fn failed(&self) -> bool {
        self.failed
    }
}

impl ClaudeStream {
    /// The plan's per-model window's name, read from Claude Code's state
    /// file the first time it's needed.
    fn bucket_name(&mut self) -> String {
        if self.bucket.is_none() {
            self.bucket = Some(bucket_name_in(self.state_file.as_deref()));
        }
        self.bucket.clone().unwrap_or_default()
    }

    fn system(&mut self, v: &Value, sink: &EventSink) {
        match s(v, "subtype").unwrap_or("") {
            "init" => {
                if let Some(id) = s(v, "session_id") {
                    sink.send(AgentEvent::NativeSession { id: id.to_string(), path: None });
                }
                if let Some(m) = s(v, "model") {
                    self.model = Some(m.to_string());
                    sink.send(AgentEvent::Model { model: m.to_string() });
                }
            }
            "compact_boundary" => sink.notice("Context compacted"),
            "api_retry" => {
                // One notice per retry streak; every attempt goes to the log.
                if !self.retrying {
                    self.retrying = true;
                    let status = v["error_status"].as_u64().map(|c| format!(" ({c})")).unwrap_or_default();
                    let what = match s(v, "error").unwrap_or("unknown") {
                        "overloaded" => "is overloaded".to_string(),
                        "rate_limit" => "rate limit hit".to_string(),
                        "server_error" => "server error".to_string(),
                        "unknown" => "request failed".to_string(),
                        other => other.replace('_', " "),
                    };
                    sink.notice(format!("Claude API {what}{status}, retrying…"));
                }
                sink.log(format!("API retry {}/{}: {}", u(v, "attempt"), u(v, "max_retries"), s(v, "error").unwrap_or("")));
            }
            "permission_denied" => {
                if let Some(id) = s(v, "tool_use_id") {
                    self.denied.insert(id.to_string());
                    sink.send(AgentEvent::ToolUpdate {
                        id: id.to_string(),
                        status: Some(ToolStatus::Failed),
                        output: Some(s(v, "message").unwrap_or("Permission denied").to_string()),
                        diffs: Vec::new(),
                        is_error: true,
                        title: None,
                    });
                }
            }
            "informational" | "local_command_output" => {
                if let Some(c) = s(v, "content").map(str::trim).filter(|c| !c.is_empty()) {
                    sink.notice(c);
                }
            }
            "model_refusal_fallback" => {
                self.refusal_noted = true;
                self.switch_noted = true;
                let to = s(v, "fallback_model").unwrap_or("the fallback model");
                sink.notice(s(v, "content").map(str::trim).filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| format!("Safeguards flagged this message; retrying on {to}")));
            }
            "model_refusal_no_fallback" => {
                self.refusal_noted = true;
                sink.notice(s(v, "content").map(str::trim).filter(|c| !c.is_empty()).unwrap_or("Safeguards stopped this response"));
            }
            // A task starts, or starts again: a finished subagent sent a
            // message (SendMessage) runs anew under its task id, started by
            // that call. Its row (the call that first started it, where its
            // new messages land too) is running again.
            "task_started" => {
                let Some(task) = s(v, "task_id") else { return };
                if let Some(run) = s(v, "run_id") {
                    self.task_runs.insert(task.to_string(), run.to_string());
                }
                match (self.bg_by_task.get(task).cloned(), s(v, "tool_use_id")) {
                    (Some(row), Some(by)) if row != by => {
                        sink.send(AgentEvent::ToolUpdate { id: row, status: Some(ToolStatus::Running), output: None, diffs: Vec::new(), is_error: false, title: None });
                    }
                    // A message to a subagent this run knows no row of (it
                    // started outside this chat's record): the message is a
                    // step like any other, not work of its own, so it isn't
                    // listed as a background command.
                    (None, Some(by)) if self.msg_calls.contains(by) => {}
                    (None, Some(by)) => {
                        self.bg_by_task.insert(task.to_string(), by.to_string());
                        // Going on in the background (an MCP call that took
                        // long, a command sent there): what its call returns
                        // now is only a placeholder, and it runs until its
                        // notification.
                        let background = v["is_backgrounded"].as_bool() == Some(true);
                        if background {
                            self.bg_tools.insert(by.to_string());
                            sink.send(AgentEvent::ToolUpdate { id: by.to_string(), status: Some(ToolStatus::Running), output: None, diffs: Vec::new(), is_error: false, title: None });
                        }
                        sink.send(AgentEvent::ToolMeta { id: by.to_string(), duration_ms: None, background: background.then_some(true), agent_name: None, task_id: Some(task.to_string()) });
                    }
                    _ => {}
                }
            }
            "task_notification" => {
                // `worker_restart`: neither finished nor failed.
                if s(v, "reason") != Some("worker_restart") && !self.stale_run(v) {
                    if let (Some(id), Some(status)) = (self.task_row(v), task_status(s(v, "status").unwrap_or("completed"))) {
                        let output = s(v, "summary").filter(|x| !x.is_empty()).map(String::from);
                        sink.send(AgentEvent::ToolUpdate { id, status: Some(status), output, diffs: Vec::new(), is_error: false, title: None });
                    }
                }
            }
            "task_updated" => {
                let target = s(v, "task_id").and_then(|t| self.bg_by_task.get(t).cloned());
                if let (Some(id), Some(status), false) = (target, s(&v["patch"], "status").and_then(task_status).filter(|st| *st != ToolStatus::Running), self.stale_run(v)) {
                    sink.send(AgentEvent::ToolUpdate { id, status: Some(status), output: None, diffs: Vec::new(), is_error: false, title: None });
                }
            }
            "hook_response" => {
                if s(v, "outcome") == Some("error") {
                    let why = [s(v, "stderr"), s(v, "output"), s(v, "stdout")].into_iter().flatten().flat_map(str::lines).map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                    let event = s(v, "hook_event").or_else(|| s(v, "hook_name")).unwrap_or("A");
                    sink.notice(format!("{event} hook failed{}{why}", if why.is_empty() { "" } else { ": " }));
                }
            }
            "plugin_install" => {
                if s(v, "status") == Some("failed") {
                    sink.notice(format!("Plugin install failed: {} {}", s(v, "name").unwrap_or(""), s(v, "error").unwrap_or("")).trim_end().to_string());
                }
            }
            // Progress and bookkeeping with no transcript effect: hook start /
            // progress, the compacting status, thinking-token estimates, task
            // progress and live-set snapshots (completion arrives as
            // task_notification), session state, checkpoints, command lists,
            // shutdown and control-request progress.
            "hook_started" | "hook_progress" | "status" | "thinking_tokens" | "task_progress" | "background_tasks_changed" | "session_state_changed" | "files_persisted" | "commands_changed"
            | "worker_shutting_down" | "control_request_progress" => {}
            _ => sink.log(v.to_string()),
        }
    }

    fn stream_event(&mut self, ev: &Value, sink: &EventSink) {
        match s(ev, "type").unwrap_or("") {
            "message_start" => {
                self.current_msg = ev["message"]["id"].as_str().map(|s| s.to_string());
                self.retrying = false;
                self.writing.clear();
                self.thinking_blocks.clear();
            }
            // A tool call starts: show it right away, then as it is written.
            "content_block_start" => {
                let b = &ev["content_block"];
                // Each thinking block streams into a part of its own: one
                // may turn out to be narration once its signature arrives.
                if let (Some("thinking"), Some(i)) = (s(b, "type"), ev["index"].as_u64()) {
                    self.thinking_blocks.insert(i);
                    sink.send(AgentEvent::ReasoningBlock);
                }
                if let (Some("tool_use"), Some(id), Some(name), Some(i)) = (s(b, "type"), s(b, "id"), s(b, "name"), ev["index"].as_u64()) {
                    if self.seen_tools.insert(id.to_string()) {
                        self.partial_tools.insert(id.to_string());
                        self.writing.insert(i, Writing { id: id.to_string(), name: name.to_string(), json: String::new(), shown_len: 0, shown_at: None });
                        sink.send(AgentEvent::ToolStart { tool: claude_tool(id.to_string(), name, json!({})) });
                    }
                }
            }
            "content_block_stop" => {
                if let Some(i) = ev["index"].as_u64() {
                    self.writing.remove(&i);
                }
            }
            "message_delta" if s(&ev["delta"], "stop_reason") == Some("max_tokens") && !self.cutoff_noted => {
                self.cutoff_noted = true;
                sink.notice("Response hit the output token limit");
            }
            // The reply is done; background work may still keep the turn.
            "message_delta" if s(&ev["delta"], "stop_reason") == Some("end_turn") => sink.send(AgentEvent::Idle),
            "content_block_delta" => {
                let d = &ev["delta"];
                match s(d, "type").unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = d["text"].as_str() {
                            self.mark_streamed();
                            sink.text(t);
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = d["thinking"].as_str() {
                            self.mark_streamed();
                            sink.send(AgentEvent::ReasoningDelta { text: t.to_string() });
                        }
                    }
                    // A thinking block's signature says whether it was
                    // narration: words for the reader, shown as text.
                    "signature_delta" => {
                        if let (Some(i), Some(sig)) = (ev["index"].as_u64(), d["signature"].as_str()) {
                            if self.thinking_blocks.contains(&i) && is_narration_signature(sig) && self.narrated.insert(signature_key(sig)) {
                                sink.send(AgentEvent::ReasoningToText { back: 0 });
                            }
                        }
                    }
                    // A tool call's input as it is written (a command, a
                    // file's new content): redrawn a few times a second.
                    "input_json_delta" => {
                        let (Some(i), Some(part)) = (ev["index"].as_u64(), d["partial_json"].as_str()) else { return };
                        let Some(w) = self.writing.get_mut(&i) else { return };
                        w.json.push_str(part);
                        let due = w.shown_at.map_or(true, |t| t.elapsed() >= WRITING_EVERY);
                        if due && w.json.len() > w.shown_len {
                            if let Some(input) = complete_json(&w.json) {
                                w.shown_len = w.json.len();
                                w.shown_at = Some(std::time::Instant::now());
                                sink.send(AgentEvent::ToolStart { tool: claude_tool(w.id.clone(), &w.name, input) });
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, v: &Value, sink: &EventSink) {
        let msg = &v["message"];
        if let Some(err) = s(v, "error") {
            let text = content_text(&msg["content"]);
            sink.error(if text.is_empty() { format!("API error: {err}") } else { text });
            return;
        }
        let mid = s(msg, "id").unwrap_or("").to_string();
        // The model that actually answered: Claude Code may fall back to
        // another during a turn.
        if let Some(m) = s(msg, "model").filter(|m| !m.starts_with('<') && self.model.as_deref() != Some(*m)) {
            self.model = Some(m.to_string());
            sink.send(AgentEvent::Model { model: m.to_string() });
        }
        // Each API call's usage tells how full the context is now (token
        // totals come with the result).
        if let Some(us) = msg.get("usage").filter(|u| u.is_object()) {
            let context = u(us, "input_tokens") + u(us, "cache_read_input_tokens") + u(us, "cache_creation_input_tokens");
            if context > 0 {
                sink.send(AgentEvent::Usage { usage: Usage { context_tokens: Some(context), ..Default::default() } });
            }
        }
        let streamed = self.streamed.contains(&mid);
        let Some(blocks) = msg.get("content").and_then(|c| c.as_array()) else { return };
        for (i, b) in blocks.iter().enumerate() {
            match s(b, "type").unwrap_or("") {
                "text" if !streamed => {
                    if let Some(t) = b["text"].as_str() {
                        sink.send(AgentEvent::Text { text: t.to_string() });
                    }
                }
                "thinking" => {
                    let text = b["thinking"].as_str().unwrap_or("");
                    let narration = narration_at(v, i) || is_narration_block(b);
                    if streamed {
                        // Streamed as reasoning; narration its signature
                        // didn't reveal while streaming turns into text now.
                        if narration && !text.trim().is_empty() && self.narrated.insert(signature_key(s(b, "signature").unwrap_or(text))) {
                            sink.send(AgentEvent::ReasoningToText { back: 0 });
                        }
                    } else if !text.is_empty() {
                        sink.send(if narration {
                            AgentEvent::Text { text: text.to_string() }
                        } else {
                            AgentEvent::Reasoning { text: text.to_string(), duration_ms: v["thinking_duration_ms"].as_u64() }
                        });
                    }
                }
                "tool_use" | "server_tool_use" => {
                    let id = s(b, "id").unwrap_or("").to_string();
                    // New, or shown while it was written: the full input now.
                    if self.seen_tools.insert(id.clone()) || self.partial_tools.remove(&id) {
                        let name = s(b, "name").unwrap_or("tool");
                        let input = b.get("input").cloned().unwrap_or(Value::Null);
                        match name {
                            "TodoWrite" => {
                                if let Some(entries) = input.get("todos").and_then(plan_entries) {
                                    sink.send(AgentEvent::Plan { entries });
                                }
                            }
                            // Its task list: a task is added once its id comes
                            // back; an update applies at once.
                            "TaskCreate" => {
                                self.creating.insert(id.clone(), s(&input, "subject").unwrap_or("").to_string());
                            }
                            "TaskUpdate" => self.task_updated(&input, sink),
                            _ => {}
                        }
                        self.track_background(&id, name, &input);
                        sink.send(AgentEvent::ToolStart { tool: claude_tool(id, name, input) });
                    }
                }
                // Model switch (`--fallback-model`, or a safeguard refusal
                // already announced by its system event).
                "fallback" => {
                    if !std::mem::take(&mut self.switch_noted) {
                        let from = s(&b["from"], "model").unwrap_or("the requested model");
                        let to = s(&b["to"], "model").unwrap_or("a fallback model");
                        sink.notice(format!("Switched from {from} to {to}"));
                    }
                }
                // `redacted_thinking` is encrypted: nothing to show.
                _ => {
                    if let Some((id, output, is_error)) = server_tool_result(b) {
                        let status = if is_error { ToolStatus::Failed } else { ToolStatus::Completed };
                        sink.send(AgentEvent::ToolUpdate { id, status: Some(status), output: Some(output), diffs: Vec::new(), is_error, title: None });
                    }
                }
            }
        }
        // Without partial messages the end of the reply comes with it.
        if s(msg, "stop_reason") == Some("end_turn") {
            sink.send(AgentEvent::Idle);
        }
    }

    fn user(&mut self, v: &Value, sink: &EventSink) {
        let meta = v.get("tool_use_result").cloned();
        let content = &v["message"]["content"];
        // Background task notifications arrive as plain user text.
        if let Some(t) = content.as_str() {
            self.task_notifications(t, sink);
            return;
        }
        let Some(blocks) = content.as_array() else { return };
        for b in blocks {
            match s(b, "type") {
                Some("text") => self.task_notifications(s(b, "text").unwrap_or(""), sink),
                Some("tool_result") => {
                    let id = s(b, "tool_use_id").unwrap_or("").to_string();
                    let is_error = b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                    let (output, images) = result_content(&b["content"]);
                    let diffs = meta.as_ref().map(diffs_from_result).unwrap_or_default();
                    if !images.is_empty() {
                        sink.send(AgentEvent::ToolImages { id: id.clone(), images });
                    }
                    self.tool_result(id, output, is_error, diffs, meta.as_ref(), sink);
                }
                _ => {}
            }
        }
    }

    fn tool_result(&mut self, id: String, output: String, is_error: bool, diffs: Vec<FileDiff>, meta: Option<&Value>, sink: &EventSink) {
        // A task made: its id ("Task #3 created successfully: …").
        if let Some(subject) = self.creating.remove(&id).filter(|_| !is_error) {
            let task = meta.and_then(|m| m["task"]["id"].as_str().map(String::from)).or_else(|| created_task_id(&output));
            if let Some(task) = task {
                let subject = meta.and_then(|m| m["task"]["subject"].as_str()).map(String::from).unwrap_or(subject);
                self.add_task(task, subject);
                self.send_tasks(sink);
            }
        }
        // Subagent facts from the Agent / Task result.
        if let Some(m) = meta.filter(|m| m.is_object()) {
            let dur = m.get("totalDurationMs").and_then(|d| d.as_u64());
            let agent_name = s(m, "agentType").map(|a| a.to_string());
            let is_async = m.get("isAsync").and_then(|a| a.as_bool()).unwrap_or(false) || s(m, "status") == Some("async_launched");
            // A message to a subagent names that subagent in its result:
            // the work stays the subagent's own call, the message a step.
            let note = self.msg_calls.contains(&id);
            let is_async = is_async && !note;
            // What later calls name the work by (a message to the subagent).
            let task_id = s(m, "agentId").or_else(|| s(m, "backgroundTaskId")).map(String::from).filter(|_| !note);
            if dur.is_some() || agent_name.is_some() || is_async || task_id.is_some() {
                sink.send(AgentEvent::ToolMeta { id: id.clone(), duration_ms: dur, background: is_async.then_some(true), agent_name, task_id });
            }
            if is_async && !is_error {
                self.bg_tools.insert(id.clone());
                if let Some(a) = s(m, "agentId") {
                    self.bg_by_task.insert(a.to_string(), id.clone());
                }
            } else if let Some(a) = s(m, "agentId").filter(|_| !note) {
                // One that ran to its end in the open can be sent a message
                // later too, and runs again in this row.
                self.bg_by_task.entry(a.to_string()).or_insert_with(|| id.clone());
            }
            if let Some(t) = s(m, "backgroundTaskId").filter(|_| !note) {
                self.bg_by_task.insert(t.to_string(), id.clone());
            }
        }
        if self.bg_tools.contains(&id) && !is_error {
            // Launched in the background: keep it running until a
            // notification / TaskStop / BashOutput says otherwise.
            if let Some(task) = background_task_id(&output) {
                self.bg_by_task.entry(task).or_insert_with(|| id.clone());
            }
            sink.send(AgentEvent::ToolUpdate { id, status: Some(ToolStatus::Running), output: Some(output), diffs, is_error: false, title: None });
            return;
        }
        if let Some(task) = self.stop_calls.remove(&id) {
            if !is_error {
                if let Some(target) = self.bg_by_task.get(&task).cloned() {
                    sink.send(AgentEvent::ToolUpdate { id: target, status: Some(ToolStatus::Cancelled), output: None, diffs: Vec::new(), is_error: false, title: None });
                }
            }
        }
        if let Some(task) = self.output_calls.remove(&id) {
            if let (Some(target), Some(state)) = (self.bg_by_task.get(&task).cloned(), output_status(&output)) {
                sink.send(AgentEvent::ToolUpdate { id: target, status: Some(state), output: Some(output.clone()), diffs: Vec::new(), is_error: false, title: None });
            }
        }
        // A call stopped while it ran: Claude Code words it as a refusal,
        // then corrects that. Neither the user nor a permission refused it.
        if is_error && output.contains("stopped while running, not refused") {
            sink.send(AgentEvent::ToolUpdate { id, status: Some(ToolStatus::Cancelled), output: Some("Stopped while it was running.".into()), diffs, is_error: false, title: None });
            return;
        }
        sink.send(AgentEvent::ToolUpdate {
            id,
            status: Some(if is_error { ToolStatus::Failed } else { ToolStatus::Completed }),
            output: Some(output),
            diffs,
            is_error,
            title: None,
        });
    }

    /// Remember calls that start, read or stop background work.
    fn track_background(&mut self, id: &str, name: &str, input: &Value) {
        if name == "SendMessage" {
            self.msg_calls.insert(id.to_string());
        }
        if input.get("run_in_background").and_then(|b| b.as_bool()).unwrap_or(false) || name == "Monitor" {
            self.bg_tools.insert(id.to_string());
            if let Some(c) = s(input, "command") {
                self.bg_commands.insert(id.to_string(), c.to_string());
            }
        }
        let target = ["task_id", "shell_id", "bash_id", "agent_id", "id"].iter().find_map(|k| s(input, k)).map(|t| t.to_string());
        if let Some(t) = target {
            match name {
                "TaskStop" | "KillShell" | "KillBash" => {
                    self.stop_calls.insert(id.to_string(), t);
                }
                "BashOutput" | "TaskOutput" => {
                    self.output_calls.insert(id.to_string(), t);
                }
                _ => {}
            }
        }
    }

    /// The row a task's report is about: the call that first started it
    /// (a task run again was started by another call, a SendMessage, but
    /// it's the same work), else the call the report names.
    fn task_row(&self, v: &Value) -> Option<String> {
        s(v, "task_id").and_then(|t| self.bg_by_task.get(t).cloned()).or_else(|| s(v, "tool_use_id").map(String::from))
    }

    /// A report from a run of the task that another run has since replaced.
    fn stale_run(&self, v: &Value) -> bool {
        match (s(v, "task_id"), s(v, "run_id")) {
            (Some(t), Some(r)) => self.task_runs.get(t).is_some_and(|now| now != r),
            _ => false,
        }
    }

    /// `<task-notification>` blocks report background work finishing.
    fn task_notifications(&mut self, text: &str, sink: &EventSink) {
        for n in parse_task_notifications(text) {
            let target = n.task_id.as_ref().and_then(|t| self.bg_by_task.get(t).cloned()).or_else(|| n.tool_use_id.clone());
            let Some(target) = target else { continue };
            let Some(status) = task_status(n.status.as_deref().unwrap_or("completed")) else { continue };
            sink.send(AgentEvent::ToolUpdate { id: target, status: Some(status), output: n.summary.clone(), diffs: Vec::new(), is_error: false, title: None });
        }
    }

    /// An event inside a subagent: wrap it for the parent tool.
    fn side(&mut self, v: &Value, parent: &str, sink: &EventSink) {
        let wrap = |e: AgentEvent| AgentEvent::Subagent { parent_tool_id: parent.to_string(), inner: Box::new(e) };
        match s(v, "type").unwrap_or("") {
            "assistant" => {
                let msg = &v["message"];
                // What the subagent runs on, and how full its context is.
                if let Some(m) = s(msg, "model").filter(|m| self.side_models.get(parent).map(|x| x != m).unwrap_or(true)) {
                    self.side_models.insert(parent.to_string(), m.to_string());
                    sink.send(wrap(AgentEvent::Model { model: m.to_string() }));
                }
                if let (Some(mid), Some(us)) = (s(msg, "id"), msg.get("usage").filter(|u| u.is_object())) {
                    let context = u(us, "input_tokens") + u(us, "cache_read_input_tokens") + u(us, "cache_creation_input_tokens");
                    if context > 0 && self.side_usage.insert(mid.to_string()) {
                        sink.send(wrap(AgentEvent::Usage { usage: Usage { context_tokens: Some(context), ..Default::default() } }));
                    }
                }
                let Some(blocks) = msg.get("content").and_then(|c| c.as_array()) else { return };
                for (i, b) in blocks.iter().enumerate() {
                    match s(b, "type").unwrap_or("") {
                        "text" => {
                            if let Some(t) = b["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                sink.send(wrap(AgentEvent::Text { text: t.to_string() }));
                            }
                        }
                        "thinking" => {
                            if let Some(t) = b["thinking"].as_str().filter(|t| !t.trim().is_empty()) {
                                let narration = narration_at(v, i) || is_narration_block(b);
                                sink.send(wrap(if narration {
                                    AgentEvent::Text { text: t.to_string() }
                                } else {
                                    AgentEvent::Reasoning { text: t.to_string(), duration_ms: None }
                                }));
                            }
                        }
                        "tool_use" | "server_tool_use" => {
                            let id = s(b, "id").unwrap_or("").to_string();
                            if self.side_tools.insert(id.clone()) {
                                let name = s(b, "name").unwrap_or("tool");
                                let input = b.get("input").cloned().unwrap_or(Value::Null);
                                sink.send(wrap(AgentEvent::ToolStart { tool: claude_tool(id, name, input) }));
                            }
                        }
                        _ => {
                            if let Some((id, output, is_error)) = server_tool_result(b) {
                                let status = if is_error { ToolStatus::Failed } else { ToolStatus::Completed };
                                sink.send(wrap(AgentEvent::ToolUpdate { id, status: Some(status), output: Some(output), diffs: Vec::new(), is_error, title: None }));
                            }
                        }
                    }
                }
            }
            "user" => {
                let meta = v.get("tool_use_result").cloned();
                let Some(blocks) = v["message"].get("content").and_then(|c| c.as_array()) else { return };
                for b in blocks {
                    if s(b, "type") != Some("tool_result") {
                        continue;
                    }
                    let id = s(b, "tool_use_id").unwrap_or("").to_string();
                    let is_error = b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                    let diffs = meta.as_ref().map(diffs_from_result).unwrap_or_default();
                    let (output, images) = result_content(&b["content"]);
                    if !images.is_empty() {
                        sink.send(wrap(AgentEvent::ToolImages { id: id.clone(), images }));
                    }
                    sink.send(wrap(AgentEvent::ToolUpdate {
                        id,
                        status: Some(if is_error { ToolStatus::Failed } else { ToolStatus::Completed }),
                        output: Some(output),
                        diffs,
                        is_error,
                        title: None,
                    }));
                }
            }
            _ => {}
        }
    }

    fn result(&mut self, v: &Value, sink: &EventSink) {
        let (ok, subtype) = self.turn_end(v, sink, v["total_cost_usd"].as_f64(), false);
        self.done = true;
        sink.done(ok, Some(subtype));
    }

    /// What a `result` reports, short of ending the turn: `cost` is this
    /// turn's own, and `stopped` marks the user's stop (its error result is
    /// no failure). Returns whether it succeeded, and its subtype.
    pub(crate) fn turn_end(&mut self, v: &Value, sink: &EventSink, cost: Option<f64>, stopped: bool) -> (bool, String) {
        let us = &v["usage"];
        if us.is_object() {
            sink.send(AgentEvent::Usage {
                usage: usage_from(
                    u(us, "input_tokens"),
                    u(us, "output_tokens"),
                    u(us, "cache_read_input_tokens"),
                    u(us, "cache_creation_input_tokens"),
                    // Part of output_tokens; shown as a breakdown.
                    u(&us["output_tokens_details"], "thinking_tokens"),
                    cost,
                ),
            });
        }
        if let Some(id) = s(v, "session_id") {
            sink.send(AgentEvent::NativeSession { id: id.to_string(), path: None });
        }
        // The authoritative list of denied calls (`permission_denied`
        // events are best-effort). A headless run can't ask, so say why.
        let denials = v["permission_denials"].as_array().cloned().unwrap_or_default();
        let mut denied_tools: Vec<&str> = Vec::new();
        for d in &denials {
            if let Some(id) = s(d, "tool_use_id").filter(|id| self.denied.insert(id.to_string())) {
                sink.send(AgentEvent::ToolUpdate { id: id.to_string(), status: Some(ToolStatus::Failed), output: None, diffs: Vec::new(), is_error: true, title: None });
            }
            let by_user = s(d, "tool_use_id").is_some_and(|id| self.user_denied.contains(id));
            if let Some(name) = s(d, "tool_name").filter(|n| !by_user && !denied_tools.contains(n)) {
                denied_tools.push(name);
            }
        }
        if !denied_tools.is_empty() {
            sink.notice(format!("Claude Code denied {} without asking: this run's permission mode doesn't allow it", denied_tools.join(", ")));
        }
        match s(v, "stop_reason") {
            Some("max_tokens") if !self.cutoff_noted => sink.notice("Response hit the output token limit"),
            Some("refusal") if !self.refusal_noted => sink.notice("Claude's safeguards stopped this response"),
            _ => {}
        }
        let is_error = v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
        let subtype = s(v, "subtype").unwrap_or("success").to_string();
        if stopped {
            return (false, "cancelled".to_string());
        }
        if is_error {
            let errors = v
                .get("errors")
                .and_then(|e| e.as_array())
                .map(|a| a.iter().map(content_text).collect::<Vec<_>>().join("\n"))
                .filter(|s| !s.is_empty());
            let label = match subtype.as_str() {
                "error_max_turns" => "Stopped at the turn limit (--max-turns)".to_string(),
                "error_max_budget_usd" => "Stopped at the spending limit (--max-budget-usd)".to_string(),
                "error_max_structured_output_retries" => "Gave up producing valid structured output".to_string(),
                "error_during_execution" => "Claude Code failed while running the turn".to_string(),
                other => other.replace('_', " "),
            };
            let msg = s(v, "result").map(|s| s.to_string()).filter(|s| !s.is_empty()).or(errors).unwrap_or(label);
            sink.error(msg);
            self.failed = true;
        }
        (!is_error, subtype)
    }

    fn mark_streamed(&mut self) {
        if let Some(id) = &self.current_msg {
            self.streamed.insert(id.clone());
        }
    }
}

/// Whether Claude Code lists content block `i` of this frame as narration
/// (`narration_block_indexes`, beside the message).
fn narration_at(v: &Value, i: usize) -> bool {
    v["narration_block_indexes"].as_array().is_some_and(|a| a.iter().any(|x| x.as_u64() == Some(i as u64)))
}

/// What identifies a thinking block across its stream and its frame: the
/// start of its signature (the part a chunked signature shares).
fn signature_key(sig: &str) -> String {
    sig.chars().take(48).collect()
}

/// One `<task-notification>` block.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TaskNotification {
    pub task_id: Option<String>,
    pub tool_use_id: Option<String>,
    pub status: Option<String>,
    pub summary: Option<String>,
}

fn tag(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let i = block.find(&open)? + open.len();
    let j = block[i..].find(&close)? + i;
    Some(block[i..j].trim().to_string()).filter(|v| !v.is_empty())
}

/// Parse every `<task-notification>` in a message (Claude Code's report of a
/// background shell / agent / monitor finishing).
pub fn parse_task_notifications(text: &str) -> Vec<TaskNotification> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<task-notification>") {
        let after = &rest[i + "<task-notification>".len()..];
        let end = after.find("</task-notification>").unwrap_or(after.len());
        let block = &after[..end];
        out.push(TaskNotification {
            task_id: tag(block, "task-id"),
            tool_use_id: tag(block, "tool-use-id"),
            status: tag(block, "status").map(|s| s.to_lowercase()),
            summary: tag(block, "summary").or_else(|| tag(block, "result")),
        });
        rest = &after[end..];
    }
    out
}

impl ClaudeStream {
    /// The task list as earlier turns left it: each turn's Claude Code starts
    /// with none of it here, and a later turn may only update it.
    pub fn seed_tasks(&mut self, history: &[Message]) {
        // Work started in earlier turns, by the id later calls name it by:
        // a subagent sent a message in this run (SendMessage) runs again in
        // its own row, the call that first started it. Without this the
        // message's call looked like new background work, and showed among
        // the terminals.
        fn rows(msgs: &[Message], out: &mut HashMap<String, String>) {
            for m in msgs {
                for t in m.tool_calls() {
                    if let Some(task) = t.task_id.as_deref().filter(|_| t.name != "SendMessage") {
                        out.entry(task.to_string()).or_insert_with(|| t.id.clone());
                    }
                    rows(&t.subagent, out);
                }
            }
        }
        rows(history, &mut self.bg_by_task);
        for m in history {
            for p in &m.parts {
                let Part::Tool(t) = p else { continue };
                match t.name.as_str() {
                    "TaskCreate" if !t.is_error => {
                        if let Some(id) = t.output.as_deref().and_then(created_task_id) {
                            self.add_task(id, s(&t.input, "subject").unwrap_or("").to_string());
                        }
                    }
                    "TaskUpdate" => {
                        self.update_task(&t.input);
                    }
                    _ => {}
                }
            }
        }
    }

    fn add_task(&mut self, id: String, subject: String) {
        match self.tasks.iter_mut().find(|t| t.0 == id) {
            Some(t) => t.1 = subject,
            None => self.tasks.push((id, subject, PlanStatus::Pending)),
        }
    }

    /// A TaskUpdate's input applied to the list: whether it changed.
    fn update_task(&mut self, input: &Value) -> bool {
        let Some(id) = input.get("taskId").and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string()))) else { return false };
        let status = s(input, "status");
        if status == Some("deleted") {
            let before = self.tasks.len();
            self.tasks.retain(|t| t.0 != id);
            return self.tasks.len() != before;
        }
        let Some(t) = self.tasks.iter_mut().find(|t| t.0 == id) else { return false };
        if let Some(subject) = s(input, "subject").filter(|x| !x.trim().is_empty()) {
            t.1 = subject.to_string();
        }
        if let Some(st) = status.and_then(todo_status) {
            t.2 = st;
        }
        true
    }

    /// A TaskUpdate: the list as it now stands, if it changed.
    fn task_updated(&mut self, input: &Value, sink: &EventSink) {
        if self.update_task(input) {
            self.send_tasks(sink);
        }
    }

    fn send_tasks(&self, sink: &EventSink) {
        let entries = self.tasks.iter().map(|(_, subject, status)| PlanEntry { content: subject.clone(), status: *status, priority: None }).collect();
        sink.send(AgentEvent::Plan { entries });
    }
}

/// The task a TaskCreate made, from its result: "Task #3 created successfully: …".
fn created_task_id(output: &str) -> Option<String> {
    let rest = output.trim().strip_prefix("Task #")?;
    let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!n.is_empty()).then_some(n)
}

/// A task's status as TaskUpdate names it.
fn todo_status(status: &str) -> Option<PlanStatus> {
    match status {
        "pending" => Some(PlanStatus::Pending),
        "in_progress" => Some(PlanStatus::InProgress),
        "completed" => Some(PlanStatus::Completed),
        _ => None,
    }
}

/// A Claude Code tool call, with the kinds the generic classifier gets wrong
/// fixed (TaskCreate is not a file write, ToolSearch is not a code search).
fn claude_tool(id: String, name: &str, input: Value) -> ToolCall {
    let mut t = tool(id, name, input);
    fix_tool_kind(&mut t);
    t
}

/// Tool result text and images. Image blocks (MCP / browser screenshots)
/// travel as images, not "[image]" lines; `tool_reference` blocks
/// (ToolSearch) read as "Loaded X" instead of raw JSON.
fn result_content(content: &Value) -> (String, Vec<Part>) {
    let images = image_parts(content);
    let loaded = loaded_tools(content);
    let text = match content.as_array() {
        Some(items) if !images.is_empty() || loaded.is_some() => {
            let rest: Vec<Value> = items.iter().filter(|b| !matches!(s(b, "type"), Some("image") | Some("tool_reference"))).cloned().collect();
            content_text(&Value::Array(rest))
        }
        _ => content_text(content),
    };
    let text = match loaded {
        Some(l) if text.trim().is_empty() => l,
        Some(l) => format!("{text}\n{l}"),
        None => text,
    };
    (text, images)
}

/// Background task status words (notifications, `task_updated` patches).
fn task_status(status: &str) -> Option<ToolStatus> {
    Some(match status.to_ascii_lowercase().as_str() {
        "failed" | "error" => ToolStatus::Failed,
        "killed" | "stopped" | "cancelled" | "canceled" => ToolStatus::Cancelled,
        "running" => ToolStatus::Running,
        "pending" => return None,
        _ => ToolStatus::Completed,
    })
}

/// A JSON object cut off mid-stream, closed so it parses: an open string
/// is ended, open arrays and objects are closed, and a key or comma left
/// hanging is dropped. None while nothing usable has arrived yet.
pub fn complete_json(partial: &str) -> Option<Value> {
    fn close(s: &str) -> Option<Value> {
        let mut stack = Vec::new();
        let (mut in_str, mut esc) = (false, false);
        for c in s.chars() {
            if in_str {
                match (esc, c) {
                    (true, _) => esc = false,
                    (false, '\\') => esc = true,
                    (false, '"') => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '{' => stack.push('}'),
                '[' => stack.push(']'),
                '}' | ']' => {
                    stack.pop();
                }
                _ => {}
            }
        }
        let mut out = s.to_string();
        if in_str {
            if esc {
                out.pop();
            }
            out.push('"');
        }
        out.extend(stack.iter().rev());
        serde_json::from_str(&out).ok()
    }
    if let Some(v) = close(partial) {
        return Some(v);
    }
    // A key or value cut short: go back to the last complete member.
    let (mut in_str, mut esc, mut last_comma) = (false, false, None);
    for (i, c) in partial.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
        } else if c == '"' {
            in_str = true;
        } else if c == ',' {
            last_comma = Some(i);
        }
    }
    close(&partial[..last_comma?])
}

/// A plan window by the name the plan limits read from the account use.
fn window_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "five_hour" => "5-hour",
        "seven_day" => "Weekly",
        "seven_day_opus" => "Weekly · Opus",
        "seven_day_sonnet" => "Weekly · Sonnet",
        _ => return None,
    })
}

/// `rate_limit_event`: the plan's windows for its meters (every one Claude
/// Code tracks, from the response headers, setup tokens' included; the
/// per-model week by `bucket`'s name), and a notice when the limit stops
/// the turn.
fn rate_limit(info: &Value, bucket: Option<&str>, sink: &EventSink) {
    let window = match s(info, "rateLimitType") {
        Some("five_hour") => " (5-hour limit)",
        Some("seven_day" | "seven_day_opus" | "seven_day_sonnet" | "seven_day_overage_included") => " (weekly limit)",
        _ => "",
    };
    match info["unifiedWindows"].as_object() {
        // Every window, on every change.
        Some(windows) => {
            for (kind, w) in windows {
                let name = match (kind.as_str(), bucket) {
                    ("seven_day_overage_included", Some(b)) => format!("Weekly · {b}"),
                    (k, _) => match window_name(k) {
                        Some(n) => n.to_string(),
                        None => continue,
                    },
                };
                let Some(u) = w["utilization"].as_f64() else { continue };
                sink.send(AgentEvent::RateLimit { window: name, used_pct: u * 100.0, resets_at: w["resetsAt"].as_i64() });
            }
        }
        // Older Claude Codes: the window that limits now.
        None => {
            let used = info["utilization"].as_f64().map(|u| u * 100.0).or_else(|| (s(info, "status") == Some("rejected")).then_some(100.0));
            if let (Some(name), Some(used_pct)) = (s(info, "rateLimitType").and_then(window_name), used) {
                sink.send(AgentEvent::RateLimit { window: name.to_string(), used_pct, resets_at: info["resetsAt"].as_i64() });
            }
        }
    }
    match s(info, "status") {
        Some("rejected") => {
            let resets = info["resetsAt"]
                .as_i64()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|t| format!(" · resets {}", t.with_timezone(&chrono::Local).format("%a %H:%M")))
                .unwrap_or_default();
            let credits = if s(info, "errorCode") == Some("credits_required") { " · buy usage credits to continue" } else { "" };
            sink.notice(format!("Usage limit reached{window}{resets}{credits}"));
        }
        Some(st) => sink.log(format!("rate limit {st}{window}: {:.0}% used", info["utilization"].as_f64().unwrap_or(0.0) * 100.0)),
        None => {}
    }
}

/// Whether this Claude Code shows its thinking when asked
/// (`--thinking-display summarized`: 2.1.325 and newer; without it the
/// thinking comes empty, and an older one would refuse to start with it).
/// Asked once per program file.
async fn shows_thinking(launch: &crate::request::Launch) -> bool {
    static SEEN: std::sync::Mutex<Option<HashMap<(std::path::PathBuf, u128), bool>>> = std::sync::Mutex::new(None);
    let stamp = std::fs::metadata(&launch.program).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let key = (launch.program.clone(), stamp);
    if let Some(known) = SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&key)).copied() {
        return known;
    }
    let lary_copy = crate::runtime::program(&AgentKind::ClaudeCode).is_some_and(|p| p == launch.program);
    let version = if lary_copy { crate::runtime::version(&AgentKind::ClaudeCode) } else { crate::detect::version_of(&launch.program).await };
    let ok = version.as_deref().is_some_and(|v| version_at_least(v, (2, 1, 325)));
    SEEN.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, ok);
    ok
}

/// "2.1.327 (Claude Code)" is at least `min`.
fn version_at_least(v: &str, min: (u64, u64, u64)) -> bool {
    let nums: Vec<u64> = v.split(|c: char| !c.is_ascii_digit() && c != '.').find(|t| t.contains('.')).unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let got = (nums.first().copied().unwrap_or(0), nums.get(1).copied().unwrap_or(0), nums.get(2).copied().unwrap_or(0));
    got >= min
}

/// Claude Code's state file for a run (`.claude.json`): in its config
/// folder when it has one of Lary's, else in the home folder.
fn state_file(req: &TurnRequest) -> Option<std::path::PathBuf> {
    let dir = req.launch.env.iter().find(|(k, _)| k == "CLAUDE_CONFIG_DIR").map(|(_, v)| std::path::PathBuf::from(v));
    match dir.or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from)) {
        Some(d) => Some(d.join(".claude.json")),
        None => dirs::home_dir().map(|h| h.join(".claude.json")),
    }
}

/// The name Claude Code gives the plan's per-model weekly window: the first
/// of the models its server lists for it (the list it keeps in its state
/// file), else its own default, Fable.
fn bucket_name_in(state: Option<&std::path::Path>) -> String {
    state
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["cachedGrowthBookFeatures"]["tengu_usage_overage_included_models"][0].as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Fable".into())
}

/// "Command running in background with ID: b8b97ntfm." → `b8b97ntfm`.
pub fn background_task_id(output: &str) -> Option<String> {
    let i = output.find("with ID:")? + "with ID:".len();
    let id: String = output[i..].trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    (!id.is_empty()).then_some(id)
}

/// Status reported by BashOutput / TaskOutput (`<status>completed</status>`).
fn output_status(output: &str) -> Option<ToolStatus> {
    let st = tag(output, "status").or_else(|| {
        let i = output.to_ascii_lowercase().find("status:")? + "status:".len();
        Some(output[i..].split_whitespace().next()?.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_lowercase())
    })?;
    Some(match st.as_str() {
        "running" => ToolStatus::Running,
        "failed" | "error" => ToolStatus::Failed,
        "killed" | "stopped" | "cancelled" => ToolStatus::Cancelled,
        "completed" | "done" | "exited" => ToolStatus::Completed,
        _ => return None,
    })
}

/// Kept for callers that used the old free function.
pub fn tool_result_text(content: &Value) -> String {
    content_text(content)
}

/// Claude's `tool_use_result` carries structured edit info.
fn diffs_from_result(meta: &Value) -> Vec<FileDiff> {
    let Some(path) = meta.get("filePath").and_then(|p| p.as_str()) else { return Vec::new() };
    if let Some(hunks) = meta.get("structuredPatch").and_then(|h| h.as_array()) {
        let mut unified = String::new();
        for h in hunks {
            unified.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                u(h, "oldStart"),
                u(h, "oldLines"),
                u(h, "newStart"),
                u(h, "newLines")
            ));
            if let Some(lines) = h["lines"].as_array() {
                for l in lines {
                    unified.push_str(l.as_str().unwrap_or(""));
                    unified.push('\n');
                }
            }
        }
        if !unified.is_empty() {
            let mut d = FileDiff::from_unified(path, unified);
            d.old_text = meta.get("originalFile").and_then(|s| s.as_str()).map(|s| s.to_string());
            return vec![d];
        }
    }
    if meta.get("type").and_then(|t| t.as_str()) == Some("create") {
        let content = meta.get("content").and_then(|c| c.as_str()).map(|s| s.to_string());
        return vec![FileDiff::from_texts(path, None, content)];
    }
    Vec::new()
}

/// Back-compat helper used by older callers.
pub fn todo_entries(input: &Value) -> Option<Vec<lary_core::PlanEntry>> {
    input.get("todos").and_then(plan_entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::process::Interactive;

    /// Feed a recorded control-protocol run to `ClaudeLive`, answering each
    /// request with `answer`; returns the events and the lines written back.
    fn live(fixture: &str, mut answer: impl FnMut(&PermissionRequest) -> Option<TurnCommand>) -> (Vec<AgentEvent>, Vec<Value>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = EventSink::new(tx);
        let mut p = ClaudeLive::default();
        let mut out = Vec::new();
        for l in fixture.lines().filter(|l| !l.trim().is_empty()) {
            p.handle(l, &sink);
            while let Ok(e) = rx.try_recv() {
                if let AgentEvent::Permission { request } = &e {
                    if let Some(c) = answer(request) {
                        p.command(c, &sink);
                    }
                }
                out.push(e);
            }
        }
        while let Ok(e) = rx.try_recv() {
            out.push(e);
        }
        let written = p.take_output().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        (out.into_iter().filter(|e| !matches!(e, AgentEvent::Log { .. })).collect(), written)
    }

    fn reply(id: &str, option: &str) -> Option<TurnCommand> {
        Some(TurnCommand::Permission { request_id: id.into(), reply: Reply::option(Some(option.into())) })
    }

    /// Feed lines to a live run started with prompt `p1`; its events, and
    /// whether it closed (finished).
    fn feed(p: &mut ClaudeLive, lines: &[&str]) -> Vec<AgentEvent> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = EventSink::new(tx);
        for l in lines {
            p.handle(l, &sink);
        }
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(e);
        }
        out.into_iter().filter(|e| !matches!(e, AgentEvent::Log { .. })).collect()
    }

    /// Real sequence (Claude Code 2.1.310, resumed after a run that left a
    /// background command): Claude first ends a turn of its own about that
    /// command, then takes in the prompt. The first end isn't ours.
    #[test]
    fn a_turn_before_the_prompt_is_not_ours() {
        let mut p = ClaudeLive { prompt: Some("p1".into()), ..Default::default() };
        let ev = feed(&mut p, &[
            r#"{"type":"system","subtype":"task_notification","task_id":"b1","tool_use_id":"toolu_old","status":"stopped","summary":"Background shell command didn't finish before the previous session ended"}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"","session_id":"s1","total_cost_usd":0}"#,
        ]);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Done { .. })), "{ev:?}");
        assert!(!p.finished());
        let ev = feed(&mut p, &[
            r#"{"type":"user","isReplay":true,"uuid":"p1","message":{"role":"user","content":[{"type":"text","text":"see this"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"SECOND"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"SECOND","session_id":"s1","total_cost_usd":0.01}"#,
        ]);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Text { text } if text == "SECOND")));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })));
        assert!(p.finished());
        // An error before the prompt is taken in is still the run's.
        let mut q = ClaudeLive { prompt: Some("p1".into()), ..Default::default() };
        let ev = feed(&mut q, &[r#"{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"session_id":"s1"}"#]);
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, .. })), "{ev:?}");
    }

    #[test]
    fn reads_versions() {
        assert!(version_at_least("2.1.327", (2, 1, 325)));
        assert!(version_at_least("2.1.325 (Claude Code)", (2, 1, 325)));
        assert!(version_at_least("3.0.0", (2, 1, 325)));
        assert!(!version_at_least("2.1.99 (Claude Code)", (2, 1, 325)));
        assert!(!version_at_least("1.0.128", (2, 1, 325)));
        assert!(!version_at_least("", (2, 1, 325)));
    }

    /// A real line (Claude Code 2.1.327, a setup token on a Fable turn):
    /// every window of the plan, the per-model one named as Claude Code
    /// names it, from the list in its state file.
    #[test]
    fn plan_windows_from_a_turn() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1794999600,"rateLimitType":"seven_day","utilization":0.94,"overageStatus":"rejected","overageDisabledReason":"out_of_credits","isUsingOverage":false,"surpassedThreshold":0.75,"unifiedWindows":{"five_hour":{"utilization":0.02,"resetsAt":1795006200,"status":"allowed"},"seven_day":{"utilization":0.94,"resetsAt":1794999600,"status":"allowed_warning","surpassedThreshold":0.75},"seven_day_overage_included":{"utilization":0.84,"resetsAt":1794999600,"status":"allowed_warning","surpassedThreshold":0.75}}},"uuid":"u1","session_id":"s1"}"#;
        let windows = |p: &mut ClaudeStream| {
            collect(p, &[line]).into_iter().filter_map(|e| match e { AgentEvent::RateLimit { window, used_pct, resets_at } => Some((window, used_pct, resets_at)), _ => None }).collect::<Vec<_>>()
        };
        let state = std::env::temp_dir().join(format!("lary-claude-state-{}.json", std::process::id()));
        std::fs::write(&state, r#"{"cachedGrowthBookFeatures":{"tengu_usage_overage_included_models":["Fable","Fable 5","Fable 5.1","Fable 5.2","Mythos 5.2"]}}"#).unwrap();
        let w = windows(&mut ClaudeStream { state_file: Some(state.clone()), ..Default::default() });
        let _ = std::fs::remove_file(&state);
        let got: Vec<(&str, i64, Option<i64>)> = w.iter().map(|(n, u, r)| (n.as_str(), u.round() as i64, *r)).collect();
        assert_eq!(got, vec![("5-hour", 2, Some(1795006200)), ("Weekly", 94, Some(1794999600)), ("Weekly · Fable", 84, Some(1794999600))]);
        // Without its state file: Claude Code's own default name.
        let w = windows(&mut ClaudeStream::default());
        assert!(w.iter().any(|(n, _, _)| n == "Weekly · Fable"), "{w:?}");
    }

    /// Real sequence: a background command outlives the reply. Claude keeps
    /// running until it ends, then reports back in a turn of its own.
    #[test]
    fn waits_for_background_work() {
        let mut p = ClaudeLive::default();
        let ev = feed(&mut p, &[
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b9","task_type":"local_bash","description":"ping"}]}"#,
            r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"STARTED"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"result":"STARTED","session_id":"s1","total_cost_usd":0.01}"#,
        ]);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Done { .. })), "{ev:?}");
        assert!(matches!(ev.last(), Some(AgentEvent::Waiting)));
        assert!(!p.finished() && p.waiting);
        // Nothing is being written: stopping the reply does nothing.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        p.command(TurnCommand::Interrupt, &EventSink::new(tx));
        assert!(rx.try_recv().is_err() && p.take_output().is_empty() && p.waiting);
        let ev = feed(&mut p, &[
            r#"{"type":"system","subtype":"task_notification","task_id":"b9","status":"completed"}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
            r#"{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"FINISHED"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"FINISHED","session_id":"s1","total_cost_usd":0.02}"#,
        ]);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Text { text } if text == "FINISHED")));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })));
        assert!(p.finished());
        // Stop while only background work is left ends the turn at once.
        let mut q = ClaudeLive::default();
        feed(&mut q, &[
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b9"}]}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"session_id":"s1"}"#,
        ]);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        q.command(TurnCommand::Cancel, &EventSink::new(tx));
        assert!(matches!(rx.try_recv(), Ok(AgentEvent::Done { ok: false, .. })));
        assert!(q.finished());
    }

    /// While waiting on background work Claude takes a new message as a
    /// turn of its own; stopping that reply leaves the background work
    /// running, and stopping everything ends it.
    #[test]
    fn a_message_while_background_work_runs() {
        let bg = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b9","task_type":"local_bash","description":"npm run dev"}]}"#;
        let end = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"session_id":"s1"}"#;
        let stopped = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"s1"}"#;
        let mut p = ClaudeLive::default();
        feed(&mut p, &[bg, end]);
        assert!(p.waiting);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        p.command(TurnCommand::Steer { text: "next".into(), attachments: Vec::new(), now: false, key: 1 }, &EventSink::new(tx));
        let uuid = serde_json::from_str::<Value>(&p.take_output()[0]).unwrap()["uuid"].as_str().unwrap().to_string();
        let taken = json!({"type": "user", "isReplay": true, "uuid": uuid, "message": {"role": "user", "content": "next"}}).to_string();
        let ev = feed(&mut p, &[taken.as_str()]);
        assert!(matches!(ev.last(), Some(AgentEvent::Steered { text, .. }) if text == "next"));
        assert!(!p.waiting, "replying again");
        // Stop the reply: an interrupt, then waiting again.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        p.command(TurnCommand::Interrupt, &EventSink::new(tx));
        assert_eq!(serde_json::from_str::<Value>(&p.take_output()[0]).unwrap()["request"]["subtype"], "interrupt");
        let ev = feed(&mut p, &[stopped]);
        assert!(matches!(ev.last(), Some(AgentEvent::Waiting)), "{ev:?}");
        assert!(p.waiting && !p.finished() && p.stop_deadline().is_none());
        // Claude reports back on its own: a stop then is the reply's too.
        feed(&mut p, &[r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m3"}},"parent_tool_use_id":null}"#]);
        assert!(!p.waiting);
        // Stop everything mid-reply: the turn ends when the reply has.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        p.command(TurnCommand::Cancel, &EventSink::new(tx));
        let ev = feed(&mut p, &[stopped]);
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, .. })), "{ev:?}");
        assert!(p.finished());
        // Taken in as soon as Claude asks the model with it (2.1.317's
        // status line), not when the reply starts; the echo then is no news.
        let mut r = ClaudeLive::default();
        feed(&mut r, &[bg, end]);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        r.command(TurnCommand::Steer { text: "and then".into(), attachments: Vec::new(), now: false, key: 2 }, &EventSink::new(tx));
        let uuid = serde_json::from_str::<Value>(&r.take_output()[0]).unwrap()["uuid"].as_str().unwrap().to_string();
        let asking = json!({"type": "system", "subtype": "status", "status": "requesting", "uuid": "x1", "user_message_uuids": [uuid]}).to_string();
        let ev = feed(&mut r, &[asking.as_str()]);
        assert!(matches!(ev.last(), Some(AgentEvent::Steered { text, .. }) if text == "and then"), "{ev:?}");
        assert!(!r.waiting);
        let echo = json!({"type": "user", "isReplay": true, "uuid": uuid, "message": {"role": "user", "content": "and then"}}).to_string();
        let ev = feed(&mut r, &[echo.as_str()]);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Steered { .. })), "{ev:?}");
        // A background subagent writing isn't the agent replying.
        let mut q = ClaudeLive::default();
        feed(&mut q, &[bg, end, r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m4"}},"parent_tool_use_id":"agent_1"}"#]);
        assert!(q.waiting);
    }

    /// Real run (Claude Code 2.1.310): `echo hi > a.txt` in Manual mode,
    /// approved once in Lary.
    #[test]
    fn live_approval() {
        let (ev, written) = live(include_str!("../../tests/fixtures/claude_live_approval.jsonl"), |r| reply(&r.id, "allow_once"));
        let req = ev.iter().find_map(|e| match e { AgentEvent::Permission { request } => Some(request), _ => None }).unwrap();
        assert_eq!(req.kind, RequestKind::Tool);
        assert!(req.title.contains("echo hi > a.txt"), "{}", req.title);
        let ids: Vec<&str> = req.options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["allow_once", "allow_always", "reject"]);
        assert_eq!(req.options[1].label, "Always allow Bash(echo hi *)");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { status: Some(ToolStatus::Approval), .. })));
        let r = &written[0]["response"];
        assert_eq!((r["request_id"].as_str(), r["response"]["behavior"].as_str()), (Some(req.id.as_str()), Some("allow")));
        assert_eq!(r["response"]["updatedInput"]["command"], "echo hi > a.txt");
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })));
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Notice { text } if text.contains("without asking"))));
    }

    /// Real run: AskUserQuestion answered from the question card.
    #[test]
    fn live_question() {
        let (ev, written) = live(include_str!("../../tests/fixtures/claude_live_question.jsonl"), |r| {
            Some(TurnCommand::Permission { request_id: r.id.clone(), reply: Reply { answers: vec![vec!["Blue".into()]], ..Default::default() } })
        });
        let req = ev.iter().find_map(|e| match e { AgentEvent::Permission { request } => Some(request), _ => None }).unwrap();
        assert_eq!((req.kind, req.questions.len()), (RequestKind::Question, 1));
        let q = &req.questions[0];
        assert_eq!((q.question.as_str(), q.header.as_deref(), q.options.len(), q.multi), ("Which color do you prefer?", Some("Color"), 2, false));
        let resp = &written[0]["response"]["response"];
        assert_eq!(resp["behavior"], "allow");
        assert_eq!(resp["updatedInput"]["answers"]["Which color do you prefer?"], "Blue");
        assert_eq!(resp["updatedInput"]["questions"][0]["question"], "Which color do you prefer?", "the input goes back whole");
    }

    /// Real run: plan mode, the plan approved with edits auto-accepted;
    /// Claude reports the mode it moved to.
    #[test]
    fn live_plan() {
        let (ev, written) = live(include_str!("../../tests/fixtures/claude_live_plan.jsonl"), |r| reply(&r.id, "approve_edits"));
        let req = ev.iter().find_map(|e| match e { AgentEvent::Permission { request } => Some(request), _ => None }).unwrap();
        assert_eq!(req.kind, RequestKind::Plan);
        assert!(req.plan.as_deref().unwrap_or("").starts_with("# Plan: create plan.txt"));
        let resp = &written[0]["response"]["response"];
        assert_eq!(resp["updatedPermissions"][0]["mode"], "acceptEdits");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Mode { id } if id == "acceptEdits")), "later turns start in the new mode");
    }

    /// A message sent into the turn can be taken back until Claude reads it
    /// (`cancel_async_message`); once read, Claude says so.
    #[test]
    fn live_take_back() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = EventSink::new(tx);
        let mut p = ClaudeLive::default();
        for (key, text) in [(7, "never mind"), (8, "too late")] {
            p.command(TurnCommand::Steer { text: text.into(), attachments: Vec::new(), now: false, key }, &sink);
        }
        let sent: Vec<Value> = p.take_output().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        p.command(TurnCommand::Unsteer { key: 7 }, &sink);
        let ask: Value = serde_json::from_str(&p.take_output()[0]).unwrap();
        assert_eq!((ask["request"]["subtype"].as_str(), ask["request"]["message_uuid"].as_str()), (Some("cancel_async_message"), sent[0]["uuid"].as_str()));
        let rid = ask["request_id"].as_str().unwrap();
        p.handle(&json!({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"cancelled": true}}}).to_string(), &sink);
        // The other was already read: Claude answers it wasn't cancelled.
        p.command(TurnCommand::Unsteer { key: 8 }, &sink);
        let ask: Value = serde_json::from_str(&p.take_output()[0]).unwrap();
        p.handle(&json!({"type": "control_response", "response": {"subtype": "success", "request_id": ask["request_id"], "response": {"cancelled": false}}}).to_string(), &sink);
        // One Lary never sent: nothing to ask.
        p.command(TurnCommand::Unsteer { key: 9 }, &sink);
        assert!(p.take_output().is_empty());
        let ev: Vec<AgentEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let answers: Vec<(u64, bool)> = ev.iter().filter_map(|e| match e { AgentEvent::Unsteered { key, taken_back } => Some((*key, *taken_back)), _ => None }).collect();
        assert_eq!(answers, [(7, true), (8, false), (9, false)]);
        // The turn may end now: only the message Claude kept is waited for.
        p.handle(&json!({"type": "user", "isReplay": true, "uuid": sent[1]["uuid"], "message": {"role": "user", "content": "too late"}}).to_string(), &sink);
        p.handle(r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s1","usage":{"input_tokens":1,"output_tokens":1}}"#, &sink);
        assert!(p.finished());
    }

    #[test]
    fn live_denial_steer_and_stop() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = EventSink::new(tx);
        let mut p = ClaudeLive::default();
        p.handle(r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"rm -rf build"},"tool_use_id":"t1"}}"#, &sink);
        p.command(TurnCommand::Permission { request_id: "r1".into(), reply: Reply { option_id: Some("reject".into()), message: Some("Use git clean instead".into()), ..Default::default() } }, &sink);
        let r: Value = serde_json::from_str(&p.take_output()[0]).unwrap();
        assert_eq!(r["response"]["response"], json!({"behavior": "deny", "message": "Use git clean instead"}));
        // A message for the running turn is recorded once Claude takes it in.
        p.command(TurnCommand::Steer { text: "also update the docs".into(), attachments: Vec::new(), now: false, key: 1 }, &sink);
        let line: Value = serde_json::from_str(&p.take_output()[0]).unwrap();
        let uuid = line["uuid"].as_str().unwrap().to_string();
        assert!(line.get("priority").is_none());
        // Its turn isn't over while the message waits.
        p.handle(r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s1","total_cost_usd":0.5,"usage":{"input_tokens":1,"output_tokens":1}}"#, &sink);
        assert!(!p.finished());
        p.handle(&json!({"type": "user", "isReplay": true, "uuid": uuid, "message": {"role": "user", "content": "also update the docs"}}).to_string(), &sink);
        p.handle(r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s1","total_cost_usd":0.8,"usage":{"input_tokens":1,"output_tokens":1}}"#, &sink);
        assert!(p.finished());
        let ev: Vec<AgentEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Steered { text, .. } if text == "also update the docs")));
        let costs: Vec<f64> = ev.iter().filter_map(|e| match e { AgentEvent::Usage { usage } => usage.cost_usd, _ => None }).collect();
        assert_eq!(costs.len(), 2);
        assert!((costs[1] - 0.3).abs() < 1e-9, "each turn's own cost: {costs:?}");
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Done { .. })).count(), 1);

        // Stop: an interrupt, and the error result that follows is no failure.
        let mut p = ClaudeLive::default();
        p.handle(r#"{"type":"control_request","request_id":"r2","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"a.txt","content":"x"},"tool_use_id":"t2"}}"#, &sink);
        p.command(TurnCommand::Cancel, &sink);
        let i: Value = serde_json::from_str(&p.take_output()[0]).unwrap();
        assert_eq!(i["request"]["subtype"], "interrupt");
        assert!(p.stop_deadline().is_some());
        p.handle(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"s1","permission_denials":[{"tool_name":"Write","tool_use_id":"t2"}]}"#, &sink);
        let ev: Vec<AgentEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::PermissionClosed { id } if id == "r2")));
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Error { .. } | AgentEvent::Notice { .. })), "{ev:?}");
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, stop_reason: Some(r) }) if r == "cancelled"));
    }

    #[test]
    fn images_go_inline() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        std::fs::write(&png, [0x89, b'P', b'N', b'G']).unwrap();
        let mut p = ClaudeLive::default();
        let atts = vec![
            Part::Image { mime: None, source: MediaSource::Path { path: png.to_string_lossy().to_string() } },
            Part::File { path: "notes.md".into(), mime: None, text: None },
        ];
        let line: Value = serde_json::from_str(&p.user_line("look", &atts, false, None)).unwrap();
        let blocks = line["message"]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["text"], "look\n\nAttached files:\n- @notes.md\n");
        assert_eq!((blocks[1]["type"].as_str(), blocks[1]["source"]["media_type"].as_str()), (Some("image"), Some("image/png")));
    }

    #[test]
    fn closes_partial_json() {
        assert_eq!(complete_json(r#"{"file_path":"a.rs","content":"one\ntwo"#), Some(json!({"file_path": "a.rs", "content": "one\ntwo"})));
        assert_eq!(complete_json(r#"{"file_path":"a.rs","cont"#), Some(json!({"file_path": "a.rs"})));
        assert_eq!(complete_json(r#"{"todos":[{"content":"x","st"#), Some(json!({"todos": [{"content": "x"}]})));
        assert_eq!(complete_json(r#"{"command":"echo \"#), Some(json!({"command": "echo "})));
        assert_eq!(complete_json(""), None);
    }

    #[test]
    fn shows_a_tool_while_it_is_written() {
        let lines = [
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"w1","name":"Write","input":{}}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/r/a.rs\",\"content\":\"fn a() {}\\nfn b"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"/r/a.rs","content":"fn a() {}\nfn b() {}\nfn c() {}\n"}}]},"parent_tool_use_id":null}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        let starts: Vec<&ToolCall> = ev.iter().filter_map(|e| match e { AgentEvent::ToolStart { tool } if tool.id == "w1" => Some(tool), _ => None }).collect();
        assert_eq!(starts.len(), 3, "placeholder, partial content, full input");
        assert!(starts[0].diffs.is_empty());
        assert_eq!(starts[1].diffs.first().map(|d| d.added), Some(2), "two lines written so far");
        assert_eq!(starts[2].diffs.first().map(|d| d.added), Some(3));
    }
    use crate::drivers::testutil::collect;
    use lary_core::ToolKind;

    #[test]
    fn task_tools_are_the_chats_todos() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"c1","name":"TaskCreate","input":{"subject":"Write the migration","description":"…"}},{"type":"tool_use","id":"c2","name":"TaskCreate","input":{"subject":"Add tests","description":"…"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"Task #1 created successfully: Write the migration"}]},"tool_use_result":{"task":{"id":"1","subject":"Write the migration"}}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"c2","content":"Task #2 created successfully: Add tests"}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"tool_use","id":"u1","name":"TaskUpdate","input":{"taskId":"1","status":"in_progress"}}]}}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        let plans: Vec<Vec<(String, PlanStatus)>> = ev.iter().filter_map(|e| match e { AgentEvent::Plan { entries } => Some(entries.iter().map(|x| (x.content.clone(), x.status)).collect()), _ => None }).collect();
        assert_eq!(plans.len(), 3, "two made, one update");
        assert_eq!(plans[2], vec![("Write the migration".to_string(), PlanStatus::InProgress), ("Add tests".to_string(), PlanStatus::Pending)]);

        // The next turn starts from that list and only updates it.
        let mut history = Message::new(lary_core::Role::Assistant, Vec::new());
        for (id, name, input, output) in [
            ("c1", "TaskCreate", json!({"subject": "Write the migration"}), "Task #1 created successfully: Write the migration"),
            ("c2", "TaskCreate", json!({"subject": "Add tests"}), "Task #2 created successfully: Add tests"),
            ("u1", "TaskUpdate", json!({"taskId": "1", "status": "completed"}), "Updated task #1 status"),
        ] {
            let mut t = claude_tool(id.into(), name, input);
            t.output = Some(output.into());
            history.parts.push(Part::Tool(t));
        }
        let mut next = ClaudeStream::default();
        next.seed_tasks(&[history]);
        let ev = collect(&mut next, &[r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m3","content":[{"type":"tool_use","id":"u2","name":"TaskUpdate","input":{"taskId":"2","status":"completed"}}]}}"#]);
        let last = ev.iter().rev().find_map(|e| match e { AgentEvent::Plan { entries } => Some(entries.iter().map(|x| x.status).collect::<Vec<_>>()), _ => None });
        assert_eq!(last, Some(vec![PlanStatus::Completed, PlanStatus::Completed]));
    }

    /// A thinking block's signature naming its kind, as the API writes it.
    fn signature(kind: &str) -> String {
        use base64::Engine;
        let mut b = vec![0x08, 0x04, 0x12, 0x60, 0x0a, 0x11, 0x08, 0x13, 0x18, 0x02, 0x38, 0x01, 0x42, kind.len() as u8];
        b.extend_from_slice(kind.as_bytes());
        b.extend((0..90u8).map(|i| i.wrapping_mul(37)));
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    /// What a reply holds, part by part: ("thinking" | "text", its text).
    fn shape(parts: &[Part]) -> Vec<(&'static str, String)> {
        parts
            .iter()
            .filter_map(|p| match p {
                Part::Reasoning { text, .. } => Some(("thinking", text.clone())),
                Part::Text { text } => Some(("text", text.clone())),
                _ => None,
            })
            .collect()
    }

    /// Narration (words for the reader that the API sends as a thinking
    /// block) shows as text, never as a thought: streamed right after real
    /// thinking, in whole frames, by Claude Code's own list, in subagents.
    #[test]
    fn narration_shows_as_text() {
        let (think, say) = (signature("thinking"), signature("narration"));
        let ev = |e: &str| format!(r#"{{"type":"stream_event","event":{e},"parent_tool_use_id":null}}"#);
        let block = |text: &str, sig: &str| format!(r#"{{"type":"thinking","thinking":"{text}","signature":"{sig}"}}"#);
        let frame = |id: &str, blocks: &[String], extra: &str| format!(r#"{{"type":"assistant","parent_tool_use_id":null,"message":{{"id":"{id}","role":"assistant","content":[{}]}}{extra}}}"#, blocks.join(","));
        let start = |i: u32| ev(&format!(r#"{{"type":"content_block_start","index":{i},"content_block":{{"type":"thinking","thinking":"","signature":""}}}}"#));
        let delta = |i: u32, text: &str| ev(&format!(r#"{{"type":"content_block_delta","index":{i},"delta":{{"type":"thinking_delta","thinking":"{text}"}}}}"#));
        let sig = |i: u32, sig: &str| ev(&format!(r#"{{"type":"content_block_delta","index":{i},"delta":{{"type":"signature_delta","signature":"{sig}"}}}}"#));
        let stop = |i: u32| ev(&format!(r#"{{"type":"content_block_stop","index":{i}}}"#));
        let lines = [
            ev(r#"{"type":"message_start","message":{"id":"m1"}}"#),
            start(0),
            delta(0, "A retry can race the first delivery."),
            sig(0, &think),
            stop(0),
            frame("m1", &[block("A retry can race the first delivery.", &think)], ""),
            start(1),
            delta(1, "Agreed, the rings felt cheap."),
            sig(1, &say),
            stop(1),
            frame("m1", &[block("Agreed, the rings felt cheap.", &say)], ""),
            // Whole frames: by the signature, and by Claude Code's list.
            frame("m2", &[block("Plan the tests.", &think), block("Now the tests.", &say)], ""),
            frame("m3", &[r#"{"type":"thinking","thinking":"Check the lock."}"#.into(), r#"{"type":"thinking","thinking":"The lock holds."}"#.into()], r#","narration_block_indexes":[1]"#),
            format!(r#"{{"type":"assistant","parent_tool_use_id":"task1","message":{{"id":"s1","content":[{}]}}}}"#, block("Looking for writers.", &say)),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut p = ClaudeStream::default();
        let events = collect(&mut p, &lines);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Subagent { inner, .. } if matches!(&**inner, AgentEvent::Text { text } if text == "Looking for writers."))));

        let mut s = lary_core::Session::new(AgentKind::ClaudeCode, None);
        s.push(lary_core::Message::user_text("make webhooks idempotent"));
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        for e in events.iter().filter(|e| !matches!(e, AgentEvent::Subagent { .. })) {
            rec.apply(&mut s, e);
        }
        let t = |k: &'static str, x: &str| (k, x.to_string());
        assert_eq!(
            shape(&s.messages.last().unwrap().parts),
            vec![
                t("thinking", "A retry can race the first delivery."),
                t("text", "Agreed, the rings felt cheap."),
                t("thinking", "Plan the tests."),
                t("text", "Now the tests."),
                t("thinking", "Check the lock."),
                t("text", "The lock holds."),
            ]
        );
    }

    #[test]
    fn parses_partial_stream_without_duplicates() {
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"s-1","model":"claude-opus-5-5","cwd":"D:\\p","tools":[]}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"Hello"},{"type":"tool_use","id":"toolu_1","name":"Edit","input":{"file_path":"src/a.rs","old_string":"a","new_string":"b\nc"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":[{"type":"text","text":"ok"}],"is_error":false}]},"tool_use_result":{"filePath":"src/a.rs","structuredPatch":[{"oldStart":1,"oldLines":1,"newStart":1,"newLines":2,"lines":["-a","+b","+c"]}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_9","message":{"id":"msg_side","content":[{"type":"text","text":"side"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Hello","session_id":"s-1","total_cost_usd":0.12,"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":3}}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        // The subagent line is wrapped, not mixed into the main transcript.
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Subagent { parent_tool_id, inner } if parent_tool_id == "toolu_9" && matches!(&**inner, AgentEvent::Text { text } if text == "side"))));
        let ev: Vec<AgentEvent> = ev.into_iter().filter(|e| !matches!(e, AgentEvent::Subagent { .. })).collect();
        assert!(matches!(&ev[0], AgentEvent::NativeSession { id, .. } if id == "s-1"));
        assert!(matches!(&ev[1], AgentEvent::Model { model } if model == "claude-opus-5-5"));
        assert!(matches!(&ev[2], AgentEvent::ReasoningDelta { text } if text == "hmm"));
        let texts: Vec<_> = ev.iter().filter(|e| matches!(e, AgentEvent::Text { .. } | AgentEvent::TextDelta { .. })).collect();
        assert_eq!(texts.len(), 2, "no duplicate full text after deltas");
        let start = ev.iter().find_map(|e| match e { AgentEvent::ToolStart { tool } => Some(tool), _ => None }).unwrap();
        assert_eq!(start.kind, ToolKind::Edit);
        assert_eq!((start.diffs[0].added, start.diffs[0].removed), (2, 1));
        let upd = ev.iter().find_map(|e| match e { AgentEvent::ToolUpdate { diffs, output, .. } => Some((diffs, output)), _ => None }).unwrap();
        assert_eq!(upd.1.as_deref(), Some("ok"));
        assert_eq!(upd.0[0].added, 2);
        assert!(matches!(ev.iter().find(|e| matches!(e, AgentEvent::Usage { .. })), Some(AgentEvent::Usage { usage }) if usage.cost_usd == Some(0.12) && usage.cache_read_tokens == 100));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })));
        assert!(p.done);
    }

    #[test]
    fn error_result_and_permission_denied() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"rm -rf x"}}]}}"#,
            r#"{"type":"system","subtype":"permission_denied","tool_name":"Bash","tool_use_id":"t1","message":"denied by policy"}"#,
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"s","errors":["Reached max turns"]}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { is_error: true, .. })));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Error { message } if message.contains("max turns"))));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, .. })));
    }

    #[test]
    fn subagent_traffic_and_agent_result_meta() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"agent_1","name":"Agent","input":{"description":"Audit","prompt":"look","subagent_type":"Explore"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":"agent_1","message":{"role":"user","content":"look"}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"agent_1","message":{"id":"s1","model":"claude-haiku-4-5","usage":{"input_tokens":200,"cache_read_input_tokens":1000},"content":[{"type":"thinking","thinking":"plan"},{"type":"tool_use","id":"t_read","name":"Read","input":{"file_path":"src/a.rs"}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"agent_1","message":{"id":"s1","model":"claude-haiku-4-5","usage":{"input_tokens":200,"cache_read_input_tokens":1000},"content":[{"type":"text","text":"Reading"}]}}"#,
            r#"{"type":"user","parent_tool_use_id":"agent_1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_read","content":"fn a()"}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"agent_1","message":{"id":"s2","content":[{"type":"text","text":"Found it"}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"agent_1","content":[{"type":"text","text":"Found it"}]}]},"tool_use_result":{"agentId":"a1","agentType":"Explore","status":"completed","totalDurationMs":5300,"totalTokens":900}}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        let side: Vec<&AgentEvent> = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Subagent { parent_tool_id, inner } if parent_tool_id == "agent_1" && !matches!(**inner, AgentEvent::Model { .. } | AgentEvent::Usage { .. }) => Some(&**inner),
                _ => None,
            })
            .collect();
        assert!(matches!(side[0], AgentEvent::Reasoning { text, .. } if text == "plan"));
        assert!(matches!(side[1], AgentEvent::ToolStart { tool } if tool.id == "t_read"));
        assert!(matches!(side[2], AgentEvent::Text { text } if text == "Reading"));
        assert!(matches!(side[3], AgentEvent::ToolUpdate { id, output: Some(o), .. } if id == "t_read" && o == "fn a()"));
        assert!(matches!(side[4], AgentEvent::Text { text } if text == "Found it"));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, duration_ms: Some(5300), agent_name: Some(n), .. } if id == "agent_1" && n == "Explore")));
        // The subagent's model and context, once each.
        let count = |want: fn(&AgentEvent) -> bool| ev.iter().filter(|e| matches!(e, AgentEvent::Subagent { inner, .. } if want(inner))).count();
        assert_eq!(count(|e| matches!(e, AgentEvent::Model { model } if model == "claude-haiku-4-5")), 1);
        assert_eq!(count(|e| matches!(e, AgentEvent::Usage { usage } if usage.context_tokens == Some(1200))), 1);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { id, status: Some(ToolStatus::Completed), .. } if id == "agent_1")));
    }

    /// One task stopped alone: by the id its result gave, else by the one
    /// running task that says the same; nothing sent when none does.
    #[test]
    fn stops_one_task() {
        let mut p = ClaudeLive::default();
        feed(&mut p, &[
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a7","task_type":"local_agent","description":"Audit the docs"},{"task_id":"b2","task_type":"local_bash","description":"npm run dev"}]}"#,
            r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","id":"bash1","name":"Bash","input":{"command":"npm run dev","run_in_background":true}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"bash1","content":"Command running in background with ID: b2"}]}}"#,
        ]);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = EventSink::new(tx);
        let sent = |p: &mut ClaudeLive| p.take_output().iter().map(|l| serde_json::from_str::<Value>(l).unwrap()["request"].clone()).collect::<Vec<_>>();
        p.command(TurnCommand::StopTask { tool_id: "bash1".into(), description: None }, &sink);
        assert_eq!(sent(&mut p), [json!({"subtype": "stop_task", "task_id": "b2"})]);
        p.command(TurnCommand::StopTask { tool_id: "agent1".into(), description: Some("Audit the docs".into()) }, &sink);
        assert_eq!(sent(&mut p), [json!({"subtype": "stop_task", "task_id": "a7"})]);
        p.command(TurnCommand::StopTask { tool_id: "agent2".into(), description: Some("Something else".into()) }, &sink);
        assert!(p.take_output().is_empty());
        assert!(matches!(rx.try_recv(), Ok(AgentEvent::Notice { .. })));
    }

    /// Real sequence (2.1.328): the reply is done and waits on one command;
    /// the user stops it. Claude only queues a note for the next message, so
    /// the turn ends there, not never. A command that ends by itself is still
    /// waited on for Claude's own report.
    #[test]
    fn a_stopped_last_task_ends_the_wait() {
        let mut p = ClaudeLive::default();
        feed(&mut p, &[
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bl3","task_type":"local_bash","description":"Long ping tree"}]}"#,
            r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","id":"bash1","name":"Bash","input":{"command":"ping","run_in_background":true}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"bash1","content":"Command running in background with ID: bl3"}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"started"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"result":"started","session_id":"s1","total_cost_usd":0.01}"#,
        ]);
        assert!(p.waiting && !p.finished());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        p.command(TurnCommand::StopTask { tool_id: "bash1".into(), description: None }, &EventSink::new(tx));
        let ev = feed(&mut p, &[
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"lary_1","response":{}}}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"bl3","tool_use_id":"bash1","status":"stopped"}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
        ]);
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })), "{ev:?}");
        assert!(p.finished());
        // Ended by itself: Claude reports back, so the turn waits for that.
        let mut q = ClaudeLive::default();
        feed(&mut q, &[
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b9"}]}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"session_id":"s1"}"#,
        ]);
        let ev = feed(&mut q, &[r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#]);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Done { .. })) && q.waiting, "{ev:?}");
    }

    /// The reply ends while a background subagent still works: the turn
    /// stays open, but the agent is no longer writing.
    #[test]
    fn end_of_reply_is_idle_not_done() {
        let lines = [
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m9"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Waiting on the audit."}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"}},"parent_tool_use_id":"agent_1"}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Idle)).count(), 1, "a subagent's end is not the agent's");
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Done { .. })));
        assert!(!p.done);
    }

    #[test]
    fn background_shell_lifecycle() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"bg1","name":"Bash","input":{"command":"npm run dev","run_in_background":true}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"bg1","content":"Command running in background with ID: b8b97ntfm. Output is being written to: /tmp/x.output"}]},"tool_use_result":{"stdout":"","stderr":"","backgroundTaskId":"b8b97ntfm","interrupted":false}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"tool_use","id":"bg2","name":"Bash","input":{"command":"cargo build","run_in_background":true}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"bg2","content":"Command running in background with ID: c2"}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":"<task-notification>\n<task-id>c2</task-id>\n<status>completed</status>\n<summary>Build finished</summary>\n</task-notification>"}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m3","content":[{"type":"tool_use","id":"stop1","name":"TaskStop","input":{"task_id":"b8b97ntfm"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"stop1","content":"stopped"}]}}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        let ups: Vec<(&str, ToolStatus)> = ev
            .iter()
            .filter_map(|e| match e { AgentEvent::ToolUpdate { id, status: Some(st), .. } => Some((id.as_str(), *st)), _ => None })
            .collect();
        assert_eq!(ups[0], ("bg1", ToolStatus::Running), "background launch stays running");
        assert_eq!(ups[1], ("bg2", ToolStatus::Running));
        assert!(ups.contains(&("bg2", ToolStatus::Completed)), "notification completes bg2");
        assert!(ups.contains(&("bg1", ToolStatus::Cancelled)), "TaskStop cancels bg1");
        assert!(matches!(ev.iter().find(|e| matches!(e, AgentEvent::ToolStart { tool } if tool.id == "bg1")), Some(AgentEvent::ToolStart { tool }) if tool.background));
    }

    #[test]
    fn notification_and_output_parsing() {
        let n = parse_task_notifications("x <task-notification><task-id>a</task-id><tool-use-id>toolu_1</tool-use-id><status>Failed</status><summary>boom</summary></task-notification> y");
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].tool_use_id.as_deref(), Some("toolu_1"));
        assert_eq!(n[0].status.as_deref(), Some("failed"));
        assert_eq!(background_task_id("Command running in background with ID: b8b97ntfm. Output"), Some("b8b97ntfm".into()));
        assert_eq!(output_status("<status>completed</status>\n<stdout>ok</stdout>"), Some(ToolStatus::Completed));
        assert_eq!(output_status("Status: running"), Some(ToolStatus::Running));
    }

    fn fixture(text: &str) -> Vec<AgentEvent> {
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        collect(&mut ClaudeStream::default(), &lines)
    }

    fn notices(ev: &[AgentEvent]) -> Vec<&str> {
        ev.iter().filter_map(|e| match e { AgentEvent::Notice { text } => Some(text.as_str()), _ => None }).collect()
    }

    fn final_status(ev: &[AgentEvent], id: &str) -> Option<ToolStatus> {
        ev.iter().rev().find_map(|e| match e { AgentEvent::ToolUpdate { id: i, status, .. } if i == id => *status, _ => None })
    }

    /// Shapes from Claude Code 2.1.332 (Haiku): a background subagent that
    /// finished is sent a message (SendMessage) and runs again. The new run
    /// keeps the task id with a new run id and is started by the SendMessage
    /// call, while the subagent's messages still name the Agent call.
    #[test]
    fn a_subagent_messaged_after_it_finished_runs_again() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"t_agent","name":"Agent","input":{"description":"Echo test","subagent_type":"general-purpose","run_in_background":true,"prompt":"Reply ALPHA"}}]}}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"ab9","task_type":"local_agent","description":"Echo test"}]}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"ab9","run_id":"run1","tool_use_id":"t_agent","description":"Echo test","is_backgrounded":true,"task_type":"local_agent"}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_agent","content":[{"type":"text","text":"Async agent launched successfully."}]}]},"tool_use_result":{"isAsync":true,"status":"async_launched","agentId":"ab9","description":"Echo test"}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"t_agent","message":{"id":"s1","content":[{"type":"text","text":"ALPHA"}]}}"#,
            r#"{"type":"system","subtype":"task_updated","task_id":"ab9","run_id":"run1","patch":{"status":"completed"}}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"ab9","run_id":"run1","tool_use_id":"t_agent","status":"completed","summary":"ALPHA"}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"tool_use","id":"t_msg","name":"SendMessage","input":{"to":"ab9","message":"Reply BETA"}}]}}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"ab9","task_type":"local_agent","description":"Echo test"}]}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"ab9","run_id":"run2","tool_use_id":"t_msg","description":"Echo test","is_backgrounded":true,"task_type":"local_agent"}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_msg","content":[{"type":"text","text":"{\"success\":true,\"message\":\"Resuming agent ab9\"}"}]}]},"tool_use_result":{"success":true,"resumedAgentId":"ab9"}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"t_agent","message":{"id":"s2","content":[{"type":"text","text":"BETA"}]}}"#,
            // A late report from the first run changes nothing now.
            r#"{"type":"system","subtype":"task_updated","task_id":"ab9","run_id":"run1","patch":{"status":"failed"}}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        assert_eq!(final_status(&ev, "t_agent"), Some(ToolStatus::Running), "the subagent runs again");
        assert_eq!(final_status(&ev, "t_msg"), Some(ToolStatus::Completed), "the message itself went through");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, task_id: Some(t), .. } if id == "t_agent" && t == "ab9")));
        let done = [
            r#"{"type":"system","subtype":"task_updated","task_id":"ab9","run_id":"run2","patch":{"status":"completed"}}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"ab9","run_id":"run2","tool_use_id":"t_msg","status":"completed","summary":"BETA"}"#,
        ];
        let ev2 = collect(&mut p, &done);
        assert_eq!(final_status(&ev2, "t_agent"), Some(ToolStatus::Completed), "its own row finishes, not the message's");
        assert_eq!(final_status(&ev2, "t_msg"), None);

        // Recorded: one row, both runs' replies in it, closed with the second.
        let mut s = lary_core::Session::new(AgentKind::ClaudeCode, None);
        s.push(lary_core::Message::user_text("echo"));
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        for e in ev.iter().chain(ev2.iter()) {
            rec.apply(&mut s, e);
        }
        let row = lary_core::lsf::find_task(&s.messages, "ab9").expect("the Agent call is the task's row");
        assert_eq!(row.id, "t_agent");
        assert_eq!(row.status, ToolStatus::Completed);
        assert_eq!(row.output.as_deref(), Some("BETA"));
        let said = row.subagent.iter().map(|m| m.text()).collect::<Vec<_>>().join(" ");
        assert!(said.find("ALPHA").zip(said.find("BETA")).is_some_and(|(a, b)| a < b), "both runs' replies, in order: {said}");
        assert_eq!(row.task_label().as_deref(), Some("Echo test"));
    }

    /// A subagent that ran to its end in the open (not in the background)
    /// is sent a message later: it runs again in its own row too.
    #[test]
    fn a_subagent_that_wasnt_in_the_background_runs_again_when_messaged() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"t_agent","name":"Agent","input":{"description":"Echo test","subagent_type":"general-purpose","prompt":"Reply ALPHA"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_agent","content":[{"type":"text","text":"ALPHA"}]}]},"tool_use_result":{"status":"completed","agentId":"ab9","agentType":"general-purpose","totalDurationMs":1200}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"tool_use","id":"t_msg","name":"SendMessage","input":{"to":"ab9","message":"Reply BETA"}}]}}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"ab9","run_id":"run2","tool_use_id":"t_msg","description":"Echo test","is_backgrounded":true,"task_type":"local_agent"}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_msg","content":[{"type":"text","text":"Resuming agent ab9"}]}]},"tool_use_result":{"success":true,"agentId":"ab9","status":"async_launched"}}"#,
        ];
        let ev = collect(&mut ClaudeStream::default(), &lines);
        assert_eq!(final_status(&ev, "t_agent"), Some(ToolStatus::Running), "its own row runs again");
        assert_eq!(final_status(&ev, "t_msg"), Some(ToolStatus::Completed), "the message is a finished step");
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, background: Some(true), .. } if id == "t_msg")), "not background work");
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, task_id: Some(_), .. } if id == "t_msg")), "the work isn't named by the message's call");
    }

    /// The same in a later run of the agent (a new turn, or Lary started
    /// again): the subagent's row is known from the chat's record, so the
    /// message runs it again there. Unknown, the message's call was taken
    /// for new background work and listed as a terminal named SendMessage.
    #[test]
    fn a_subagent_messaged_in_a_later_run_runs_again_in_its_own_row() {
        let mut s = lary_core::Session::new(AgentKind::ClaudeCode, None);
        s.push(lary_core::Message::user_text("first"));
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        rec.apply(&mut s, &AgentEvent::ToolStart { tool: claude_tool("t_agent".into(), "Agent", json!({"description": "Echo test"})) });
        rec.apply(&mut s, &AgentEvent::ToolMeta { id: "t_agent".into(), duration_ms: None, background: Some(true), agent_name: None, task_id: Some("ab9".into()) });
        rec.apply(&mut s, &AgentEvent::ToolUpdate { id: "t_agent".into(), status: Some(ToolStatus::Completed), output: Some("ALPHA".into()), diffs: vec![], is_error: false, title: None });
        rec.apply(&mut s, &AgentEvent::Done { ok: true, stop_reason: None });
        s.push(lary_core::Message::user_text("again"));
        let later = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"tool_use","id":"t_msg","name":"SendMessage","input":{"to":"ab9","message":"Reply BETA"}}]}}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"ab9","run_id":"run2","tool_use_id":"t_msg","description":"Echo test","is_backgrounded":true,"task_type":"local_agent"}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_msg","content":[{"type":"text","text":"{\"success\":true,\"message\":\"Resuming agent ab9\"}"}]}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"t_agent","message":{"id":"s2","content":[{"type":"text","text":"BETA"}]}}"#,
        ];
        // A run that knows the chat's record.
        let mut p = ClaudeStream::default();
        p.seed_tasks(&s.messages);
        let ev = collect(&mut p, &later);
        assert_eq!(final_status(&ev, "t_agent"), Some(ToolStatus::Running), "the subagent's own row runs again");
        assert_eq!(final_status(&ev, "t_msg"), Some(ToolStatus::Completed), "the message is a finished step");
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, background: Some(true), .. } if id == "t_msg")), "the message isn't background work");
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        for e in &ev {
            rec.apply(&mut s, e);
        }
        let row = lary_core::lsf::find_task(&s.messages, "ab9").expect("its row");
        assert_eq!((row.id.as_str(), row.is_active()), ("t_agent", true));
        let msg = lary_core::lsf::find_tool_deep_mut(&mut s.messages, "t_msg").unwrap();
        assert!(!msg.background && !msg.is_active() && msg.task_id.is_none(), "a plain step: {msg:?}");
        // A run that doesn't (the subagent isn't in the record): still no
        // background work made of the message.
        let ev = collect(&mut ClaudeStream::default(), &later);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::ToolMeta { id, background: Some(true), .. } if id == "t_msg")));
        assert_eq!(final_status(&ev, "t_msg"), Some(ToolStatus::Completed));
    }

    /// A subagent run again in a later turn is closed with that turn, even
    /// if its own report never comes.
    #[test]
    fn a_revived_row_from_an_earlier_turn_closes_with_the_turn() {
        let mut s = lary_core::Session::new(AgentKind::ClaudeCode, None);
        s.push(lary_core::Message::user_text("first"));
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        rec.apply(&mut s, &AgentEvent::ToolStart { tool: claude_tool("t_agent".into(), "Agent", json!({"description": "Echo test"})) });
        rec.apply(&mut s, &AgentEvent::ToolUpdate { id: "t_agent".into(), status: Some(ToolStatus::Completed), output: Some("ALPHA".into()), diffs: vec![], is_error: false, title: None });
        rec.apply(&mut s, &AgentEvent::Done { ok: true, stop_reason: None });
        let first = lary_core::lsf::find_tool_deep_mut(&mut s.messages, "t_agent").unwrap().duration_ms;
        assert!(first.is_some());
        s.push(lary_core::Message::user_text("again"));
        let mut rec = crate::engine::TurnRecorder::begin(&mut s, AgentKind::ClaudeCode, None, None);
        rec.apply(&mut s, &AgentEvent::ToolUpdate { id: "t_agent".into(), status: Some(ToolStatus::Running), output: None, diffs: vec![], is_error: false, title: None });
        let row = lary_core::lsf::find_tool_deep_mut(&mut s.messages, "t_agent").unwrap();
        assert!(row.is_active() && row.duration_ms.is_none(), "running again, its time going on");
        rec.apply(&mut s, &AgentEvent::Done { ok: false, stop_reason: None });
        let row = lary_core::lsf::find_tool_deep_mut(&mut s.messages, "t_agent").unwrap();
        assert_eq!(row.status, ToolStatus::Cancelled);
        assert!(row.duration_ms >= first);
    }

    /// Captured from Claude Code 2.1.310, `--permission-mode auto`, with
    /// `--include-partial-messages`: a Bash call and a file write run
    /// without prompting.
    #[test]
    fn fixture_auto_mode_runs_tools_headless() {
        let ev = fixture(include_str!("../../tests/fixtures/claude_auto_tools.jsonl"));
        // Each call starts as soon as the model begins it, then again with
        // its full input: one tool per id.
        let mut tools: Vec<&ToolCall> = ev.iter().filter_map(|e| match e { AgentEvent::ToolStart { tool } => Some(tool), _ => None }).collect();
        tools.dedup_by(|a, b| a.id == b.id);
        assert_eq!(tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Bash", "Write"]);
        for t in &tools {
            assert_eq!(final_status(&ev, &t.id), Some(ToolStatus::Completed), "{} completes", t.name);
        }
        let write_diffs = ev.iter().find_map(|e| match e { AgentEvent::ToolUpdate { id, diffs, .. } if *id == tools[1].id && !diffs.is_empty() => Some(diffs), _ => None }).expect("write diff");
        assert_eq!(write_diffs[0].path, "/tmp/w/created.txt");
        let streamed: String = ev.iter().filter_map(|e| match e { AgentEvent::TextDelta { text } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(streamed, "OK", "text streams token by token");
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::Text { .. } | AgentEvent::Error { .. })), "no duplicate full text, no errors");
        assert!(notices(&ev).is_empty(), "a rate-limit warning is not a notice: {:?}", notices(&ev));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::NativeSession { id, .. } if id == "sess-fixture")));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })));
    }

    /// Captured in the default (Manual) mode: the write is denied headlessly.
    #[test]
    fn fixture_permission_denial() {
        let ev = fixture(include_str!("../../tests/fixtures/claude_permission_denied.jsonl"));
        let write = ev.iter().find_map(|e| match e { AgentEvent::ToolStart { tool } => Some(tool), _ => None }).unwrap();
        assert_eq!(final_status(&ev, &write.id), Some(ToolStatus::Failed));
        assert_eq!(notices(&ev), ["Claude Code denied Write without asking: this run's permission mode doesn't allow it"]);
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: true, .. })), "the turn itself still succeeds");
    }

    /// Captured with an empty config dir and with an unknown `--model`:
    /// `is_error` results with subtype `success`, exit code 1.
    #[test]
    fn fixture_auth_and_model_errors() {
        for (text, want) in [
            (include_str!("../../tests/fixtures/claude_not_logged_in.jsonl"), "Not logged in"),
            (include_str!("../../tests/fixtures/claude_bad_model.jsonl"), "issue with the selected model"),
        ] {
            let mut p = ClaudeStream::default();
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let ev = collect(&mut p, &lines);
            let errors: Vec<&str> = ev.iter().filter_map(|e| match e { AgentEvent::Error { message } => Some(message.as_str()), _ => None }).collect();
            assert!(!errors.is_empty() && errors.iter().all(|m| m.contains(want)), "{errors:?}");
            assert!(p.failed && p.done);
            assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, .. })));
        }
    }

    /// Event shapes from the stream-json / Agent SDK reference that a short
    /// local run doesn't produce.
    #[test]
    fn documented_events() {
        let png = "iVBORw0KGgo=";
        let shot = format!(r#"{{"type":"user","parent_tool_use_id":null,"message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t_shot","content":[{{"type":"text","text":"captured"}},{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{png}"}}}}]}}]}}}}"#);
        let lines = [
            r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded"}"#,
            r#"{"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":900,"error_status":529,"error":"overloaded"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}},"parent_tool_use_id":null}"#,
            r#"{"type":"system","subtype":"model_refusal_fallback","original_model":"claude-fable-5","fallback_model":"claude-opus-5"}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"fallback","from":{"model":"claude-fable-5"},"to":{"model":"claude-opus-5"}},{"type":"tool_use","id":"t_task","name":"TaskCreate","input":{"subject":"Write tests"}},{"type":"tool_use","id":"t_find","name":"ToolSearch","input":{"query":"select:Monitor"}},{"type":"tool_use","id":"t_shot","name":"mcp__browser__screenshot","input":{}},{"type":"tool_use","id":"t_bg","name":"Bash","input":{"command":"npm test","run_in_background":true}},{"type":"tool_use","id":"t_agent","name":"Agent","input":{"description":"scan","prompt":"scan","run_in_background":true}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_find","content":[{"type":"tool_reference","tool_name":"Monitor"}]}]}}"#,
            &shot,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_bg","content":"Command running in background with ID: bx1"}]},"tool_use_result":{"backgroundTaskId":"bx1"}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t_agent","content":"Async agent launched"}]},"tool_use_result":{"status":"async_launched","agentId":"ag1","isAsync":true}}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"bx1","status":"failed","output_file":"/tmp/bx1","summary":"exit 1"}"#,
            r#"{"type":"system","subtype":"task_updated","task_id":"ag1","patch":{"status":"killed"}}"#,
            r#"{"type":"system","subtype":"hook_response","hook_id":"h","hook_name":"PostToolUse:Bash","hook_event":"PostToolUse","output":"","stdout":"","stderr":"lint failed\nmore","exit_code":2,"outcome":"error"}"#,
            r#"{"type":"system","subtype":"informational","content":"Backgrounding after the current tool finishes…","level":"warning"}"#,
            r#"{"type":"system","subtype":"thinking_tokens","estimated_tokens":10,"estimated_tokens_delta":10}"#,
            r#"{"type":"tool_progress","tool_use_id":"t_bg","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":30,"heartbeat":true}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m2"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[{"type":"fallback","from":{"model":"claude-opus-5"},"to":{"model":"claude-sonnet-5"}},{"type":"text","text":"partial answer"}]}}"#,
            r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"max_tokens"}},"parent_tool_use_id":null}"#,
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","utilization":0.82,"resetsAt":1793900000,"rateLimitType":"seven_day"}}"#,
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1793278800,"rateLimitType":"five_hour"}}"#,
            r#"{"type":"some_future_event","x":1}"#,
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"stop_reason":"max_tokens","errors":[],"usage":{"input_tokens":5,"output_tokens":40,"output_tokens_details":{"thinking_tokens":12}},"permission_denials":[]}"#,
        ];
        let mut p = ClaudeStream::default();
        let ev = collect(&mut p, &lines);
        let n = notices(&ev);
        assert_eq!(n[0], "Claude API is overloaded (529), retrying…", "one notice per retry streak");
        assert_eq!(n[1], "Safeguards flagged this message; retrying on claude-opus-5");
        assert_eq!(n[2], "PostToolUse hook failed: lint failed");
        assert_eq!(n[3], "Backgrounding after the current tool finishes…");
        assert_eq!(n[4], "Switched from claude-opus-5 to claude-sonnet-5", "an unannounced switch is noted");
        assert_eq!(n[5], "Response hit the output token limit");
        assert!(n[6].starts_with("Usage limit reached (5-hour limit) · resets "), "{}", n[6]);
        assert_eq!(n.len(), 7, "refusal switch and cut-off are not repeated: {n:?}");
        let start = |id: &str| ev.iter().find_map(|e| match e { AgentEvent::ToolStart { tool } if tool.id == id => Some(tool), _ => None }).unwrap();
        assert_eq!(start("t_task").kind, ToolKind::Other, "TaskCreate is not a file write");
        assert_eq!(start("t_find").kind, ToolKind::Other);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { id, output: Some(o), .. } if id == "t_find" && o == "Loaded Monitor")));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolImages { id, images } if id == "t_shot" && images.len() == 1)));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { id, output: Some(o), .. } if id == "t_shot" && o == "captured")), "no [image] placeholder");
        assert_eq!(final_status(&ev, "t_bg"), Some(ToolStatus::Failed), "system task_notification");
        assert_eq!(final_status(&ev, "t_agent"), Some(ToolStatus::Cancelled), "task_updated patch");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Usage { usage } if usage.reasoning_tokens == 12)));
        // Window usage for the plan-limit chip: a warning reports its share,
        // a rejection means the window is used up.
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::RateLimit { window, used_pct, .. } if window == "Weekly" && (*used_pct - 82.0).abs() < 0.01)));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::RateLimit { window, used_pct, resets_at: Some(1793278800) } if window == "5-hour" && *used_pct == 100.0)));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Error { message } if message == "Stopped at the turn limit (--max-turns)")));
        assert!(matches!(ev.last(), Some(AgentEvent::Done { ok: false, stop_reason: Some(r) }) if r == "error_max_turns"));
    }
}
