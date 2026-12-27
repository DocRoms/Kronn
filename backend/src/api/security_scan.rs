//! The security status of MCP connections and skills (KT-2257): what reads a
//! server's `tools/list` when Kronn connects to it, what stores and compares
//! it, and the read-only API that shows the L0 scan (`core::l0_scan`).
//!
//! Nothing here refuses to load anything: lot 1 shows, it does not gate.

use std::collections::HashMap;
use std::path::Path;

use axum::{
    extract::{Path as AxumPath, Query, State},
    Json,
};
use rusqlite::Connection;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{timeout, Duration};

use crate::core::l0_scan::{self, McpLaunch, Scan, ServerTools, SkillFile};
use crate::db;
use crate::db::project_skill_references::SkillReference;
use crate::models::*;
use crate::AppState;

/// One `tools/list` answer, pages included, is read up to this size.
pub const MAX_TOOLS_ANSWER_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOOLS_PAGES: usize = 20;
const MAX_TOOLS: usize = 2000;
/// Lines a server may write (logs, notifications) before the answer.
const MAX_OTHER_LINES: usize = 256;
pub const TOOLS_LIST_DEADLINE: Duration = Duration::from_secs(10);

/// What one connection answered to `tools/list`. With a `problem` the tools
/// are not all there, so they are neither pinned nor reported as scanned.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolsListing {
    pub tools: Vec<Value>,
    pub problem: Option<String>,
}

impl ToolsListing {
    pub fn failed(problem: impl Into<String>) -> Self {
        Self {
            tools: Vec::new(),
            problem: Some(problem.into()),
        }
    }
}

enum Page {
    Last,
    More(String),
    Problem(String),
}

/// Add the tools of one `tools/list` response to `tools`.
fn take_page(message: &Value, tools: &mut Vec<Value>) -> Page {
    if message.get("error").is_some() {
        return Page::Problem("the server answered tools/list with an error".into());
    }
    let Some(page) = message.pointer("/result/tools").and_then(Value::as_array) else {
        return Page::Problem("the tools/list answer holds no tools array".into());
    };
    if tools.len() + page.len() > MAX_TOOLS {
        return Page::Problem(format!("more than {MAX_TOOLS} tools"));
    }
    tools.extend(page.iter().cloned());
    match message
        .pointer("/result/nextCursor")
        .and_then(Value::as_str)
    {
        Some(cursor) if !cursor.is_empty() => Page::More(cursor.to_string()),
        _ => Page::Last,
    }
}

fn tools_list_request(id: u64, cursor: Option<&str>) -> Value {
    let params = match cursor {
        Some(cursor) => serde_json::json!({ "cursor": cursor }),
        None => serde_json::json!({}),
    };
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params })
}

/// One line of `reader`, without its newline; `None` at the end of the
/// stream. A line longer than `limit` is an error: it is never buffered whole.
async fn read_line_capped<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let taken = newline.unwrap_or(available.len());
        if line.len() + taken > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "line over the size limit",
            ));
        }
        line.extend_from_slice(&available[..taken]);
        let consumed = taken + usize::from(newline.is_some());
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(line));
        }
    }
}

/// Ask an initialized stdio server for its tools, every page, within
/// `deadline`. Never fails the connection: a server that does not answer
/// leaves a `problem`.
pub(crate) async fn list_tools_stdio<W, R>(
    stdin: &mut W,
    stdout: &mut R,
    deadline: Duration,
) -> ToolsListing
where
    W: AsyncWrite + Unpin,
    R: AsyncBufRead + Unpin,
{
    match timeout(deadline, list_tools_stdio_pages(stdin, stdout)).await {
        Ok(listing) => listing,
        Err(_) => ToolsListing::failed("the server did not answer tools/list in time"),
    }
}

