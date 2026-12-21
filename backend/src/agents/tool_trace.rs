//! Bounded, redacted metadata for native tool calls. Tool output is never copied:
//! the only things read out of it are the URLs a documentation tool (Context7)
//! names, which a run's `url:` citations are held against (KT-1308), and the
//! start of a failed plugin call's answer, its diagnostic (KT-1975).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::core::run_provenance::{input_urls, opens_url, result_text, returns_urls, urls_in};

pub const MARKER: &str = "[acp-tool-trace] ";
const MAX_INPUT_CHARS: usize = 2000;
/// URLs kept per call, the longest one kept, and the bytes they take together:
/// bounds, not cuts (a URL cut short would name another page). A documentation
/// result names a few dozen pages; the byte bound keeps a runaway one cheap.
const MAX_URLS: usize = 256;
const MAX_URL_CHARS: usize = 1000;
const MAX_URL_BYTES: usize = 24 * 1024;
/// The start of a failed plugin call's answer the turn shows (KT-1975).
const MAX_ERROR_CHARS: usize = 600;
/// KT-1975 — the fix `@playwright/mcp` names when its browser is missing. It
/// names the unpinned package, whose browser build may not be the one the
/// failing server drives.
const PLAYWRIGHT_UNPINNED_INSTALL: &str = "npx @playwright/mcp install-browser";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTraceUpdate {
    pub id: String,
    pub name: Option<String>,
    pub input: Option<String>,
    pub status: Option<String>,
    /// Elapsed time between observed running and terminal events of this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The pages the call opened or, for a documentation tool, returned, read
    /// from the whole input or result before the bounded excerpt cuts it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    /// The call's result reached Kronn (its content is never kept). A result
    /// seen with no URL in it is a lookup that named no page, not a blind spot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub result_seen: bool,
    /// KT-1975 — what a failed plugin (MCP) call answered, redacted and
    /// bounded: the server's own diagnostic, shown in the turn. Nothing else
    /// of a result is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One clock per run. A repeated snapshot cannot restart a call, and a
/// terminal event alone gives no evidence about when the tool started.
#[derive(Default)]
pub struct ToolCallTimer {
    started: BTreeMap<String, u64>,
}

impl ToolCallTimer {
    pub fn marker(&mut self, mut trace: ToolTraceUpdate, elapsed_ms: u64) -> String {
        if !trace.id.is_empty() {
            match trace.status.as_deref() {
                Some("in_progress") => {
                    self.started.entry(trace.id.clone()).or_insert(elapsed_ms);
                }
                Some("completed" | "failed" | "cancelled") => {
                    trace.duration_ms = self
                        .started
                        .remove(&trace.id)
                        .and_then(|start| elapsed_ms.checked_sub(start));
                }
                _ => {}
            }
        }
        trace.marker()
    }
}

fn bounded_urls(urls: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut bytes = 0usize;
    urls.into_iter()
        .filter(|url| url.chars().count() <= MAX_URL_CHARS)
        // The canonical safe form, which is idempotent: a further assignment
        // redaction would swallow the rest of a masked query (`sig=***&page=2`).
        .map(|url| crate::core::run_provenance::normalize_url(&url))
        .filter(|url| seen.insert(url.clone()))
        .take(MAX_URLS)
        .take_while(|url| {
            bytes += url.len();
            bytes <= MAX_URL_BYTES
        })
        .collect()
}

pub fn safe_excerpt(raw: &str, max_chars: usize) -> String {
    // Redact before truncating: otherwise a cut can hide the suffix that
    // identifies a credential, leaving its beginning in the transcript.
    let safe = crate::core::redact::redact_for_audit_artifact(raw).0;
    let mut text: String = safe.chars().take(max_chars).collect();
    if safe.chars().nth(max_chars).is_some() {
        text.push('…');
    }
    text.replace(['\n', '\r'], " ")
}

fn input_excerpt(value: &Value) -> String {
    fn mask(value: &Value, depth: usize) -> Value {
        if depth > 32 {
            return Value::String("[nested input omitted]".into());
        }
        match value {
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| {
                        let normalized = key.to_ascii_lowercase().replace(['_', '-'], "");
                        let sensitive = [
                            "password",
                            "secret",
                            "token",
                            "apikey",
                            "authorization",
                            "cookie",
                            "privatekey",
                            "credential",
                        ]
                        .iter()
                        .any(|part| normalized.contains(part));
                        (
                            key.clone(),
                            if sensitive {
                                Value::String("***REDACTED***".into())
                            } else {
                                mask(value, depth + 1)
                            },
                        )
                    })
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| mask(item, depth + 1)).collect())
            }
            // Redact strings separately too: shell assignments and nested JSON
            // must be checked before JSON escapes obscure their delimiters.
            Value::String(text) => {
                Value::String(crate::core::redact::redact_for_audit_artifact(text).0)
            }
            other => other.clone(),
        }
    }
    safe_excerpt(&mask(value, 0).to_string(), MAX_INPUT_CHARS)
}

