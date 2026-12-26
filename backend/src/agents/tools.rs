//! Tool calling for the HTTP chat path.
//!
//! CLI agents reach Kronn's primitives through the `kronn-internal` stdio
//! bridge. Agents that run over HTTP (Ollama, LiteLLM) have no such process,
//! so the orchestrator has to own the loop: declare the tools, read back the
//! model's calls, execute them, feed the results in, repeat.
//!
//! Encoding is deliberately **native** (`tools` / `tool_calls`) rather than a
//! textual convention. Describing tools in prose was tried and taught the
//! model to hallucinate calls it could not make; a declared tool is validated
//! by the API and reported through `finish_reason`, so the model is
//! constrained rather than asked politely.
//!
//! `ToolExecutor` is a trait because `runner.rs` must not depend on
//! `AppState`: the API layer supplies the implementation, tests supply a fake.

use serde_json::{json, Value};

use crate::models::TaskWorkerScope;

/// One call the model asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// Correlates the result back to the request. Ollama omits it, so the
    /// loop synthesises one; OpenAI requires it on the reply message.
    pub id: String,
    pub name: String,
    /// Parsed arguments. Providers disagree on whether this is a JSON object
    /// or a JSON-encoded string, so decoding normalises to an object.
    pub arguments: Value,
}

/// Result of executing one call, as fed back to the model.
#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub call: ToolCall,
    /// JSON payload the model sees. Errors are returned here rather than
    /// aborting the run: a model that gets "this failed and why" can recover
    /// or explain, whereas a killed turn just loses the conversation.
    pub content: Value,
    pub ok: bool,
}

/// Semantic role of one HTTP tool loop.
///
/// A native orchestration worker has a delivery lifecycle that a general
/// discussion/API agent does not: after a generous exploration window it must
/// either mutate + deliver or return control with an explicit blocker. Keep
/// that distinction typed instead of guessing from whichever tool names happen
/// to be installed in a catalogue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolRunMode {
    #[default]
    General,
    Worker,
    /// Repository audit producing an index and multiple finding documents.
    Audit,
}

/// Human-granted discussion budgets. Only call and round counters change; repeat,
/// response-digest, error-circuit and timeout guards remain enforced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CeilingAllowance {
    /// Extra calls for one tool, for this run only.
    pub extra_calls: std::collections::HashMap<String, usize>,
    /// Tools whose call counter is lifted for the rest of the discussion.
    pub unlimited_tools: std::collections::HashSet<String>,
    /// Extra tool rounds, for this run only.
    pub extra_rounds: usize,
    /// Whether a ceiling this run reaches may be put to a human. True only
    /// where one can answer: a discussion, not a workflow step or a worker.
    pub ask_on_ceiling: bool,
}

/// Executes Kronn primitives on behalf of an HTTP agent.
#[async_trait::async_trait]
pub trait ToolExecutor: Send + Sync {
    /// Schemas advertised to the model, in OpenAI `tools` shape (Ollama
    /// accepts the same shape on `/api/chat`).
    fn catalogue(&self) -> Vec<Value>;

    /// Tell the runner whether this is a bounded orchestration worker. The
    /// default keeps every existing executor and test fixture on the general
    /// anti-loop policy.
    fn run_mode(&self) -> ToolRunMode {
        ToolRunMode::General
    }

    /// Only the checked HEAD may be delivered in this worker turn.
    fn delivery_only(&self) -> bool {
        false
    }

    /// Durable machine scope attached by the principal to a deliberately tiny
    /// worker task. The runner consumes this authority boundary before the
    /// first provider request; model prose can never broaden it.
    fn worker_scope(&self) -> Option<TaskWorkerScope> {
        None
    }

    /// Read once, before the first provider request. The default keeps every
    /// existing executor and test fixture on the plain ceilings, with nobody
    /// to ask when one is reached.
    async fn ceiling_allowance(&self) -> CeilingAllowance {
        CeilingAllowance::default()
    }