async fn list_tools_stdio_pages<W, R>(stdin: &mut W, stdout: &mut R) -> ToolsListing
where
    W: AsyncWrite + Unpin,
    R: AsyncBufRead + Unpin,
{
    let initialized =
        serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut budget = MAX_TOOLS_ANSWER_BYTES;
    let stop = |problem: &str| ToolsListing::failed(problem);
    if stdin
        .write_all(format!("{initialized}\n").as_bytes())
        .await
        .is_err()
    {
        return stop("the server closed before tools/list could be asked");
    }
    for page in 0..MAX_TOOLS_PAGES {
        let id = 2 + page as u64;
        let request = tools_list_request(id, cursor.as_deref());
        let sent = async {
            stdin.write_all(format!("{request}\n").as_bytes()).await?;
            stdin.flush().await
        };
        if sent.await.is_err() {
            return stop("the server closed before tools/list could be asked");
        }
        let mut answer = None;
        for _ in 0..MAX_OTHER_LINES {
            let line = match read_line_capped(stdout, budget).await {
                Ok(Some(line)) => line,
                Ok(None) => return stop("the server closed without answering tools/list"),
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                    return stop(&format!(
                        "the tools/list answer is larger than {MAX_TOOLS_ANSWER_BYTES} bytes"
                    ));
                }
                Err(_) => return stop("the tools/list answer could not be read"),
            };
            budget = budget.saturating_sub(line.len());
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                answer = Some(message);
                break;
            }
        }
        let Some(answer) = answer else {
            return stop("the server wrote other messages instead of the tools/list answer");
        };
        match take_page(&answer, &mut tools) {
            Page::Last => {
                return ToolsListing {
                    tools,
                    problem: None,
                }
            }
            Page::More(next) => cursor = Some(next),
            Page::Problem(problem) => return stop(&problem),
        }
    }
    stop(&format!("tools/list has more than {MAX_TOOLS_PAGES} pages"))
}

fn message_with_id(data: &[u8], id: u64) -> Option<Value> {
    serde_json::from_slice::<Value>(data)
        .ok()
        .filter(|message| message.get("id").and_then(Value::as_u64) == Some(id))
}

/// A streamable-HTTP response read as it arrives: every byte is looked at
/// once, and the `data:` lines of one event are joined as the SSE format says.
#[derive(Default)]
struct EventStream {
    body: Vec<u8>,
    /// Where the line not yet ended starts, and how far it was searched.
    line_start: usize,
    searched: usize,
    data: Option<Vec<u8>>,
}

impl EventStream {
    fn push(&mut self, chunk: &[u8], id: u64) -> Option<Value> {
        self.body.extend_from_slice(chunk);
        while let Some(at) = self.body[self.searched..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            let end = self.searched + at;
            let (start, next) = (self.line_start, end + 1);
            self.line_start = next;
            self.searched = next;
            if let Some(message) = self.line(start, end, id) {
                return Some(message);
            }
        }
        self.searched = self.body.len();
        None
    }

    fn line(&mut self, start: usize, end: usize, id: u64) -> Option<Value> {
        let line = &self.body[start..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            let data = self.data.take()?;
            return message_with_id(&data, id);
        }
        let field = line.strip_prefix(b"data:")?;
        let field = field.strip_prefix(b" ").unwrap_or(field);
        match &mut self.data {
            Some(data) => {
                data.push(b'\n');
                data.extend_from_slice(field);
            }
            None => self.data = Some(field.to_vec()),
        }
        None
    }

    /// At the end of the body: the body as one JSON message, or the last
    /// event when no blank line closed it.
    fn finish(mut self, id: u64) -> Option<Value> {
        if let Some(message) = message_with_id(&self.body, id) {
            return Some(message);
        }
        if self.line_start < self.body.len() {
            let (start, end) = (self.line_start, self.body.len());
            if let Some(message) = self.line(start, end, id) {
                return Some(message);
            }
        }
        message_with_id(&self.data.take()?, id)
    }
}

/// The JSON-RPC message with `id` in a whole streamable-HTTP response body.
#[cfg(test)]
fn rpc_message_in(body: &[u8], id: u64) -> Option<Value> {
    let mut stream = EventStream::default();
    stream.push(body, id).or_else(|| stream.finish(id))
}

/// Ask an initialized streamable-HTTP server for its tools.
pub(crate) async fn list_tools_streamable(
    client: &crate::core::safe_http::SafeClient,
    url: &reqwest::Url,
    session: Option<&str>,
) -> ToolsListing {
    match timeout(
        TOOLS_LIST_DEADLINE,
        list_tools_streamable_pages(client, url, session),
    )
    .await
    {
        Ok(listing) => listing,
        Err(_) => ToolsListing::failed("the server did not answer tools/list in time"),
    }
}