pub fn safe_input(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => input_excerpt(&value),
        Err(_) => safe_excerpt(raw, MAX_INPUT_CHARS),
    }
}

fn status(value: Option<&str>) -> Option<String> {
    value.map(|value| {
        match value {
            "completed" | "succeeded" | "success" => "completed",
            "failed" | "error" => "failed",
            "cancelled" | "canceled" => "cancelled",
            "pending" | "in_progress" | "running" => "in_progress",
            _ => "unknown",
        }
        .to_string()
    })
}

impl ToolTraceUpdate {
    fn new(id: &str, name: Option<&str>, input: Option<&Value>, state: Option<&str>) -> Self {
        Self {
            id: safe_excerpt(id, 200),
            name: name
                .filter(|name| !name.is_empty())
                .map(|name| safe_excerpt(name, 200)),
            input: input.map(input_excerpt),
            status: status(state),
            urls: Vec::new(),
            duration_ms: None,
            result_seen: false,
            error: None,
        }
    }

    fn with_urls(mut self, urls: Vec<String>) -> Self {
        self.urls = bounded_urls(urls);
        self
    }

    fn with_result_seen(mut self, seen: bool) -> Self {
        self.result_seen = seen;
        self
    }

    fn with_error(mut self, error: Option<String>) -> Self {
        self.error = error.map(|error| safe_excerpt(&error, MAX_ERROR_CHARS));
        self
    }

    pub fn marker(&self) -> String {
        format!(
            "{MARKER}{}",
            serde_json::to_string(self).expect("trace fields serialize")
        )
    }
}

/// ACP updates are partial: an ending frame often carries only id and status.
pub fn from_acp(update: &Value) -> Option<ToolTraceUpdate> {
    let call = update.get("toolCall").unwrap_or(update);
    let id = call.get("toolCallId")?.as_str()?;
    let title = call.get("title").and_then(Value::as_str);
    // A runtime may retitle a fetch to its URL, and keeps `kind` stable.
    let fetches = call.get("kind").and_then(Value::as_str) == Some("fetch");
    let opens = fetches || title.is_some_and(opens_url);
    let mut urls = call
        .get("rawInput")
        .map(|input| input_urls(opens, input))
        .unwrap_or_default();
    if fetches {
        urls.extend(title.map(urls_in).unwrap_or_default());
    }
    let mut result_seen = false;
    if title.is_some_and(returns_urls) {
        for output in ["rawOutput", "content"] {
            let output = call.get(output).filter(|v| !v.is_null());
            result_seen |= output.is_some();
            urls.extend(output.map(|v| urls_in(&v.to_string())).unwrap_or_default());
        }
    }
    Some(
        ToolTraceUpdate::new(
            id,
            title,
            call.get("rawInput"),
            call.get("status").and_then(Value::as_str),
        )
        .with_urls(urls)
        .with_result_seen(result_seen),
    )
}

/// Codex exec item metadata; omit command output, MCP results and patch bodies.
pub fn from_codex(item: &Value) -> Option<ToolTraceUpdate> {
    let kind = item.get("type")?.as_str()?;
    let id = item.get("id")?.as_str()?;
    let (name, input) = match kind {
        "mcp_tool_call" => {
            let server = item.get("server")?.as_str()?;
            let tool = item.get("tool")?.as_str()?;
            (
                format!("mcp__{server}__{tool}"),
                item.get("arguments").cloned(),
            )
        }
        "command_execution" => (
            kind.to_owned(),
            item.get("command")
                .map(|command| json!({"command": command})),
        ),
        "file_change" => {
            let changes = item.get("changes").and_then(Value::as_array).map(|changes| {
                Value::Array(changes.iter().map(|change| json!({"path": change.get("path"), "kind": change.get("kind")})).collect())
            });
            (kind.to_owned(), changes)
        }
        "web_search" => (
            kind.to_owned(),
            item.get("query").map(|query| json!({"query": query})),
        ),
        "collab_tool_call" => (
            item.get("tool")
                .and_then(Value::as_str)
                .unwrap_or(kind)
                .to_owned(),
            None,
        ),
        _ => return None,
    };
    let state = if item
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
        || item.get("error").is_some_and(|error| !error.is_null())
    {
        Some("failed")
    } else {
        item.get("status").and_then(Value::as_str)
    };
    let mut urls = input
        .as_ref()
        .map(|input| input_urls(opens_url(&name), input))
        .unwrap_or_default();
    let result = item.get("result").filter(|v| !v.is_null());
    if returns_urls(&name) {
        urls.extend(
            result
                .map(|result| urls_in(&result.to_string()))
                .unwrap_or_default(),
        );
    }
    Some(
        ToolTraceUpdate::new(id, Some(&name), input.as_ref(), state)
            .with_urls(urls)
            .with_result_seen(result.is_some()),
    )
}