    /// The agent and model this launch actually runs, stamped by the runner
    /// once it has resolved them; API access policies decide on it.
    fn bind_launch_identity(&self, _identity: crate::models::quick::AgentIdentity) {}

    /// Run one call. Implementations must not panic: a tool failure is
    /// reported through `ToolOutcome`, never by unwinding into the stream.
    async fn execute(&self, call: &ToolCall) -> ToolOutcome;
}

/// Hard ceiling on tool round-trips per run.
///
/// A model that keeps calling tools without converging would otherwise bill
/// tokens forever (and, on a local model, pin the GPU).
///
/// Eight was generous for the API-calling agent this was written for — "list,
/// then call, then maybe retry once". It is not enough since KT-338 gave HTTP
/// agents the workspace: exploring a repo spends two or three rounds finding
/// files before reading the first one, so a triage that was genuinely working
/// (two searches, then five reads) died with its report unwritten.
///
/// The real limit on a run is the operator's configured execution duration:
/// it is the one the user sets, sees, and can raise. This stays as the
/// anti-runaway backstop underneath it — high enough that honest work finishes,
/// low enough that a model looping on a fast endpoint still terminates.
///
/// 150, raised from 50: fifty is a budget for a question, not for an analysis.
/// Asked to detail one pull request against the issues it closes — fifteen
/// commits, fifty issues, seven hundred files — an agent spends the whole
/// allowance enumerating and answers with what it happened to reach. The
/// duration the operator configures remains the real limit; this is the
/// backstop under it, and the guards that catch an actual loop are unchanged:
/// identical repeats after one replay, same-answer digests, the three-error
/// circuit, and the per-tool budgets above.
pub const MAX_TOOL_ITERATIONS: usize = 150;

/// A piece of a tool call as it appears on the wire.
///
/// Ollama emits a whole call in one go; the OpenAI streaming format may split
/// one call across frames (name first, then argument text in slices). Both
/// decode to fragments so the transport can merge them the same way.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallFragment {
    pub index: usize,
    pub id: Option<String>,
    pub name: Option<String>,
    /// Raw argument text. Kept unparsed because a slice of a JSON object is
    /// not valid JSON on its own — parsing happens once, after merging.
    pub arguments_delta: String,
    /// The arguments arrived as a whole object: a finished call (Ollama), never
    /// a slice to merge with another fragment of the same index.
    pub complete: bool,
}

/// Decode a provider's `tool_calls` array into fragments.
pub(crate) fn parse_tool_calls(raw: &Value) -> Vec<ToolCallFragment> {
    let Some(items) = raw.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let f = &item["function"];
            ToolCallFragment {
                index: item["index"].as_u64().map(|n| n as usize).unwrap_or(i),
                id: item["id"].as_str().map(str::to_string),
                name: f["name"].as_str().map(str::to_string),
                arguments_delta: match &f["arguments"] {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    // Ollama sends a real object; re-encode so merging is
                    // uniform and the final parse sees valid JSON.
                    other => other.to_string(),
                },
                complete: f["arguments"].is_object(),
            }
        })
        .collect()
}

/// Merges fragments across frames into finished calls.
#[derive(Debug, Default)]
pub struct ToolCallAccumulator {
    /// Keyed by wire index so out-of-order frames still land correctly.
    parts: std::collections::BTreeMap<usize, (Option<String>, Option<String>, String)>,
    /// Finished calls seen so far, each given its own slot after the streamed ones.
    complete_calls: usize,
}

/// Slots for finished calls start here, clear of any wire index.
const COMPLETE_CALL_SLOT: usize = usize::MAX / 2;