async fn list_tools_streamable_pages(
    client: &crate::core::safe_http::SafeClient,
    url: &reqwest::Url,
    session: Option<&str>,
) -> ToolsListing {
    let post = |body: Value| {
        let mut request = client
            .post(url.clone())
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2024-11-05");
        if let Some(session) = session {
            request = request.header("mcp-session-id", session);
        }
        request.json(&body).send()
    };
    let initialized =
        serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    if post(initialized).await.is_err() {
        return ToolsListing::failed("the server could not be reached for tools/list");
    }
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut budget = MAX_TOOLS_ANSWER_BYTES;
    for page in 0..MAX_TOOLS_PAGES {
        let id = 2 + page as u64;
        let Ok(mut response) = post(tools_list_request(id, cursor.as_deref())).await else {
            return ToolsListing::failed("the server could not be reached for tools/list");
        };
        if !response.status().is_success() {
            return ToolsListing::failed(format!(
                "the server refused tools/list (HTTP {})",
                response.status().as_u16()
            ));
        }
        let mut stream = EventStream::default();
        let answer = loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if chunk.len() > budget {
                        return ToolsListing::failed(format!(
                            "the tools/list answer is larger than {MAX_TOOLS_ANSWER_BYTES} bytes"
                        ));
                    }
                    budget -= chunk.len();
                    // An event stream may stay open after the answer.
                    if let Some(message) = stream.push(&chunk, id) {
                        break Some(message);
                    }
                }
                Ok(None) => break stream.finish(id),
                Err(_) => return ToolsListing::failed("the tools/list answer could not be read"),
            }
        };
        let Some(answer) = answer else {
            return ToolsListing::failed("the server did not answer tools/list");
        };
        match take_page(&answer, &mut tools) {
            Page::Last => {
                return ToolsListing {
                    tools,
                    problem: None,
                }
            }
            Page::More(next) => cursor = Some(next),
            Page::Problem(problem) => return ToolsListing::failed(problem),
        }
    }
    ToolsListing::failed(format!("tools/list has more than {MAX_TOOLS_PAGES} pages"))
}

/// One `tools/list` answer hashed and scanned, ready to be stored.
pub enum PreparedListing {
    Problem(String),
    Answer {
        hash: String,
        pinned: Vec<PinnedTool>,
        report: ScanReport,
    },
}

/// The slow part of recording an answer, done before the write connection
/// is taken.
pub(crate) fn prepare_listing(listing: &ToolsListing) -> PreparedListing {
    if let Some(problem) = &listing.problem {
        return PreparedListing::Problem(problem.clone());
    }
    let (hash, pinned) = l0_scan::pin_tools(&listing.tools);
    let mut scan = Scan::new();
    l0_scan::scan_tools(&mut scan, &listing.tools);
    PreparedListing::Answer {
        hash,
        pinned,
        report: scan.finish(),
    }
}

/// Store a prepared answer: pinned, or compared with the pin.
pub(crate) fn store_listing(
    conn: &Connection,
    config_id: &str,
    prepared: &PreparedListing,
    now: &str,
) -> anyhow::Result<()> {
    match prepared {
        PreparedListing::Problem(problem) => {
            db::mcp_tools_pins::record_problem(conn, config_id, problem, now)
        }
        PreparedListing::Answer {
            hash,
            pinned,
            report,
        } => db::mcp_tools_pins::record_answer(conn, config_id, hash, pinned, report, now),
    }
}

/// Hash, scan and store what one connection answered.
pub fn record_listing_in(
    conn: &Connection,
    config_id: &str,
    listing: &ToolsListing,
    now: &str,
) -> anyhow::Result<()> {
    store_listing(conn, config_id, &prepare_listing(listing), now)
}

/// [`record_listing_in`] for a live connection, scanning outside the write
/// connection. Best effort, like the probe results: a storage failure must
/// not turn a working connection into an error.
pub(crate) async fn record_listing(state: &AppState, config_id: &str, listing: ToolsListing) {
    let Ok(prepared) = tokio::task::spawn_blocking(move || prepare_listing(&listing)).await else {
        tracing::warn!("The scan of an MCP tools/list answer did not finish");
        return;
    };
    let config_id = config_id.to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let result = state
        .db
        .with_conn(move |conn| store_listing(conn, &config_id, &prepared, &now))
        .await;
    if let Err(error) = result {
        tracing::warn!("Failed to record an MCP tools/list answer: {error}");
    }
}

fn escaped_tool(tool: &PinnedTool) -> PinnedTool {
    PinnedTool {
        name: l0_scan::visible_text(&tool.name, MAX_NAME_CHARS),
        description: l0_scan::visible_text(&tool.description, MAX_DIFF_CHARS),
        hash: tool.hash.clone(),
        definition_hash: tool.definition_hash.clone(),
    }
}