/// Claude snapshots provide the complete input, and user tool_result blocks
/// correlate completion/error by tool_use_id. A snapshot alone proves no result.
pub fn from_claude_line(line: &str) -> Vec<ToolTraceUpdate> {
    ClaudeTraceReader::default().read(line)
}

/// Reads Claude's stream-json lines in order: a documentation call's result
/// arrives on a later line than the call, and is told apart by its id.
#[derive(Debug, Default)]
pub struct ClaudeTraceReader {
    docs_calls: BTreeSet<String>,
    /// KT-1975 — the plugin (MCP server) each open call goes to, by call id.
    plugin_calls: BTreeMap<String, String>,
    /// KT-1975 — each plugin's launch arguments, by the name its tools carry.
    plugin_launches: BTreeMap<String, Vec<String>>,
}

impl ClaudeTraceReader {
    /// A reader that knows how the run's plugins are launched, from the
    /// `mcpServers` of the MCP configuration handed to Claude.
    pub fn with_plugins(config: &Value) -> Self {
        let plugin_launches = config
            .get("mcpServers")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, entry)| {
                let args = entry
                    .get("args")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                (claude_tool_segment(name), args)
            })
            .collect();
        Self {
            plugin_launches,
            ..Self::default()
        }
    }

    /// KT-1975 — a missing Playwright browser is fixed by the install of the
    /// package the failing server runs, so the hint names that version.
    fn diagnostic(&self, server: &str, text: String) -> String {
        let pinned = self
            .plugin_launches
            .get(server)
            .into_iter()
            .flatten()
            .find(|arg| arg.starts_with("@playwright/mcp@"));
        match pinned {
            Some(package) => text.replace(
                PLAYWRIGHT_UNPINNED_INSTALL,
                &format!("npx -y {package} install-browser"),
            ),
            None => text,
        }
    }
}