impl ToolCallAccumulator {
    pub fn push(&mut self, fragments: Vec<ToolCallFragment>) {
        for f in fragments {
            // Ollama sends each parallel call whole, in its own frame, and puts
            // no index where the OpenAI stream does: two such calls both read
            // index 0, merged into `{..}{..}`, and degraded to `{}`.
            let key = if f.complete {
                self.complete_calls += 1;
                COMPLETE_CALL_SLOT + self.complete_calls
            } else {
                f.index
            };
            let slot = self.parts.entry(key).or_default();
            if f.id.is_some() {
                slot.0 = f.id;
            }
            if f.name.is_some() {
                slot.1 = f.name;
            }
            slot.2.push_str(&f.arguments_delta);
        }
    }

    /// Finished calls. Fragments that never carried a name are dropped —
    /// there is nothing executable in them.
    pub fn finish(self) -> Vec<ToolCall> {
        self.parts
            .into_iter()
            .filter_map(|(index, (id, name, args))| {
                let name = name?;
                let trimmed = args.trim();
                // Unparseable or absent arguments degrade to an empty object
                // rather than dropping the call: the tool can then answer with
                // a validation error instead of leaving the model waiting.
                let arguments = if trimmed.is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(trimmed).unwrap_or_else(|_| json!({}))
                };
                Some(ToolCall {
                    id: id.unwrap_or_else(|| {
                        format!(
                            "call_{}",
                            index.checked_sub(COMPLETE_CALL_SLOT + 1).unwrap_or(index)
                        )
                    }),
                    name,
                    arguments,
                })
            })
            .collect()
    }
}

/// Render the assistant turn that requested the calls, so the next request
/// carries the history the provider expects.
///
/// `string_arguments` is not cosmetic: OpenAI requires `arguments` to be a
/// JSON-encoded **string**, while Ollama requires a real **object** and
/// rejects the string form outright ("Value looks like object, but can't find
/// closing '}' symbol", HTTP 400 — observed against qwen3:4b). Sending the
/// wrong one breaks the loop on the second turn, after the tool has already
/// run.
pub fn assistant_tool_call_message(calls: &[ToolCall], string_arguments: bool) -> Value {
    json!({
        "role": "assistant",
        "content": "",
        "tool_calls": calls.iter().map(|c| {
            let arguments = if string_arguments {
                Value::String(c.arguments.to_string())
            } else {
                c.arguments.clone()
            };
            json!({
                "id": c.id,
                "type": "function",
                "function": { "name": c.name, "arguments": arguments },
            })
        }).collect::<Vec<_>>(),
    })
}

/// Render one tool result. `tool_call_id` is what OpenAI correlates on;
/// `name` is what Ollama reads, so both are always present.
pub fn tool_result_message(outcome: &ToolOutcome) -> Value {
    json!({
        "role": "tool",
        "tool_call_id": outcome.call.id,
        "name": outcome.call.name,
        "content": bounded_tool_content(outcome.content.to_string()),
    })
}

/// The most one tool answer may add to the history the model resends every
/// turn. Above `read_file`'s own 256 KiB cap plus JSON escaping, so it only
/// stops a tool that has no bound of its own.
pub const MAX_TOOL_RESULT_BYTES: usize = 320 * 1024;

fn bounded_tool_content(content: String) -> String {
    if content.len() <= MAX_TOOL_RESULT_BYTES {
        return content;
    }
    let mut end = MAX_TOOL_RESULT_BYTES;
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[Kronn: this tool answer was cut at {} of {} bytes. Ask for less: a narrower path, pattern or range.]",
        &content[..end],
        end,
        content.len()
    )
}

/// Human-readable trace persisted alongside the reply, in the shape the UI
/// already parses for CLI agents (`frontend/src/lib/kronnToolParser.ts`), so
/// HTTP-agent calls render like every other agent's.
/// How much of a workspace tool's arguments to show. Enough for a path or a
/// glob, short enough that one line stays one line.
const TRACE_ARGS_MAX: usize = 120;
// Executor errors for workspace tools are generated by Kronn and are useful
// after a failed local-worker stream. Keep them single-line and bounded: the
// full tool result remains in the live model conversation, while this trace is
// persisted in discussion/workflow diagnostics.
const TRACE_ERROR_MAX: usize = 180;