const MAX_DIFF_CHARS: usize = 4000;
/// A tool name is an identifier: a longer one is cut, never shown whole.
const MAX_NAME_CHARS: usize = 200;

/// A drift as it is shown: every text made visible and bounded.
fn escaped_drift(drift: &ToolsDrift) -> ToolsDrift {
    ToolsDrift {
        added: drift.added.iter().map(escaped_tool).collect(),
        removed: drift.removed.iter().map(escaped_tool).collect(),
        description_changed: drift
            .description_changed
            .iter()
            .map(|change| ToolDescriptionChange {
                name: l0_scan::visible_text(&change.name, MAX_NAME_CHARS),
                before: l0_scan::visible_text(&change.before, MAX_DIFF_CHARS),
                after: l0_scan::visible_text(&change.after, MAX_DIFF_CHARS),
            })
            .collect(),
        definition_changed: drift
            .definition_changed
            .iter()
            .map(|name| l0_scan::visible_text(name, MAX_NAME_CHARS))
            .collect(),
        omitted: drift.omitted,
        text_withheld: drift.text_withheld,
    }
}

/// A stable reason code: the screen translates it, an agent reads the text below.
pub const TOOLS_NOT_READ: &str = "tools_not_read";
const TOOLS_NOT_READ_TEXT: &str =
    "tools/list was not read yet: test the connection so that Kronn reads and pins it";

/// The security status of every MCP connection among `configs`: its launch
/// configuration scanned now, the stored scan of its tools, and the tools it
/// shares with or names from the other servers of `configs`.
pub fn mcp_statuses(
    conn: &Connection,
    servers: &[McpServer],
    configs: &[McpConfig],
    secret: Option<&str>,
) -> anyhow::Result<Vec<McpSecurityStatus>> {
    let stored = db::mcp_tools_pins::list(conn)?;
    Ok(statuses_from(&stored, servers, configs, secret))
}

/// Reports already computed, by a hash of everything they read: a launch
/// configuration, a skill file, a skill folder.
#[derive(Default)]
struct ReportCache {
    reports: HashMap<String, ScanReport>,
    bytes: usize,
}

static REPORTS: std::sync::LazyLock<std::sync::Mutex<ReportCache>> =
    std::sync::LazyLock::new(Default::default);
const MAX_CACHED_REPORTS: usize = 1024;
/// Crafted inputs make large reports: the cache is bounded in bytes too.
const MAX_CACHED_REPORT_BYTES: usize = 32 * 1024 * 1024;

fn report_bytes(report: &ScanReport) -> usize {
    let findings: usize = report
        .findings
        .iter()
        .map(|finding| 64 + finding.rule.len() + finding.location.len() + finding.payload.len())
        .sum();
    let reasons: usize = report.incomplete_reasons.iter().map(String::len).sum();
    let codes: usize = report
        .incomplete_codes
        .iter()
        .flat_map(|code| code.params.iter())
        .map(|(name, value)| 16 + name.len() + value.len())
        .sum();
    64 + findings + reasons + codes
}

/// The report cached under `key`, or `scan()` run once and cached.
fn cached_report(key: String, scan: impl FnOnce() -> ScanReport) -> ScanReport {
    let cache = || REPORTS.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(report) = cache().reports.get(&key) {
        return report.clone();
    }
    let report = scan();
    let size = report_bytes(&report) + key.len();
    let mut cached = cache();
    if cached.reports.len() >= MAX_CACHED_REPORTS || cached.bytes + size > MAX_CACHED_REPORT_BYTES {
        *cached = ReportCache::default();
    }
    if size <= MAX_CACHED_REPORT_BYTES {
        // Two misses on one key both insert it: count the bytes once.
        if let Some(previous) = cached.reports.insert(key.clone(), report.clone()) {
            let freed = report_bytes(&previous) + key.len();
            cached.bytes = cached.bytes.saturating_sub(freed);
        }
        cached.bytes = cached.bytes.saturating_add(size);
    }
    report
}