/// A server name as Claude Code writes it in a tool name: every character
/// outside `[A-Za-z0-9_-]` becomes `_` ("github work" → "github_work").
pub fn claude_tool_segment(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The id of a plugin that failed to start: it made no call to correlate.
pub const PLUGIN_START_ID_PREFIX: &str = "mcp-start:";

/// KT-1975 — the plugins Claude's `init` reports as failed to start. They made
/// no call, so each is listed under its own name, with the CLI's detail when it
/// gives one: Claude 2.1.353 gives only the status.
fn plugin_start_failures(init: &Value) -> Vec<ToolTraceUpdate> {
    init.get("mcp_servers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|server| server.get("status").and_then(Value::as_str) == Some("failed"))
        .filter_map(|server| {
            let name = server.get("name")?.as_str()?;
            let detail = server
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(
                ToolTraceUpdate::new(
                    &format!("{PLUGIN_START_ID_PREFIX}{name}"),
                    Some(&format!("mcp__{}", claude_tool_segment(name))),
                    None,
                    Some("failed"),
                )
                .with_error(detail),
            )
        })
        .collect()
}

/// The plugin a Claude tool name calls, as Claude writes it
/// (`mcp__<server>__<tool>`); Kronn's own bridge is not a plugin.
fn plugin_of(tool: &str) -> Option<&str> {
    let (server, _) = tool.strip_prefix("mcp__")?.split_once("__")?;
    (server != "kronn-internal").then_some(server)
}

impl ClaudeTraceReader {
    pub fn read(&mut self, line: &str) -> Vec<ToolTraceUpdate> {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        if event.get("type").and_then(Value::as_str) == Some("system")
            && event.get("subtype").and_then(Value::as_str) == Some("init")
        {
            return plugin_start_failures(&event);
        }
        if !matches!(
            event.get("type").and_then(Value::as_str),
            Some("assistant" | "user")
        ) {
            return Vec::new();
        }
        event
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let id = block.get("id")?.as_str()?;
                    let name = block.get("name").and_then(Value::as_str);
                    if name.is_some_and(returns_urls) {
                        self.docs_calls.insert(id.to_owned());
                    }
                    if let Some(server) = name.and_then(plugin_of) {
                        self.plugin_calls.insert(id.to_owned(), server.to_owned());
                    }
                    let urls = block
                        .get("input")
                        .map(|input| input_urls(name.is_some_and(opens_url), input))
                        .unwrap_or_default();
                    Some(
                        ToolTraceUpdate::new(id, name, block.get("input"), Some("in_progress"))
                            .with_urls(urls),
                    )
                }
                Some("tool_result") => {
                    let id = block.get("tool_use_id")?.as_str()?;
                    let urls = match self.docs_calls.contains(id) {
                        true => block
                            .get("content")
                            .map(|content| urls_in(&result_text(content)))
                            .unwrap_or_default(),
                        false => Vec::new(),
                    };
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    // A plugin that failed says why only in its answer: the turn
                    // shows it, or the reason stays in the CLI's own logs.
                    let error = self
                        .plugin_calls
                        .remove(id)
                        .filter(|_| failed)
                        .zip(block.get("content"))
                        .map(|(server, content)| self.diagnostic(&server, result_text(content)));
                    Some(
                        ToolTraceUpdate::new(
                            id,
                            None,
                            None,
                            Some(if failed { "failed" } else { "completed" }),
                        )
                        .with_urls(urls)
                        .with_result_seen(true)
                        .with_error(error),
                    )
                }
                _ => None,
            })
            .collect()
    }
}