// A commit error may quote paths, the message or arbitrary hook output. Keep
// only a stable reason for the UI, never the text or a model-supplied value.
fn commit_failure_reason(error: &str) -> Option<String> {
    if let Some(code) = error
        .strip_prefix("git commit failed with exit code ")
        .and_then(|code| code.parse::<u8>().ok())
    {
        return Some(format!("commit_exit_{code}"));
    }
    let reason = match error {
        e if e.starts_with("HookRefused (") => "commit_hook",
        e if e.starts_with("refused: `")
            && e.contains(" is neither a regular file nor a tracked file that was deleted.") =>
        {
            "commit_missing"
        }
        e if e.starts_with("refused: nothing to commit in ") => "commit_unchanged",
        e if e.starts_with("refused: one commit is one repository;")
            || e.starts_with("refused: `files` and `path`") =>
        {
            "commit_repositories"
        }
        e if e.starts_with("refused: a ") && e.contains(" is in progress ") => "commit_busy",
        "No files could be staged" => "commit_stage",
        "missing required field `message`"
        | "refused: commit message cannot be empty"
        | "refused: commit message cannot exceed 500 characters" => "commit_message",
        e if e.starts_with("git_commit is available only")
            || e.starts_with("git_commit requires a typed") =>
        {
            "commit_access"
        }
        e if e.starts_with("refused: `path`")
            || e.starts_with("refused: use the repository root")
            || (e.starts_with("refused: `")
                && e.contains(" is outside this discussion's workspace")) =>
        {
            "commit_root"
        }
        "missing array field `files`" | "every `files` entry must be a string" => "commit_files",
        e if e.starts_with("refused: `files`")
            || e.starts_with("refused: at most 100 ")
            || e.starts_with("refused: commit paths")
            || (e.starts_with("refused: `")
                && e.ends_with(" is a folder; name each file to commit")) =>
        {
            "commit_files"
        }
        e if e.starts_with("git commit failed:")
            || e == "git commit was stopped by a signal"
            || e.starts_with("Failed to run git commit:") =>
        {
            "commit_git_failed"
        }
        _ => return None,
    };
    Some(reason.to_owned())
}

fn trace_status(outcome: &ToolOutcome, safe: bool) -> String {
    if outcome.ok {
        return "ok".into();
    }
    // These flags originate in the runner. Its free-form note may include
    // arguments, so only retain the flag, including for non-workspace tools.
    for flag in [
        "tool_circuit_open",
        "repeated_call_refused",
        "round_ceiling_reached",
        "budget_exhausted",
    ] {
        if outcome.content.get(flag).and_then(Value::as_bool) == Some(true) {
            return format!("error: {flag}");
        }
    }
    if outcome.call.name == "git_commit" {
        if let Some(reason) = outcome
            .content
            .get("error")
            .and_then(Value::as_str)
            .and_then(commit_failure_reason)
        {
            return format!("error: {reason}");
        }
    }
    if !safe {
        return "error".into();
    }
    let Some(error) = outcome.content.get("error").and_then(Value::as_str) else {
        return "error".into();
    };
    let mut error = error.split_whitespace().collect::<Vec<_>>().join(" ");
    if error.chars().count() > TRACE_ERROR_MAX {
        error = error.chars().take(TRACE_ERROR_MAX).collect::<String>() + "…";
    }
    if error.is_empty() {
        "error".into()
    } else {
        format!("error: {error}")
    }
}