/// The scan of one launch configuration; the same input is scanned once.
fn launch_report(launch: &McpLaunch<'_>, env_unreadable: bool) -> ScanReport {
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut absorb = |part: &str| {
        sha2::Digest::update(&mut hasher, (part.len() as u64).to_be_bytes());
        sha2::Digest::update(&mut hasher, part.as_bytes());
    };
    absorb(if env_unreadable { "unreadable" } else { "read" });
    absorb(launch.command.unwrap_or(""));
    absorb(launch.url.unwrap_or(""));
    for arg in launch.args {
        absorb(arg);
    }
    for (key, value) in launch.env {
        absorb(key);
        absorb(value);
    }
    let key: String = sha2::Digest::finalize(hasher)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    cached_report(format!("launch:{key}"), || {
        let mut scan = Scan::new();
        if env_unreadable {
            scan.incomplete(ScanIncompleteReason::new(
                ScanReasonCode::EnvironmentUnreadable,
            ));
        }
        l0_scan::scan_mcp_launch(&mut scan, launch);
        scan.finish()
    })
}

/// [`mcp_statuses`] from tools already read: no connection held while it scans.
pub(crate) fn statuses_from(
    stored: &HashMap<String, db::mcp_tools_pins::StoredTools>,
    servers: &[McpServer],
    configs: &[McpConfig],
    secret: Option<&str>,
) -> Vec<McpSecurityStatus> {
    let server_of: HashMap<&str, &McpServer> = servers
        .iter()
        .map(|server| (server.id.as_str(), server))
        .collect();
    let known: Vec<ServerTools<'_>> = configs
        .iter()
        .filter_map(|config| {
            let server = server_of.get(config.server_id.as_str())?;
            let tools = stored.get(&config.id)?;
            Some(ServerTools {
                server: &config.server_id,
                label: &server.name,
                tools: &tools.last_tools,
            })
        })
        .collect();

    let mut statuses = Vec::new();
    for config in configs {
        let Some(server) = server_of.get(config.server_id.as_str()) else {
            continue;
        };
        let mut env: Vec<(String, String)> = Vec::new();
        let mut env_unreadable = false;
        match secret.map(|secret| db::mcps::decrypt_env(&config.env_encrypted, secret)) {
            Some(Ok(values)) => env.extend(values),
            _ if config.env_keys.is_empty() => {}
            _ => {
                env.extend(
                    config
                        .env_keys
                        .iter()
                        .map(|key| (key.clone(), String::new())),
                );
                env_unreadable = true;
            }
        }
        env.sort();
        let no_args: Vec<String> = Vec::new();
        let launch = match &server.transport {
            McpTransport::ApiOnly => continue,
            McpTransport::Stdio { command, args } => McpLaunch {
                command: Some(command),
                args: config.args_override.as_ref().unwrap_or(args),
                url: None,
                env: &env,
            },
            McpTransport::Sse { url } | McpTransport::Streamable { url } => McpLaunch {
                command: None,
                args: config.args_override.as_ref().unwrap_or(&no_args),
                url: Some(url),
                env: &env,
            },
        };
        let mut launch = launch_report(&launch, env_unreadable);
        // KT-2343: a payload quotes the launch it was found in, which every
        // reader is shown masked.
        withhold_payloads(&mut launch);

        let mut scan = Scan::new();
        let tools = stored.get(&config.id);
        match tools {
            None => scan.incomplete(ScanIncompleteReason::new(ScanReasonCode::ToolsNotRead)),
            Some(tools) => {
                if let Some(problem) = &tools.problem {
                    scan.incomplete(
                        ScanIncompleteReason::new(ScanReasonCode::ToolsListIncomplete)
                            .detail(problem.as_str()),
                    );
                } else if tools.pin.is_none() {
                    scan.incomplete(ScanIncompleteReason::new(ScanReasonCode::ToolsNotRead));
                } else if tools.report.is_none() {
                    scan.incomplete(ScanIncompleteReason::new(
                        ScanReasonCode::StoredScanUnreadable,
                    ));
                }
                let subject = ServerTools {
                    server: &config.server_id,
                    label: &server.name,
                    tools: &tools.last_tools,
                };
                l0_scan::scan_shadowing(&mut scan, &subject, &known);
            }
        }
        let mut report = l0_scan::merge_reports(launch, scan.finish());
        if let Some(stored_report) = tools.and_then(|tools| tools.report.clone()) {
            report = l0_scan::merge_reports(report, stored_report);
        }
        let pin = tools.and_then(|tools| tools.pin.clone()).map(|mut pin| {
            pin.drift = pin.drift.as_ref().map(escaped_drift);
            pin
        });
        statuses.push(McpSecurityStatus {
            config_id: config.id.clone(),
            server_id: config.server_id.clone(),
            report,
            tools: pin,
        });
    }
    statuses
}