/// Merge partial updates by call id, retaining first-observed order and input.
/// A name shared by two calls never collapses their identities.
pub fn collect(lines: &[String]) -> Vec<ToolTraceUpdate> {
    let mut records = Vec::<ToolTraceUpdate>::new();
    let mut ids = BTreeMap::new();
    for mut update in lines
        .iter()
        .filter_map(|line| line.strip_prefix(MARKER))
        .filter_map(|json| serde_json::from_str::<ToolTraceUpdate>(json).ok())
    {
        // Capture is an internal wire, but redact again at the persistence edge.
        update.id = safe_excerpt(&update.id, 200);
        update.name = update.name.map(|name| safe_excerpt(&name, 200));
        update.input = update.input.map(|input| safe_input(&input));
        update.status = status(update.status.as_deref());
        update.error = update
            .error
            .map(|error| safe_excerpt(&error, MAX_ERROR_CHARS));
        if let Some(&index) = ids.get(&update.id) {
            let record: &mut ToolTraceUpdate = &mut records[index];
            if update.name.is_some() {
                record.name = update.name;
            }
            if update.input.is_some() {
                record.input = update.input;
            }
            record.urls = bounded_urls(record.urls.drain(..).chain(update.urls));
            record.result_seen |= update.result_seen;
            if update.error.is_some() {
                record.error = update.error;
            }
            // A cumulative snapshot cannot reopen a terminal call.
            if !matches!(
                record.status.as_deref(),
                Some("completed" | "failed" | "cancelled")
            ) && update.status.is_some()
            {
                record.duration_ms = update.duration_ms;
                record.status = update.status;
            }
        } else {
            ids.insert(update.id.clone(), records.len());
            records.push(update);
        }
    }
    records
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn tool_duration_tracks_concurrent_calls_by_id_and_keeps_the_first_terminal_event() {
        let mut clock = ToolCallTimer::default();
        let mut event = |id, state, ms| {
            let trace =
                from_acp(&json!({"toolCallId":id, "title":"Read", "status":state})).unwrap();
            clock.marker(trace, ms)
        };
        let calls = collect(&[
            event("a", "in_progress", 100),
            event("b", "in_progress", 150),
            event("a", "in_progress", 160),
            event("b", "failed", 198),
            event("a", "completed", 312),
            event("a", "completed", 500),
            event("c", "completed", 600),
            event("d", "in_progress", 700),
            event("e", "in_progress", 730),
            event("e", "cancelled", 732),
        ]);
        assert_eq!(
            calls
                .iter()
                .map(|call| call.duration_ms)
                .collect::<Vec<_>>(),
            [Some(212), Some(48), None, None, Some(2)]
        );
        let mut other_run = ToolCallTimer::default();
        let end = from_acp(&json!({"toolCallId":"d", "status":"completed"})).unwrap();
        assert_eq!(collect(&[other_run.marker(end, 900)])[0].duration_ms, None);
    }

    #[test]
    fn codex_keeps_the_mcp_name_inputs_and_failure_without_results() {
        let trace = from_codex(&json!({
            "id":"call-1", "type":"mcp_tool_call", "server":"kronn-internal", "tool":"disc_append",
            "arguments":{"content":"hello", "nested":{"apiKey":"fixture-private"}, "headers":{"Authorization":"Bearer fixture-private"}},
            "status":"failed", "error":{"message":"fixture-private"}, "result":{"secret":"fixture-private"},
        })).unwrap();
        assert_eq!(
            trace.name.as_deref(),
            Some("mcp__kronn-internal__disc_append")
        );
        assert_eq!(trace.status.as_deref(), Some("failed"));
        assert!(trace.input.as_deref().unwrap().contains("hello"));
        assert!(!trace.marker().contains("fixture-private"));
        let command = from_codex(&json!({"id":"shell", "type":"command_execution", "command":"APP_SECRET=fixture-command echo ok", "status":"completed", "exit_code":1, "aggregated_output":"fixture-output"})).unwrap();
        assert_eq!(command.status.as_deref(), Some("failed"));
        assert!(!command.marker().contains("fixture-command"));
        assert!(!command.marker().contains("fixture-output"));
    }

    #[test]
    fn acp_partial_updates_preserve_input_and_do_not_merge_same_named_calls() {
        let start = from_acp(&json!({"toolCallId":"one","title":"Read","rawInput":{"path":"a.rs"},"status":"pending"})).unwrap();
        let end = from_acp(&json!({"toolCallId":"one","status":"completed"})).unwrap();
        let second = from_acp(&json!({"toolCallId":"two","title":"Read","rawInput":{"path":"b.rs"},"status":"failed"})).unwrap();
        let records = collect(&[
            start.marker(),
            end.marker(),
            start.marker(),
            second.marker(),
        ]);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].name.as_deref(), Some("Read"));
        assert_eq!(records[0].status.as_deref(), Some("completed"));
        assert!(records[0].input.as_deref().unwrap().contains("a.rs"));
        assert!(records[1].input.as_deref().unwrap().contains("b.rs"));
        assert_eq!(records[1].status.as_deref(), Some("failed"));
    }

    #[test]
    fn claude_correlates_results_without_copying_them_or_inventing_success() {
        let calls = from_claude_line(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"one","name":"Bash","input":{"command":"echo héllo","password":"fixture-password"}}]}}).to_string());
        assert_eq!(calls[0].status.as_deref(), Some("in_progress"));
        assert!(!calls[0].marker().contains("fixture-password"));
        let results = from_claude_line(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"one","is_error":true,"content":"fixture-private-result"}]}}).to_string());
        let combined = collect(&[calls[0].marker(), results[0].marker()]);
        assert_eq!(combined[0].name.as_deref(), Some("Bash"));
        assert_eq!(combined[0].status.as_deref(), Some("failed"));
        assert!(!combined[0].marker().contains("fixture-private-result"));
    }

    // KT-1975 — a plugin whose browser would not start said why only in its
    // answer: that answer, redacted and bounded, is what the turn shows.
    #[test]
    fn a_failed_plugin_call_keeps_its_own_diagnostic_and_nothing_else_does() {
        let call = |id: &str, name: &str| {
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":name,"input":{}}]}}).to_string()
        };
        let result = |id: &str, failed: bool, text: &str| {
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":failed,"content":[{"type":"text","text":text}]}]}}).to_string()
        };
        let mut reader = ClaudeTraceReader::default();
        let lines = [
            call("browser", "mcp__Playwright__browser_navigate"),
            call("shell", "Bash"),
            call("kronn", "mcp__kronn-internal__disc_meta"),
            call("fine", "mcp__Playwright__browser_snapshot"),
            result(
                "browser",
                true,
                "### Error\nBrowser \"chrome-for-testing\" is not installed. token=ghp_abcdefghijklmnopqrstuvwxyz1234567890",
            ),
            result("shell", true, "fixture-private-shell-output"),
            result("kronn", true, "fixture-private-kronn-output"),
            result("fine", false, "fixture-private-page"),
        ];
        let markers: Vec<String> = lines
            .iter()
            .flat_map(|line| reader.read(line))
            .map(|trace| trace.marker())
            .collect();
        let records = collect(&markers);
        let error_of = |id: &str| {
            records
                .iter()
                .find(|record| record.id == id)
                .and_then(|record| record.error.clone())
        };
        let shown = error_of("browser").expect("the plugin's diagnostic");
        assert!(shown.contains("is not installed"), "{shown}");
        assert!(!shown.contains("ghp_abcdefghij"), "redacted: {shown}");
        assert_eq!(error_of("shell"), None);
        assert_eq!(error_of("kronn"), None);
        assert_eq!(error_of("fine"), None);
        assert!(!markers.concat().contains("fixture-private"));

        let long = "é".repeat(5000);
        let mut reader = ClaudeTraceReader::default();
        reader.read(&call("long", "mcp__Docs__lookup"));
        let bounded = reader.read(&result("long", true, &long)).remove(0);
        assert!(bounded.error.unwrap().chars().count() <= MAX_ERROR_CHARS + 1);
    }

    // KT-1975 — a plugin that failed to start made no call: it is listed under
    // its own name, with the CLI's detail when there is one.
    #[test]
    fn a_plugin_that_failed_to_start_is_listed_with_or_without_detail() {
        let init = json!({"type":"system","subtype":"init","mcp_servers":[
            {"name":"Chrome DevTools","status":"failed","source":"dynamic"},
            {"name":"Context7","status":"connected"},
            {"name":"Docs","status":"failed","error":"spawn uvx ENOENT token=ghp_abcdefghijklmnopqrstuvwxyz1234567890"},
        ]});
        let traces = ClaudeTraceReader::default().read(&init.to_string());
        assert_eq!(traces.len(), 2, "{traces:?}");
        assert_eq!(traces[0].id, "mcp-start:Chrome DevTools");
        assert_eq!(traces[0].name.as_deref(), Some("mcp__Chrome_DevTools"));
        assert_eq!(traces[0].status.as_deref(), Some("failed"));
        assert_eq!(traces[0].error, None);
        let detail = traces[1].error.as_deref().expect("the CLI's detail");
        assert!(detail.contains("spawn uvx ENOENT"), "{detail}");
        assert!(!detail.contains("ghp_abcdefghij"), "{detail}");
    }

    // KT-1975 — the fix Playwright names installs the browser of its latest
    // release; the turn names the install of the server that failed.
    #[test]
    fn a_missing_playwright_browser_names_the_install_of_the_server_that_runs() {
        let config = json!({"mcpServers": {
            "Playwright": {"command": "npx", "args": ["-y", "@playwright/mcp@0.0.86", "--browser", "chromium"]},
            "My browser": {"command": "npx", "args": ["@playwright/mcp"]},
        }});
        // As Claude 2.1.353 hands it back from `@playwright/mcp` 0.0.86.
        let missing = "### Error\nError: Browser \"chrome-for-testing\" is not installed; expected executable at /fixture/chromium-1255/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing. Run `npx @playwright/mcp install-browser chrome-for-testing` to install";
        let shown = |server: &str| {
            let mut reader = ClaudeTraceReader::with_plugins(&config);
            reader.read(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"x","name":format!("mcp__{server}__browser_navigate"),"input":{}}]}}).to_string());
            reader
                .read(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","is_error":true,"content":missing}]}}).to_string())
                .remove(0)
                .error
                .unwrap()
        };
        let pinned = shown("Playwright");
        assert!(
            pinned
                .contains("Run `npx -y @playwright/mcp@0.0.86 install-browser chrome-for-testing`"),
            "{pinned}"
        );
        // A server run unpinned runs what its own hint installs.
        assert!(shown("My_browser")
            .contains("Run `npx @playwright/mcp install-browser chrome-for-testing`"));
    }

    #[test]
    fn inputs_are_bounded_after_redaction_and_missing_metadata_stays_unknown() {
        let trace =
            from_acp(&json!({"toolCallId":"é","rawInput":{"content":"é".repeat(8000)}})).unwrap();
        assert!(trace.input.unwrap().chars().count() <= MAX_INPUT_CHARS + 1);
        assert_eq!(trace.name, None);
        assert_eq!(trace.status, None);
        assert!(from_codex(&json!({"type":"agent_message","text":"not a tool"})).is_none());
        assert!(from_claude_line("noise").is_empty());
        assert!(collect(&[format!("{MARKER}invalid")]).is_empty());
    }
}