pub(crate) fn trace_line(outcome: &ToolOutcome) -> String {
    // Arguments are shown ONLY for the workspace tools, whose inputs are paths
    // and globs in the user's own repo. Everything else — `api_call` above all —
    // can carry arbitrary bodies and query values, and these lines land in
    // workflow history and discussion diagnostics, so those stay name-only.
    //
    // Without this, eight rounds of `find_files() → ok` say nothing about WHAT
    // was searched, which is the one thing needed to see why a model kept
    // looking instead of answering.
    // Everything else — an API call above all — is summarised by its ROUTE only.
    // Which plugin and which endpoint is what identifies a call; `query` and
    // `body` are the parts that can carry values worth protecting, so they never
    // appear. Without this, forty-seven `api_call() → ok` lines in a row say
    // nothing about whether the model was making progress or looping.
    let safe = matches!(
        outcome.call.name.as_str(),
        "read_file"
            | "write_file"
            | "edit_file"
            | "edit_lines"
            | "insert_after_line"
            | "list_files"
            | "find_files"
            | "search_text"
            | "git_status"
            | "git_diff"
            | "git_log"
    );
    let status = trace_status(outcome, safe);
    if !safe {
        if outcome.call.name != "api_call" {
            return format!("[kronn-internal: {}() → {}]", outcome.call.name, status);
        }
        let route = ["api_plugin_slug", "endpoint_path", "method"]
            .iter()
            .filter_map(|key| {
                outcome
                    .call
                    .arguments
                    .get(*key)
                    .and_then(|value| value.as_str())
                    .map(|value| format!("{key}={value}"))
            })
            .collect::<Vec<_>>()
            .join(" ");
        if route.is_empty() {
            return format!("[kronn-internal: {}() → {}]", outcome.call.name, status);
        }
        return format!(
            "[kronn-internal: {}({route}) → {}]",
            outcome.call.name, status
        );
    }
    let mut args = outcome.call.arguments.to_string();
    if args == "{}" || args == "null" {
        return format!("[kronn-internal: {}() → {}]", outcome.call.name, status);
    }
    if args.chars().count() > TRACE_ARGS_MAX {
        args = args.chars().take(TRACE_ARGS_MAX).collect::<String>() + "…";
    }
    format!(
        "[kronn-internal: {}({}) → {}]",
        outcome.call.name, args, status
    )
}

/// Per process. Only the discussion reads these redacted requests. Never
/// put them in stderr: workflow diagnostics share that capture. The index
/// is assigned under the same lock as the append, even for refused calls
/// with identical summaries and no execution receipt or unique provider id.
#[derive(Clone, Default)]
pub struct HttpToolInputs {
    commits: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<usize, String>>>,
}

impl HttpToolInputs {
    pub fn push(&self, lines: &mut Vec<String>, outcome: &ToolOutcome) {
        if outcome.call.name == "git_commit" {
            let args = &outcome.call.arguments;
            let mut input = json!({});
            for key in ["path", "message"] {
                if let Some(text) = args[key].as_str() {
                    input[key] = Value::String(crate::agents::tool_trace::safe_excerpt(text, 512));
                }
            }
            if let Some(files) = args["files"].as_array() {
                let mut names = Vec::new();
                let mut size = 0;
                for file in files.iter().take(100) {
                    let Some(name) = file.as_str() else { break };
                    let name = crate::agents::tool_trace::safe_excerpt(name, 512);
                    size += name.len();
                    if size > 4096 {
                        break;
                    }
                    names.push(name);
                }
                if names.len() < files.len() {
                    names.push("…".to_string());
                }
                input["files"] = json!(names);
            }
            if input != json!({}) {
                if let Ok(mut map) = self.commits.lock() {
                    // Do not let a commit message impersonate the result delimiter.
                    map.insert(lines.len(), input.to_string().replace(") → ", "\\u0029 → "));
                }
            }
        }
        lines.push(trace_line(outcome));
    }