/// A report as an agent reads it: the rule, the place and the depth of each
/// finding, never what the hidden or encoded content decodes to.
pub fn withhold_payloads(report: &mut ScanReport) {
    for finding in &mut report.findings {
        finding.payload.clear();
        finding.payload_withheld = true;
    }
}

/// What an agent gets of an MCP status: findings without payloads, and a
/// drift with tool names only (descriptions are attacker text, unbounded in bytes).
pub(crate) fn withhold_for_agent(status: &mut McpSecurityStatus) {
    withhold_payloads(&mut status.report);
    for reason in &mut status.report.incomplete_reasons {
        if reason == TOOLS_NOT_READ {
            *reason = TOOLS_NOT_READ_TEXT.into();
        }
    }
    if let Some(drift) = status.tools.as_mut().and_then(|tools| tools.drift.as_mut()) {
        for tool in drift.added.iter_mut().chain(drift.removed.iter_mut()) {
            tool.description.clear();
        }
        for change in &mut drift.description_changed {
            change.before.clear();
            change.after.clear();
        }
        drift.text_withheld = true;
    }
}

// ── Skills ──────────────────────────────────────────────────────────────────

/// The status of a catalog skill (builtin or custom) from the file agents
/// load. A custom skill is hashed per version: `custom-x@N`.
pub fn catalog_skill_status(skill: &Skill) -> SkillSecurityStatus {
    let (subject, file) = if skill.is_builtin {
        // A builtin skill is compiled in: its header fields and its body.
        (
            skill.id.clone(),
            format!("{}\n{}\n\n{}", skill.name, skill.description, skill.content),
        )
    } else {
        let subject = match crate::core::skill_versions::newest_index(&skill.id) {
            Some(index) => format!("{}@{index}", skill.id),
            None => skill.id.clone(),
        };
        let file = crate::core::skills::custom_skill_file(&skill.id)
            .unwrap_or_else(|| skill.content.clone());
        (subject, file)
    };
    status_of_file(&skill.id, subject, file.as_bytes(), skill.is_builtin)
}

/// The status of one stored version of a custom skill (`custom-x@N`).
pub(crate) fn pinned_skill_status(pinned_id: &str) -> Option<SkillSecurityStatus> {
    let (base, Some(_)) = crate::core::skill_versions::split_pin(pinned_id).ok()? else {
        return None;
    };
    let file = crate::core::skill_versions::pinned_file(pinned_id)?;
    Some(status_of_file(
        base,
        pinned_id.to_string(),
        file.as_bytes(),
        false,
    ))
}

/// `kronn_authored`: a builtin skill, whose section and handoff markers Kronn
/// wrote itself; any other text gets them reported.
fn status_of_file(
    skill_id: &str,
    subject: String,
    file: &[u8],
    kronn_authored: bool,
) -> SkillSecurityStatus {
    let hash = l0_scan::sha256_hex(file);
    let mode = if kronn_authored { "kronn" } else { "third" };
    let report = cached_report(format!("skill:{mode}:{hash}"), || {
        let mut scan = if kronn_authored {
            Scan::kronn_authored()
        } else {
            Scan::new()
        };
        l0_scan::scan_skill(&mut scan, file, &[]);
        scan.finish()
    });
    SkillSecurityStatus {
        skill_id: skill_id.to_string(),
        subject,
        hash,
        report,
        project_id: None,
        relative_path: None,
    }
}