    pub fn discussion_line(&self, index: usize, line: &str) -> String {
        if let Some(result) = line.strip_prefix("[kronn-internal: git_commit() → ") {
            if let Ok(map) = self.commits.lock() {
                if let Some(input) = map.get(&index) {
                    return format!("[kronn-internal: git_commit({input}) → {result}");
                }
            }
        }
        line.to_owned()
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn collect(frames: &[Value]) -> Vec<ToolCall> {
        let mut acc = ToolCallAccumulator::default();
        for f in frames {
            acc.push(parse_tool_calls(f));
        }
        acc.finish()
    }

    #[test]
    fn ollama_parallel_calls_in_separate_frames_keep_their_arguments() {
        // Frames as Ollama 0.34 streams them (recorded raw): one finished call
        // per frame, the index inside `function`, none on the item.
        let frame = |id: &str, path: &str| json!([{ "id": id, "function": { "index": 0, "name": "read_file", "arguments": { "path": path } } }]);
        let calls = collect(&[
            frame("call_a", "docs/AGENTS.md"),
            frame("call_b", "docs/glossary.md"),
        ]);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].arguments, json!({ "path": "docs/AGENTS.md" }));
        assert_eq!(calls[1].id, "call_b");
        assert_eq!(calls[1].arguments, json!({ "path": "docs/glossary.md" }));
    }

    #[test]
    fn decodes_a_whole_ollama_call_from_one_frame() {
        // Ollama sends `arguments` as a real object, in a single message.
        let calls = collect(&[json!([{ "function": { "name": "mcp_list", "arguments": {} } }])]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "mcp_list");
        assert_eq!(calls[0].arguments, json!({}));
        assert_eq!(calls[0].id, "call_0", "missing ids are synthesised");
    }

    #[test]
    fn decodes_a_whole_litellm_call_from_one_frame() {
        // Recorded from the live proxy: id, name and arguments all together.
        let calls = collect(&[json!([{
            "id": "call_mw5jzdnr", "type": "function", "index": 0,
            "function": { "arguments": "{}", "name": "mcp_list" },
        }])]);
        assert_eq!(calls[0].id, "call_mw5jzdnr");
        assert_eq!(calls[0].name, "mcp_list");
    }

    #[test]
    fn merges_openai_style_fragments_across_frames() {
        // A true OpenAI upstream splits one call: name first, then argument
        // text in slices. Parsing any slice alone would fail.
        let calls = collect(&[
            json!([{ "index": 0, "id": "call_a", "function": { "name": "api_call", "arguments": "" } }]),
            json!([{ "index": 0, "function": { "arguments": "{\"endpoint_" } }]),
            json!([{ "index": 0, "function": { "arguments": "path\":\"/v1/sites\"}" } }]),
        ]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].arguments["endpoint_path"], "/v1/sites");
    }

    #[test]
    fn keeps_parallel_calls_separate_by_index() {
        let calls = collect(&[json!([
            { "index": 0, "function": { "name": "qa_list", "arguments": "{}" } },
            { "index": 1, "function": { "name": "mcp_list", "arguments": "{}" } },
        ])]);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "qa_list");
        assert_eq!(calls[1].name, "mcp_list");
    }

    #[test]
    fn malformed_arguments_degrade_to_empty_rather_than_dropping_the_call() {
        // Losing the call entirely would leave the model waiting forever; an
        // empty object lets the tool reply with a validation error instead.
        let calls =
            collect(&[json!([{ "function": { "name": "qa_run", "arguments": "{not json" } }])]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].arguments, json!({}));
    }

    #[test]
    fn fragments_that_never_name_a_tool_are_dropped() {
        let calls = collect(&[json!([
            { "index": 0, "function": { "arguments": "{}" } },
            { "index": 1, "function": { "name": "ok", "arguments": "{}" } },
        ])]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "ok");
    }

    #[test]
    fn non_array_input_yields_nothing() {
        assert!(parse_tool_calls(&Value::Null).is_empty());
        assert!(parse_tool_calls(&json!({"function": {"name": "x"}})).is_empty());
        assert!(ToolCallAccumulator::default().finish().is_empty());
    }

    #[test]
    fn round_trip_messages_carry_ids_both_providers_need() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "mcp_list".into(),
            arguments: json!({}),
        };
        let asst = assistant_tool_call_message(std::slice::from_ref(&call), true);
        assert_eq!(asst["tool_calls"][0]["id"], "call_1");
        // OpenAI requires arguments as a string, even when empty.
        assert!(asst["tool_calls"][0]["function"]["arguments"].is_string());
        // Ollama requires the object form and 400s on the string one.
        let ollama = assistant_tool_call_message(std::slice::from_ref(&call), false);
        assert!(
            ollama["tool_calls"][0]["function"]["arguments"].is_object(),
            "Ollama rejects string arguments — see the doc comment"
        );

        let outcome = ToolOutcome {
            call,
            content: json!({"servers": []}),
            ok: true,
        };
        let msg = tool_result_message(&outcome);
        assert_eq!(msg["role"], "tool");
        assert_eq!(msg["tool_call_id"], "call_1");
        assert_eq!(msg["name"], "mcp_list", "Ollama correlates on name");
    }

    #[test]
    fn no_tool_answer_can_flood_the_history() {
        // KT-959 — one unbounded answer was resent on every later turn.
        let small = "x".repeat(10);
        assert_eq!(bounded_tool_content(small.clone()), small);

        let huge = "é".repeat(MAX_TOOL_RESULT_BYTES);
        let bounded = bounded_tool_content(huge.clone());
        assert!(bounded.len() < huge.len());
        assert!(bounded.len() <= MAX_TOOL_RESULT_BYTES + 200);
        assert!(
            bounded.contains("was cut at"),
            "the cut is said, never silent"
        );
        assert!(bounded.contains(&huge.len().to_string()));
    }

    #[test]
    fn trace_matches_the_format_the_ui_already_parses() {
        let outcome = ToolOutcome {
            call: ToolCall {
                id: "c".into(),
                name: "qa_list".into(),
                arguments: json!({}),
            },
            content: json!([]),
            ok: true,
        };
        assert_eq!(trace_line(&outcome), "[kronn-internal: qa_list() → ok]");

        let failed = ToolOutcome {
            call: ToolCall {
                id: "c".into(),
                name: "api_call".into(),
                arguments: json!({"endpoint_path": "/x", "token": "secret"}),
            },
            content: json!({"error": "boom"}),
            ok: false,
        };
        assert!(trace_line(&failed).ends_with("→ error]"));
        // The ROUTE is shown: which endpoint was called is what identifies a
        // call, and forty-seven bare `api_call() → ok` lines told nobody whether
        // the model was progressing or looping. A path is not a secret.
        assert!(trace_line(&failed).contains("endpoint_path=/x"));
        // Values still never appear — that is the part worth protecting, and it
        // is why only a fixed set of routing keys is read.
        assert!(!trace_line(&failed).contains("secret"));
        assert!(!trace_line(&failed).contains("token"));
        assert!(!trace_line(&failed).contains("boom"));
    }

    #[test]
    fn trace_keeps_bounded_single_line_workspace_edit_failures() {
        let outcome = ToolOutcome {
            call: ToolCall {
                id: "edit-1".into(),
                name: "edit_lines".into(),
                arguments: json!({
                    "path": "backend/src/example.rs",
                    "start_line": "735",
                    "end_line": "736",
                    "new_string": "replacement",
                    "expected_sha256": "abc123"
                }),
            },
            content: json!({
                "error": format!("stale receipt:\nexpected abc123, {}", "x".repeat(240))
            }),
            ok: false,
        };

        let trace = trace_line(&outcome);
        assert!(trace.starts_with("[kronn-internal: edit_lines("));
        assert!(trace.contains("backend/src/example.rs"));
        assert!(trace.contains("→ error: stale receipt: expected abc123,"));
        assert!(trace.ends_with("…]"));
        assert!(!trace.contains('\n'));
        assert!(!trace.contains(&"x".repeat(181)));
    }

    #[test]
    fn trace_explains_failed_commits_and_loop_refusals_without_payloads() {
        let cases = [
            (
                json!({"error":"refused: nothing to commit in /private; no change in `secret`"}),
                "commit_unchanged",
            ),
            (
                json!({"error":"refused: one commit is one repository; secret"}),
                "commit_repositories",
            ),
            (
                json!({"error":"git commit failed with exit code 1"}),
                "commit_exit_1",
            ),
            (
                json!({"error":"git commit failed: secret hook output"}),
                "commit_git_failed",
            ),
            (
                json!({"error":"missing required field `message`"}),
                "commit_message",
            ),
            (
                json!({"tool_circuit_open":true,"note":"secret"}),
                "tool_circuit_open",
            ),
            (
                json!({"repeated_call_refused":true,"note":"secret"}),
                "repeated_call_refused",
            ),
        ];
        for (content, reason) in cases {
            let outcome = ToolOutcome {
                call: ToolCall {
                    id: "c".into(),
                    name: "git_commit".into(),
                    arguments: json!({"files":["secret"],"message":"secret","endpoint_path":"secret"}),
                },
                content,
                ok: false,
            };
            assert_eq!(
                trace_line(&outcome),
                format!("[kronn-internal: git_commit() → error: {reason}]")
            );
        }
    }

    #[test]
    fn trace_keeps_commit_refusals_separate_from_private_hook_output() {
        for (error, expected) in [
            ("HookRefused (pre-commit): secret", "error: commit_hook"),
            ("refused: `secret` in repo is neither a regular file nor a tracked file that was deleted. For another repository, pass the absolute path in `files`.", "error: commit_missing"),
            ("git commit failed with exit code 1 secret", "error"),
            ("secret", "error"),
        ] {
            let outcome = ToolOutcome {
                call: ToolCall {
                    id: "c".into(),
                    name: "git_commit".into(),
                    arguments: json!({}),
                },
                content: json!({"error":error}),
                ok: false,
            };
            assert_eq!(trace_line(&outcome), format!("[kronn-internal: git_commit() → {expected}]"));
        }
    }

    #[test]
    fn commit_request_is_bound_to_its_room_row_and_absent_from_diagnostics() {
        let inputs = HttpToolInputs::default();
        let mut lines = vec!["other event".to_owned()];
        for project in ["api", "sdk"] {
            inputs.push(&mut lines, &ToolOutcome {
                call: ToolCall {
                    id: "reused-id".into(),
                    name: "git_commit".into(),
                    arguments: json!({"path":format!("/repo/{project}"),"files":["src/a (copy).rs"],"message":"fix ) → docs password=fixture-private-value","extra":"never copied"}),
                },
                content: json!({"tool_circuit_open":true,"note":"private result"}),
                ok: false,
            });
        }
        assert_eq!(lines[1], lines[2]);
        assert!(!lines.join("").contains("/repo"));
        assert!(!lines.join("").contains("docs"));
        for (index, project) in [(1, "api"), (2, "sdk")] {
            let row = inputs.discussion_line(index, &lines[index]);
            assert!(row.contains(&format!("/repo/{project}")), "{row}");
            assert!(row.contains("src/a (copy).rs"));
            assert!(row.contains("fix ") && row.contains("docs"));
            assert!(row.ends_with(") → error: tool_circuit_open]"));
            assert_eq!(row.matches(") → ").count(), 1);
            assert!(!row.contains("private") && !row.contains("never copied"));
        }
        assert_eq!(inputs.discussion_line(1, "other event"), "other event");
        assert_eq!(inputs.discussion_line(3, &lines[1]), lines[1]);
    }

    #[test]
    fn trace_does_not_persist_commit_message_or_file_arguments() {
        let outcome = ToolOutcome {
            call: ToolCall {
                id: "commit-1".into(),
                name: "git_commit".into(),
                arguments: json!({
                    "files": ["private/customer-name.txt"],
                    "message": "fix customer-name incident"
                }),
            },
            content: json!({"hash": "abc123"}),
            ok: true,
        };
        let trace = trace_line(&outcome);
        assert_eq!(trace, "[kronn-internal: git_commit() → ok]");
        assert!(!trace.contains("customer-name"));
    }
}