/// Read one regular file of a skill folder, refusing links and anything a
/// read could block on (a FIFO, a device), and reading at most `limit` bytes.
fn read_skill_file(root: &Path, path: &Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    crate::core::fs_guard::assert_contained_no_symlink(root, path).ok()?;
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Swapped for a FIFO or a link after the check above, the open still
        // returns at once, and never follows the link out of the folder.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

const MAX_SKILL_FOLDER_DEPTH: usize = 6;
/// Entries of a skill folder looked at, directories included.
const MAX_SKILL_FOLDER_ENTRIES: usize = 2000;

/// The regular files under a skill folder, as sorted `/`-separated relative
/// paths, and why some entries are left out. Links are never followed.
fn skill_folder_files(folder: &Path) -> (Vec<String>, Vec<ScanIncompleteReason>) {
    let mut files = Vec::new();
    let mut problems = Vec::new();
    let mut visited = 0usize;
    let mut pending = vec![(folder.to_path_buf(), String::new(), 0usize)];
    'walk: while let Some((directory, prefix, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            problems.push(
                ScanIncompleteReason::new(ScanReasonCode::FolderUnlisted).at(prefix.as_str()),
            );
            continue;
        };
        let mut names: Vec<std::ffi::OsString> = Vec::new();
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_SKILL_FOLDER_ENTRIES {
                problems.push(
                    ScanIncompleteReason::new(ScanReasonCode::TooManyEntries)
                        .max(MAX_SKILL_FOLDER_ENTRIES),
                );
                break 'walk;
            }
            names.push(entry.file_name());
        }
        names.sort();
        for name in names {
            let relative = format!("{prefix}{}", name.to_string_lossy());
            let path = directory.join(&name);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => files.push(relative),
                Ok(metadata) if metadata.is_dir() && depth < MAX_SKILL_FOLDER_DEPTH => {
                    pending.push((path, format!("{relative}/"), depth + 1));
                }
                Ok(metadata) if metadata.is_dir() => {
                    problems.push(
                        ScanIncompleteReason::new(ScanReasonCode::NestedTooDeep).at(relative),
                    );
                }
                _ => problems.push(
                    ScanIncompleteReason::new(ScanReasonCode::LinkOrSpecialFile).at(relative),
                ),
            }
        }
    }
    files.sort();
    if files.len() > l0_scan::MAX_SKILL_FILES {
        files.truncate(l0_scan::MAX_SKILL_FILES);
        problems.push(
            ScanIncompleteReason::new(ScanReasonCode::TooManyFiles).max(l0_scan::MAX_SKILL_FILES),
        );
    }
    (files, problems)
}

/// The status of a skill a repository holds: its `SKILL.md` and every other
/// file of its folder. The hash covers all of them, paths included.
pub(crate) fn repository_skill_status(root: &Path, used: &ProjectUsedSkill) -> SkillSecurityStatus {
    let subject = format!("repository:{}:{}", used.project_id, used.slug);
    let status = |hash: String, report: ScanReport| SkillSecurityStatus {
        skill_id: used.skill_id.clone().unwrap_or_else(|| subject.clone()),
        subject: subject.clone(),
        hash,
        report,
        project_id: Some(used.project_id.clone()),
        relative_path: Some(used.relative_path.clone()),
    };
    let skill_md_path = root.join(&used.relative_path);
    // One byte past what the scan accepts, so an oversized file is seen as such.
    let per_file = l0_scan::MAX_INPUT_BYTES + 1;
    let Some(skill_md) = read_skill_file(root, &skill_md_path, per_file) else {
        return status(
            String::new(),
            ScanReport::unscanned(ScanIncompleteReason::new(ScanReasonCode::SkillMdUnreadable)),
        );
    };
    let mut scan = Scan::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(folder) = skill_md_path.parent() {
        let (listed, problems) = skill_folder_files(folder);
        for problem in problems {
            scan.incomplete(problem);
        }
        let mut left = l0_scan::MAX_TOTAL_BYTES.saturating_sub(skill_md.len());
        for relative in listed {
            if relative == "SKILL.md" {
                continue;
            }
            if left == 0 {
                scan.incomplete(
                    ScanIncompleteReason::new(ScanReasonCode::FolderBudgetExceeded)
                        .at(relative)
                        .max(l0_scan::MAX_TOTAL_BYTES),
                );
                break;
            }
            let limit = per_file.min(left);
            match read_skill_file(root, &folder.join(&relative), limit) {
                Some(bytes) => {
                    if limit < per_file && bytes.len() == limit {
                        scan.incomplete(
                            ScanIncompleteReason::new(ScanReasonCode::FolderFilePartial)
                                .at(relative.as_str())
                                .max(l0_scan::MAX_TOTAL_BYTES),
                        );
                    }
                    left = left.saturating_sub(bytes.len());
                    files.push((relative, bytes));
                }
                None => scan.incomplete(
                    ScanIncompleteReason::new(ScanReasonCode::FileUnreadable).at(relative),
                ),
            }
        }
    }
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut absorb = |name: &str, bytes: &[u8]| {
        for part in [name.as_bytes(), bytes] {
            sha2::Digest::update(&mut hasher, (part.len() as u64).to_be_bytes());
            sha2::Digest::update(&mut hasher, part);
        }
    };
    absorb("SKILL.md", &skill_md);
    for (name, bytes) in &files {
        absorb(name, bytes);
    }
    let hash: String = sha2::Digest::finalize(hasher)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let content = cached_report(format!("folder:{hash}"), || {
        let borrowed: Vec<SkillFile<'_>> = files
            .iter()
            .map(|(path, bytes)| SkillFile { path, bytes })
            .collect();
        let mut content = Scan::new();
        l0_scan::scan_skill(&mut content, &skill_md, &borrowed);
        content.finish()
    });
    status(hash, l0_scan::merge_reports(scan.finish(), content))
}

/// What [`all_skill_statuses`] reads from the database.
type SkillSources = (Vec<Project>, HashMap<String, Vec<SkillReference>>);

fn skill_sources(conn: &Connection) -> anyhow::Result<SkillSources> {
    let mut references: HashMap<String, Vec<SkillReference>> = HashMap::new();
    for reference in db::project_skill_references::list_all(conn)? {
        references
            .entry(reference.project_id.clone())
            .or_default()
            .push(reference);
    }
    Ok((db::projects::list_projects(conn)?, references))
}

/// Every skill a person can see: the catalog, then what each project's
/// repository holds.
fn all_skill_statuses((projects, references): SkillSources) -> Vec<SkillSecurityStatus> {
    let skills = crate::core::skills::list_all_skills();
    let mut statuses: Vec<SkillSecurityStatus> = skills.iter().map(catalog_skill_status).collect();
    let catalog = crate::core::repository_skills::catalog_ids_by_slug_of(&skills);
    for project in projects {
        let root = crate::core::scanner::resolve_host_path(&project.path);
        let root = root.as_path();
        let used = crate::core::repository_skills::project_used_skills(
            &project.id,
            root,
            references.get(&project.id).map_or(&[], Vec::as_slice),
            &catalog,
        );
        statuses.extend(used.iter().map(|used| repository_skill_status(root, used)));
    }
    statuses
}

/// GET /api/skills/security — the status of every skill. Not a bridge route:
/// an agent reads one skill's status with `skill_get`. The files are read
/// and scanned after the database connection is given back.
pub async fn skills_security(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<Vec<SkillSecurityStatus>>> {
    let for_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let sources = match state.db.with_read_conn(skill_sources).await {
        Ok(sources) => sources,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SkillScanRead,
                format!("DB error: {error}"),
            ))
        }
    };
    match tokio::task::spawn_blocking(move || all_skill_statuses(sources)).await {
        Ok(mut statuses) => {
            if for_agent {
                for status in &mut statuses {
                    withhold_payloads(&mut status.report);
                }
            }
            Json(ApiResponse::ok(statuses))
        }
        Err(_) => Json(ApiResponse::err_coded(
            ApiErrorCode::SkillScanIncomplete,
            "the scan did not finish",
        )),
    }
}

#[derive(serde::Deserialize, Default)]
pub struct SkillVersionQuery {
    #[serde(default)]
    pub version: Option<u32>,
}

/// The status of one catalog skill, or of one of its versions.
pub fn skill_status(id: &str, version: Option<u32>) -> Result<SkillSecurityStatus, String> {
    match version {
        Some(index) => pinned_skill_status(&format!("{id}@{index}"))
            .ok_or_else(|| format!("skill `{id}` has no version {index}")),
        None => crate::core::skills::get_skill(id)
            .map(|skill| catalog_skill_status(&skill))
            .ok_or_else(|| format!("skill `{id}` not found")),
    }
}

/// GET /api/skills/{id}/security?version=N — one skill's status; with
/// `version`, that stored version of a custom skill. An agent (a bridge
/// token or the agent marker) gets the findings without their payloads.
pub async fn skill_security(
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SkillVersionQuery>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<SkillSecurityStatus>> {
    let for_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let status = tokio::task::spawn_blocking(move || skill_status(&id, query.version)).await;
    match status {
        Ok(Ok(mut status)) => {
            if for_agent {
                withhold_payloads(&mut status.report);
            }
            Json(ApiResponse::ok(status))
        }
        Ok(Err(error)) => Json(ApiResponse::err_coded(ApiErrorCode::SkillScanRead, error)),
        Err(_) => Json(ApiResponse::err_coded(
            ApiErrorCode::SkillScanIncomplete,
            "the scan did not finish",
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "security_scan_test.rs"]
mod tests;
