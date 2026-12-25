//! KT-1777 — a task worker whose provider is unreachable is parked as a network
//! OUTAGE, not failed.
//!
//! Only the CLI's own transport report is read ([`claude_transport_failure`],
//! [`codex_transport_failure`]), never its tool traces, its stderr transcript or
//! the model's text; and a report stops the worker only once a probe of the
//! worker's endpoint fails too. A parked execution holds the queued workers of
//! its endpoint alone and resumes when that endpoint answers, or after a bounded
//! wait. The parking, the notices and the resumes live with the dispatch runtime;
//! this module owns the classifiers, the probe and the runtime memory.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Between two probes of one endpoint while executions are parked on it.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(60);

/// One probe, DNS included, must finish within this.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Between two probes of one running worker that keeps reporting failures.
pub const RUN_PROBE_INTERVAL: Duration = Duration::from_secs(15);

/// A transport report that lasts this long stops a worker whose endpoint cannot
/// be probed: Codex retries without end, Claude Code for ~140 s.
pub const SIGNAL_PERSISTS: Duration = Duration::from_secs(2 * 60);

/// First wait of an execution whose endpoint cannot be probed; it doubles per
/// outage the execution waits out.
pub const UNPROBEABLE_BACKOFF_START: Duration = Duration::from_secs(5 * 60);

/// No hold lasts longer than this: the execution is resumed whatever the probe
/// says, or handed to a person when its resume is refused.
pub const MAX_HOLD: Duration = Duration::from_secs(30 * 60);

/// A park this soon after a resume a reachable probe decided means the probe and
/// the CLI do not see the same endpoint: that execution waits on the backoff.
pub const REPARK_WINDOW: Duration = Duration::from_secs(10 * 60);

/// The parks of one outage arrive within seconds; the room's notice waits this
/// long to name them all.
pub const PARK_NOTICE_DEBOUNCE: Duration = Duration::from_secs(20);

/// How far a dispatcher scan moves a held worker dispatch out of the due
/// window; it is due again at most this long after its endpoint stops being held.
pub const HELD_DISPATCH_DEFERRAL: chrono::Duration = chrono::Duration::seconds(30);

/// A held dispatch is moved again only once it is due within this, so the
/// scans in between (every 25 ms when busy) stay read-only.
pub const HELD_DISPATCH_REDEFER: chrono::Duration = chrono::Duration::seconds(10);

/// Two transport reports further apart than this belong to two blips, not one
/// lasting failure. Captured retry gaps: Claude Code up to 35 s, Codex up to 63 s.
pub const SIGNAL_GAP: Duration = Duration::from_secs(90);

const REPORT_MAX_CHARS: usize = 300;

fn bounded(text: &str) -> String {
    let mut out: String = text.trim().chars().take(REPORT_MAX_CHARS).collect();
    if text.trim().chars().nth(REPORT_MAX_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// Claude Code's own report that its API request got no HTTP response, read from
/// its stream-json stdout: a `system/api_retry` frame whose `error_status` is
/// null, or the `result` it ends on (`terminal_reason: api_error`, no status).
/// Captured on 2.1.332 with the provider unreachable: the first retry frame
/// arrives ~50 ms after the request, ten retries over ~140 s, then
/// "API Error: Can't reach the API server — check your internet or DNS (ENOTFOUND)".
pub fn claude_transport_failure(line: &str) -> Option<String> {
    let json: Value = serde_json::from_str(line.trim()).ok()?;
    match json.get("type").and_then(Value::as_str)? {
        "system"
            if json.get("subtype").and_then(Value::as_str) == Some("api_retry")
                && json.get("error_status").is_some_and(Value::is_null) =>
        {
            Some(format!(
                "Claude Code API retry {}/{} without an HTTP response ({})",
                json.get("attempt").and_then(Value::as_u64).unwrap_or(0),
                json.get("max_retries").and_then(Value::as_u64).unwrap_or(0),
                bounded(
                    json.get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                ),
            ))
        }
        "result"
            if json.get("is_error").and_then(Value::as_bool) == Some(true)
                && json.get("api_error_status").is_none_or(Value::is_null)
                && json.get("terminal_reason").and_then(Value::as_str) == Some("api_error") =>
        {
            Some(bounded(
                json.get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("Claude Code API error without an HTTP response"),
            ))
        }
        _ => None,
    }
}

/// Wordings of a request that never reached the provider (no HTTP status).
const CODEX_TRANSPORT_WORDS: &[&str] = &[
    "waiting for network",
    "connection refused",
    "connection failed",
    "connection reset",
    "error sending request",
    "dns error",
    "failed to lookup address",
    "timed out",
];

/// Codex's own report, read from its `--json` stdout, that its request did not
/// reach the provider: a top-level `error` or `turn.failed` frame naming a
/// connection failure, never one carrying an HTTP status. Captured on 0.167.2:
/// `Reconnecting... waiting for network (Connection failed: error sending
/// request)` from ~4 s, retried without end.
pub fn codex_transport_failure(line: &str) -> Option<String> {
    let json: Value = serde_json::from_str(line.trim()).ok()?;
    let message = match json.get("type").and_then(Value::as_str)? {
        "error" => json.get("message").and_then(Value::as_str)?,
        "turn.failed" => json.pointer("/error/message").and_then(Value::as_str)?,
        _ => return None,
    };
    let lower = message.to_ascii_lowercase();
    if lower.contains("unexpected status") {
        return None;
    }
    CODEX_TRANSPORT_WORDS
        .iter()
        .any(|word| lower.contains(word))
        .then(|| bounded(message))
}

/// The CLI's transport reports for one run, from its adapter or its stream to
/// the run's consumer. Only the latest report is kept.
#[derive(Clone, Default)]
pub struct TransportSignal(Arc<SignalState>);

#[derive(Default)]
struct SignalState {
    notify: tokio::sync::Notify,
    last: Mutex<Option<String>>,
}

impl TransportSignal {
    pub fn report(&self, report: String) {
        *self
            .0
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(report);
        self.0.notify.notify_one();
    }

    /// The next report (one reported before this call counts).
    pub async fn next(&self) -> String {
        loop {
            self.0.notify.notified().await;
            if let Some(report) = self.last() {
                return report;
            }
        }
    }

    pub fn last(&self) -> Option<String> {
        self.0
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// How long the CLI's transport failure has lasted, from its reports alone.
#[derive(Debug, Default)]
pub struct ReportRun {
    first: Option<Instant>,
    last: Option<Instant>,
}

impl ReportRun {
    /// Notes a report at `now` and returns how long the failure has lasted; a
    /// silence over [`SIGNAL_GAP`] since the previous report starts a new one.
    pub fn note(&mut self, now: Instant) -> Duration {
        if self
            .last
            .is_none_or(|last| now.saturating_duration_since(last) > SIGNAL_GAP)
        {
            self.first = Some(now);
        }
        self.last = Some(now);
        now.saturating_duration_since(self.first.unwrap_or(now))
    }
}

/// Aborts the watcher task it holds when dropped, however its run ends.
pub struct WatcherGuard(pub tokio::task::JoinHandle<()>);

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Where a provider is probed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl Endpoint {
    fn new(host: &str, port: u16, tls: bool) -> Self {
        Self {
            host: host.to_string(),
            port,
            tls,
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

/// The endpoint of a URL, the scheme's default port when it has none.
pub(crate) fn endpoint_of_url(url: &str) -> Option<Endpoint> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let tls = matches!(parsed.scheme(), "https" | "wss");
    Some(Endpoint::new(host, parsed.port_or_known_default()?, tls))
}

fn flag_set(value: Option<String>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    })
}

/// Where a CLI task worker's provider answers, from the environment Kronn
/// launches it with. Only Claude Code and Codex run as CLI task workers, and only
/// their adapters report transport failures. `None` when it cannot be known.
pub fn endpoint_for_agent(
    agent_type: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<Endpoint> {
    match agent_type {
        "ClaudeCode" => {
            // Bedrock or Vertex: a cloud endpoint per region, not probed.
            if flag_set(env("CLAUDE_CODE_USE_BEDROCK")) || flag_set(env("CLAUDE_CODE_USE_VERTEX")) {
                return None;
            }
            match env("ANTHROPIC_BASE_URL").filter(|url| !url.trim().is_empty()) {
                Some(url) => endpoint_of_url(&url),
                None => Some(Endpoint::new("api.anthropic.com", 443, true)),
            }
        }
        // Codex 0.167.2 ignored OPENAI_BASE_URL (captured: it still called
        // api.openai.com) and a worker runs with --ignore-user-config.
        "Codex" => Some(Endpoint::new("api.openai.com", 443, true)),
        _ => None,
    }
}

/// How a probe reaches its endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Direct,
    /// An HTTP proxy to CONNECT through.
    HttpProxy(String, u16),
    /// A route the probe cannot take (SOCKS, TLS or authenticated proxy, a
    /// plain-http endpoint behind a proxy): a direct connect would prove nothing.
    Unprobeable,
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn cidr_contains(network: IpAddr, prefix: u8, address: IpAddr) -> bool {
    match (network, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) if prefix <= 32 => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            u32::from(network) & mask == u32::from(address) & mask
        }
        (IpAddr::V6(network), IpAddr::V6(address)) if prefix <= 128 => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            u128::from(network) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}

/// The host part of a NO_PROXY entry: `[v6]:port`, `host:port`, a bare IPv6.
fn no_proxy_host(entry: &str) -> &str {
    if let Some(rest) = entry.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    if entry.matches(':').count() == 1 {
        return entry.split(':').next().unwrap_or("");
    }
    entry
}

fn no_proxy_matches(host: &str, no_proxy: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let address = host.parse::<IpAddr>().ok();
    no_proxy
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            if entry == "*" {
                return true;
            }
            // A CIDR matches an address only; against a name it is ignored.
            if let Some((network, prefix)) = entry.split_once('/') {
                return match (address, network.parse::<IpAddr>(), prefix.parse::<u8>()) {
                    (Some(address), Ok(network), Ok(prefix)) => {
                        cidr_contains(network, prefix, address)
                    }
                    _ => false,
                };
            }
            let entry = no_proxy_host(entry)
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .to_ascii_lowercase();
            if let Ok(entry_address) = entry.parse::<IpAddr>() {
                return address == Some(entry_address);
            }
            !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}")))
        })
}

/// The route to `endpoint`, from the proxy environment the CLIs themselves read
/// (`HTTPS_PROXY` for TLS, `HTTP_PROXY` otherwise, then `ALL_PROXY`, minus
/// `NO_PROXY`). `env` looks a variable up by name.
pub fn route_for(endpoint: &Endpoint, env: &dyn Fn(&str) -> Option<String>) -> Route {
    let lookup = |upper: &str| {
        env(upper)
            .or_else(|| env(&upper.to_ascii_lowercase()))
            .filter(|value| !value.trim().is_empty())
    };
    if is_loopback_host(&endpoint.host)
        || lookup("NO_PROXY").is_some_and(|list| no_proxy_matches(&endpoint.host, &list))
    {
        return Route::Direct;
    }
    let scheme_proxy = if endpoint.tls {
        lookup("HTTPS_PROXY")
    } else {
        lookup("HTTP_PROXY")
    };
    let Some(proxy) = scheme_proxy.or_else(|| lookup("ALL_PROXY")) else {
        return Route::Direct;
    };
    // A plain-http endpoint goes through the proxy as a forwarded request, which
    // a CONNECT does not prove.
    if !endpoint.tls {
        return Route::Unprobeable;
    }
    let proxy = proxy.trim();
    let with_scheme = if proxy.contains("://") {
        proxy.to_string()
    } else {
        format!("http://{proxy}")
    };
    let Ok(parsed) = reqwest::Url::parse(&with_scheme) else {
        return Route::Unprobeable;
    };
    if parsed.scheme() != "http" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Route::Unprobeable;
    }
    match (parsed.host_str(), parsed.port_or_known_default()) {
        (Some(proxy_host), Some(port)) => Route::HttpProxy(
            proxy_host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string(),
            port,
        ),
        _ => Route::Unprobeable,
    }
}

/// What a probe learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    Reachable,
    Unreachable,
    /// The endpoint cannot be probed from here.
    Unprobeable,
}

/// Whether any resolved address of `host:port` accepts a connection; all are
/// tried at once so one dead address family cannot eat the whole timeout.
async fn connect_any(host: &str, port: u16) -> bool {
    let Ok(addresses) = tokio::net::lookup_host((host, port)).await else {
        return false;
    };
    let attempts: Vec<_> = addresses
        .map(|address| Box::pin(tokio::net::TcpStream::connect(address)))
        .collect();
    if attempts.is_empty() {
        return false;
    }
    futures::future::select_ok(attempts).await.is_ok()
}

async fn connect_through(proxy_host: &str, proxy_port: u16, endpoint: &Endpoint) -> ProbeOutcome {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(mut stream) = tokio::net::TcpStream::connect((proxy_host, proxy_port)).await else {
        return ProbeOutcome::Unreachable;
    };
    let authority = endpoint.to_string();
    let request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n");
    if stream.write_all(request.as_bytes()).await.is_err() {
        return ProbeOutcome::Unreachable;
    }
    let mut buffer = [0u8; 64];
    let Ok(read) = stream.read(&mut buffer).await else {
        return ProbeOutcome::Unreachable;
    };
    let status = String::from_utf8_lossy(&buffer[..read]);
    match status.split_whitespace().nth(1) {
        Some(code) if code.starts_with('2') => ProbeOutcome::Reachable,
        // The proxy wants credentials the probe does not hold.
        Some("407") => ProbeOutcome::Unprobeable,
        _ => ProbeOutcome::Unreachable,
    }
}

/// Whether `endpoint` answers on `route`: DNS then a TCP connect, or a CONNECT
/// the proxy accepts, all within [`PROBE_TIMEOUT`].
pub async fn probe_endpoint(endpoint: &Endpoint, route: &Route) -> ProbeOutcome {
    let attempt = async {
        match route {
            Route::Unprobeable => ProbeOutcome::Unprobeable,
            Route::Direct => {
                if connect_any(&endpoint.host, endpoint.port).await {
                    ProbeOutcome::Reachable
                } else {
                    ProbeOutcome::Unreachable
                }
            }
            Route::HttpProxy(host, port) => connect_through(host, *port, endpoint).await,
        }
    };
    tokio::time::timeout(PROBE_TIMEOUT, attempt)
        .await
        .unwrap_or(ProbeOutcome::Unreachable)
}

/// The wait of an unprobeable execution before its `step`-th outage resumes it:
/// 5 min, doubling, capped at [`MAX_HOLD`].
pub fn unprobeable_backoff(step: u32) -> Duration {
    UNPROBEABLE_BACKOFF_START
        .saturating_mul(2u32.saturating_pow(step.min(8)))
        .min(MAX_HOLD)
}

/// Why a parked execution is resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeCause {
    /// Its endpoint answered a probe.
    Reachable,
    /// Its endpoint cannot be probed (or its probe is not trusted): the backoff ran out.
    Backoff(Duration),
    /// Its endpoint still fails: the hold reached [`MAX_HOLD`].
    Cap,
}

/// Whether a parked execution resumes now, given how long it has been held, how
/// many outages it already waited out on the backoff, and its endpoint's latest
/// probe (`None` when never probed).
pub(crate) fn resume_cause(
    held: Duration,
    step: u32,
    probe: Option<ProbeOutcome>,
) -> Option<ResumeCause> {
    match probe {
        Some(ProbeOutcome::Reachable) => Some(ResumeCause::Reachable),
        Some(ProbeOutcome::Unprobeable) => {
            let wait = unprobeable_backoff(step);
            (held >= wait).then_some(ResumeCause::Backoff(wait))
        }
        Some(ProbeOutcome::Unreachable) | None => (held >= MAX_HOLD).then_some(ResumeCause::Cap),
    }
}

/// A probe the runtime runs instead of the network (tests).
pub type ProbeFn =
    dyn Fn(Endpoint) -> futures::future::BoxFuture<'static, ProbeOutcome> + Send + Sync;

/// What the runtime remembers of one execution parked for an outage.
#[derive(Debug, Clone, Default)]
pub struct HeldExecution {
    pub agent_type: Option<String>,
    pub endpoint: Option<Endpoint>,
    pub parent_room: String,
    /// Set on every park; `None` once resumed.
    pub held_since: Option<Instant>,
    /// Outages this execution already waited out on the backoff.
    pub backoff_step: u32,
    /// Its probe answered while its CLI could not reach the provider.
    pub distrust_probe: bool,
    pub resumed_on_reachable_at: Option<Instant>,
    /// Named in its room's park notice.
    pub announced: bool,
    pub last_failed_resume: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
struct EndpointState {
    outcome: ProbeOutcome,
    at: Instant,
}

/// The runtime's memory of the outages in progress, one per backend.
#[derive(Default)]
pub struct OutageMemory {
    held: Mutex<HashMap<String, HeldExecution>>,
    endpoints: Mutex<HashMap<Endpoint, EndpointState>>,
    announced_rooms: Mutex<HashSet<String>>,
    probe_override: Mutex<Option<Arc<ProbeFn>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl OutageMemory {
    /// Probes through `probe` instead of the network.
    pub fn set_probe(&self, probe: Arc<ProbeFn>) {
        *lock(&self.probe_override) = Some(probe);
    }

    /// Probes `endpoint` and remembers the answer as of `at`.
    pub async fn probe(&self, endpoint: &Endpoint, at: Instant) -> ProbeOutcome {
        let probe = lock(&self.probe_override).clone();
        let outcome = match probe {
            Some(probe) => probe(endpoint.clone()).await,
            None => {
                let route = route_for(endpoint, &crate::core::child_env::parent_var_string);
                probe_endpoint(endpoint, &route).await
            }
        };
        // Probes started earlier but finished later never overwrite a newer one.
        let mut endpoints = lock(&self.endpoints);
        if endpoints.get(endpoint).is_none_or(|state| state.at <= at) {
            endpoints.insert(endpoint.clone(), EndpointState { outcome, at });
        }
        outcome
    }

    pub fn latest_probe(&self, endpoint: &Endpoint) -> Option<ProbeOutcome> {
        lock(&self.endpoints)
            .get(endpoint)
            .map(|state| state.outcome)
    }

    /// The endpoints of the held executions whose last probe is older than
    /// [`PROBE_INTERVAL`] (or that were never probed), each once.
    pub fn due_endpoints(&self, now: Instant) -> Vec<Endpoint> {
        // Never two of these locks at once: each is copied out first.
        let endpoints = lock(&self.endpoints).clone();
        let mut due: Vec<Endpoint> = Vec::new();
        for held in lock(&self.held).values() {
            let Some(endpoint) = held.endpoint.as_ref().filter(|_| held.held_since.is_some())
            else {
                continue;
            };
            let stale = endpoints
                .get(endpoint)
                .is_none_or(|state| now.saturating_duration_since(state.at) >= PROBE_INTERVAL);
            if stale && !due.contains(endpoint) {
                due.push(endpoint.clone());
            }
        }
        due
    }

    /// An execution parked at `now`: its hold restarts, and a park soon after a
    /// resume its probe decided moves it to the backoff.
    pub fn mark_parked(
        &self,
        execution_id: &str,
        agent_type: Option<String>,
        parent_room: &str,
        now: Instant,
    ) {
        let endpoint = agent_type.as_deref().and_then(|agent| {
            endpoint_for_agent(agent, &crate::core::child_env::parent_var_string)
        });
        let mut held = lock(&self.held);
        let entry = held.entry(execution_id.to_string()).or_default();
        if entry
            .resumed_on_reachable_at
            .is_some_and(|resumed| now.saturating_duration_since(resumed) < REPARK_WINDOW)
        {
            entry.distrust_probe = true;
        }
        entry.agent_type = agent_type;
        entry.endpoint = endpoint;
        entry.parent_room = parent_room.to_string();
        entry.held_since = Some(now);
        entry.announced = false;
        entry.last_failed_resume = None;
    }

    /// Aligns the memory on the executions parked in the database: one found
    /// there only (a restart, a park on another path) is held from `now`; one no
    /// longer parked is released; entries past any use are dropped.
    pub fn sync_parked(&self, parked: &[(String, Option<String>, String)], now: Instant) {
        let parked_ids: HashSet<&str> = parked.iter().map(|(id, _, _)| id.as_str()).collect();
        let missing: Vec<_> = {
            let held = lock(&self.held);
            parked
                .iter()
                .filter(|(id, _, _)| held.get(id).is_none_or(|entry| entry.held_since.is_none()))
                .cloned()
                .collect()
        };
        for (id, agent, room) in missing {
            self.mark_parked(&id, agent, &room, now);
        }
        let (rooms, endpoints) = {
            let mut held = lock(&self.held);
            for (id, entry) in held.iter_mut() {
                if !parked_ids.contains(id.as_str()) {
                    entry.held_since = None;
                }
            }
            held.retain(|id, entry| {
                parked_ids.contains(id.as_str())
                    || entry.resumed_on_reachable_at.is_some_and(|resumed| {
                        now.saturating_duration_since(resumed) < REPARK_WINDOW
                    })
            });
            let rooms: HashSet<String> = held
                .values()
                .filter(|entry| entry.held_since.is_some())
                .map(|entry| entry.parent_room.clone())
                .collect();
            let endpoints: HashSet<Endpoint> = held
                .values()
                .filter_map(|entry| entry.endpoint.clone())
                .collect();
            (rooms, endpoints)
        };
        lock(&self.announced_rooms).retain(|room| rooms.contains(room));
        lock(&self.endpoints).retain(|endpoint, _| endpoints.contains(endpoint));
    }

    pub fn held(&self, execution_id: &str) -> Option<HeldExecution> {
        lock(&self.held).get(execution_id).cloned()
    }

    /// Why `execution_id` resumes now, if it does. A resume refused less than a
    /// probe interval ago is not tried again yet.
    pub fn resume_due(&self, execution_id: &str, now: Instant) -> Option<ResumeCause> {
        let held = self.held(execution_id)?;
        let since = held.held_since?;
        if held
            .last_failed_resume
            .is_some_and(|failed| now.saturating_duration_since(failed) < PROBE_INTERVAL)
        {
            return None;
        }
        let probe = if held.distrust_probe || held.endpoint.is_none() {
            Some(ProbeOutcome::Unprobeable)
        } else {
            held.endpoint
                .as_ref()
                .and_then(|endpoint| self.latest_probe(endpoint))
        };
        resume_cause(
            now.saturating_duration_since(since),
            held.backoff_step,
            probe,
        )
    }

    pub fn held_for(&self, execution_id: &str, now: Instant) -> Duration {
        self.held(execution_id)
            .and_then(|held| held.held_since)
            .map(|since| now.saturating_duration_since(since))
            .unwrap_or_default()
    }

    pub fn resumed(&self, execution_id: &str, cause: ResumeCause, now: Instant) {
        if let Some(entry) = lock(&self.held).get_mut(execution_id) {
            entry.held_since = None;
            entry.last_failed_resume = None;
            match cause {
                ResumeCause::Reachable => entry.resumed_on_reachable_at = Some(now),
                ResumeCause::Backoff(_) | ResumeCause::Cap => entry.backoff_step += 1,
            }
        }
    }

    pub fn resume_refused(&self, execution_id: &str, now: Instant) {
        if let Some(entry) = lock(&self.held).get_mut(execution_id) {
            entry.last_failed_resume = Some(now);
        }
    }

    pub fn released(&self, execution_id: &str) {
        lock(&self.held).remove(execution_id);
    }

    /// The rooms whose park notice is due: a held execution not named yet, parked
    /// at least [`PARK_NOTICE_DEBOUNCE`] ago, in a room not told of this outage.
    pub fn rooms_to_announce(&self, now: Instant) -> Vec<String> {
        let announced = lock(&self.announced_rooms).clone();
        let mut rooms = Vec::new();
        for held in lock(&self.held).values() {
            let Some(since) = held.held_since else {
                continue;
            };
            if !held.announced
                && now.saturating_duration_since(since) >= PARK_NOTICE_DEBOUNCE
                && !announced.contains(&held.parent_room)
                && !rooms.contains(&held.parent_room)
            {
                rooms.push(held.parent_room.clone());
            }
        }
        rooms
    }

    /// The room's notice named every execution held in it.
    pub fn announced(&self, room: &str) {
        lock(&self.announced_rooms).insert(room.to_string());
        for held in lock(&self.held).values_mut() {
            if held.parent_room == room && held.held_since.is_some() {
                held.announced = true;
            }
        }
    }

    /// The task workers' agents whose endpoint the latest probe found
    /// unreachable while an execution is parked on it: their queued launches wait.
    pub fn held_agents(&self) -> Vec<String> {
        let endpoints = lock(&self.endpoints).clone();
        let mut agents: Vec<String> = lock(&self.held)
            .values()
            .filter(|held| held.held_since.is_some())
            .filter(|held| {
                held.endpoint.as_ref().is_some_and(|endpoint| {
                    endpoints
                        .get(endpoint)
                        .is_some_and(|state| state.outcome == ProbeOutcome::Unreachable)
                })
            })
            .filter_map(|held| held.agent_type.clone())
            .collect();
        agents.sort();
        agents.dedup();
        agents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETRY: &str = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":519,"error_status":null,"error":"unknown","session_id":"s"}"#;
    const GAVE_UP: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":null,"terminal_reason":"api_error","result":"API Error: Can't reach the API server — check your internet or DNS (ENOTFOUND)"}"#;
    const CODEX_WAITING: &str = r#"{"type":"error","message":"Reconnecting... waiting for network (Connection failed: error sending request)"}"#;
    const CODEX_REFUSED: &str = r#"{"type":"error","message":"Reconnecting... 2/5 (stream disconnected before completion: Connection refused (os error 61))"}"#;

    #[test]
    fn the_captured_claude_frames_are_transport_failures() {
        assert!(claude_transport_failure(RETRY)
            .is_some_and(|report| report.contains("retry 1/10 without an HTTP response")));
        assert!(
            claude_transport_failure(GAVE_UP).is_some_and(|report| report.contains("ENOTFOUND"))
        );
    }

    #[test]
    fn claude_frames_with_a_status_or_from_the_model_are_not() {
        // A 529 retry got an answer: the provider is reachable.
        assert!(claude_transport_failure(
            r#"{"type":"system","subtype":"api_retry","attempt":1,"error_status":529,"error":"overloaded"}"#
        )
        .is_none());
        // Prose quoting the wordings, in any frame the model or a tool writes.
        for line in [
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"getaddrinfo ENOTFOUND api.anthropic.com"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"curl x || echo network error ECONNREFUSED"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"connect ECONNREFUSED 127.0.0.1:5432"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":true,"result":"The test fails with ENOTFOUND"}"#,
            "API Error: Can't reach the API server (ENOTFOUND)",
        ] {
            assert!(claude_transport_failure(line).is_none(), "{line}");
        }
    }

    #[test]
    fn the_captured_codex_frames_are_transport_failures_and_an_http_status_is_not() {
        assert!(codex_transport_failure(CODEX_WAITING).is_some());
        assert!(codex_transport_failure(CODEX_REFUSED).is_some());
        assert!(codex_transport_failure(
            r#"{"type":"error","message":"Reconnecting... 2/5 (unexpected status 401 Unauthorized: Incorrect API key provided)"}"#
        )
        .is_none());
        // A command's output and the model's message are items, never frames.
        for line in [
            r#"{"type":"item.completed","item":{"type":"command_execution","command":"curl x","aggregated_output":"Connection refused","exit_code":7}}"#,
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"waiting for network: connection refused"}}"#,
            "ERROR: Reconnecting... waiting for network",
        ] {
            assert!(codex_transport_failure(line).is_none(), "{line}");
        }
    }

    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn the_route_follows_the_proxy_environment_the_clis_read() {
        let api = Endpoint::new("api.openai.com", 443, true);
        assert_eq!(route_for(&api, &env_of(&[])), Route::Direct);
        assert_eq!(
            route_for(
                &api,
                &env_of(&[("HTTPS_PROXY", "http://proxy.example.test:3128")])
            ),
            Route::HttpProxy("proxy.example.test".into(), 3128)
        );
        assert_eq!(
            route_for(&api, &env_of(&[("all_proxy", "proxy.example.test:8080")])),
            Route::HttpProxy("proxy.example.test".into(), 8080)
        );
        assert_eq!(
            route_for(&api, &env_of(&[("HTTPS_PROXY", "http://[fd00::1]:3128")])),
            Route::HttpProxy("fd00::1".into(), 3128)
        );
        assert_eq!(
            route_for(
                &api,
                &env_of(&[
                    ("HTTPS_PROXY", "http://proxy.example.test:3128"),
                    ("NO_PROXY", "localhost,.openai.com")
                ])
            ),
            Route::Direct
        );
        for refused in [
            "socks5://proxy.example.test:1080",
            "http://user:pw@proxy.example.test:3128",
        ] {
            assert_eq!(
                route_for(&api, &env_of(&[("ALL_PROXY", refused)])),
                Route::Unprobeable
            );
        }
        // HTTP_PROXY is not the route of a TLS endpoint, HTTPS_PROXY not that of
        // a plain one; a plain endpoint behind a proxy cannot be proved.
        assert_eq!(
            route_for(
                &api,
                &env_of(&[("HTTP_PROXY", "http://proxy.example.test:3128")])
            ),
            Route::Direct
        );
        let plain = Endpoint::new("gpu-box", 11434, false);
        assert_eq!(
            route_for(
                &plain,
                &env_of(&[("HTTPS_PROXY", "http://proxy.example.test:3128")])
            ),
            Route::Direct
        );
        assert_eq!(
            route_for(
                &plain,
                &env_of(&[("HTTP_PROXY", "http://proxy.example.test:3128")])
            ),
            Route::Unprobeable
        );
        assert_eq!(
            route_for(
                &Endpoint::new("127.0.0.1", 443, true),
                &env_of(&[("HTTPS_PROXY", "http://proxy.example.test:3128")])
            ),
            Route::Direct
        );
    }

    #[test]
    fn no_proxy_reads_ipv6_cidr_and_ports_and_ignores_what_it_cannot_apply() {
        assert!(no_proxy_matches("fd00::5", "fd00::/8"));
        assert!(no_proxy_matches("10.1.2.3", "10.0.0.0/8"));
        assert!(!no_proxy_matches("11.1.2.3", "10.0.0.0/8"));
        assert!(no_proxy_matches("fd00::5", "[fd00::5]:443"));
        assert!(no_proxy_matches("fd00::5", "fd00::5"));
        assert!(no_proxy_matches("api.openai.com", "openai.com:443"));
        assert!(no_proxy_matches("api.openai.com", "*.openai.com"));
        // A CIDR never matches a name, and garbage matches nothing.
        assert!(!no_proxy_matches("api.openai.com", "0.0.0.0/0"));
        assert!(!no_proxy_matches("api.openai.com", "/,[,::/x"));
        assert!(!no_proxy_matches("api.openai.com", "notopenai.com"));
    }

    #[test]
    fn each_worker_is_probed_on_the_endpoint_its_cli_calls() {
        let none = env_of(&[]);
        assert_eq!(
            endpoint_for_agent("ClaudeCode", &none),
            Some(Endpoint::new("api.anthropic.com", 443, true))
        );
        assert_eq!(
            endpoint_for_agent("Codex", &none),
            Some(Endpoint::new("api.openai.com", 443, true))
        );
        assert_eq!(
            endpoint_for_agent(
                "ClaudeCode",
                &env_of(&[(
                    "ANTHROPIC_BASE_URL",
                    "http://gateway.example.test:8080/anthropic"
                )])
            ),
            Some(Endpoint::new("gateway.example.test", 8080, false))
        );
        assert_eq!(
            endpoint_for_agent("ClaudeCode", &env_of(&[("CLAUDE_CODE_USE_BEDROCK", "1")])),
            None
        );
        assert_eq!(endpoint_for_agent("OpenCode", &none), None);
        assert_eq!(endpoint_for_agent("Ollama", &none), None);
        assert_eq!(
            Endpoint::new("fd00::1", 443, true).to_string(),
            "[fd00::1]:443"
        );
    }

    #[test]
    fn an_execution_resumes_on_an_answer_on_a_doubling_backoff_or_at_the_cap() {
        let minute = Duration::from_secs(60);
        assert_eq!(unprobeable_backoff(0), 5 * minute);
        assert_eq!(unprobeable_backoff(1), 10 * minute);
        assert_eq!(unprobeable_backoff(3), 30 * minute);
        assert_eq!(unprobeable_backoff(40), 30 * minute);
        let unprobeable = Some(ProbeOutcome::Unprobeable);
        assert_eq!(resume_cause(4 * minute, 0, unprobeable), None);
        assert_eq!(
            resume_cause(5 * minute, 0, unprobeable),
            Some(ResumeCause::Backoff(5 * minute))
        );
        assert_eq!(
            resume_cause(Duration::ZERO, 0, Some(ProbeOutcome::Reachable)),
            Some(ResumeCause::Reachable)
        );
        assert_eq!(
            resume_cause(29 * minute, 0, Some(ProbeOutcome::Unreachable)),
            None
        );
        assert_eq!(
            resume_cause(30 * minute, 0, Some(ProbeOutcome::Unreachable)),
            Some(ResumeCause::Cap)
        );
    }

    #[test]
    fn a_park_soon_after_a_reachable_resume_moves_that_execution_to_the_backoff() {
        let memory = OutageMemory::default();
        let t0 = Instant::now();
        // Codex: its endpoint never depends on this machine's environment.
        memory.mark_parked("e1", Some("Codex".into()), "room", t0);
        memory.resumed("e1", ResumeCause::Reachable, t0);
        memory.mark_parked(
            "e1",
            Some("Codex".into()),
            "room",
            t0 + Duration::from_secs(60),
        );
        assert!(memory.held("e1").unwrap().distrust_probe);
        // Its probe answering no longer resumes it at once.
        let endpoint = memory.held("e1").unwrap().endpoint.unwrap();
        lock(&memory.endpoints).insert(
            endpoint,
            EndpointState {
                outcome: ProbeOutcome::Reachable,
                at: t0,
            },
        );
        assert_eq!(memory.resume_due("e1", t0 + Duration::from_secs(61)), None);
        // A park long after the resume trusts the probe again.
        let other = OutageMemory::default();
        other.mark_parked("e2", Some("Codex".into()), "room", t0);
        other.resumed("e2", ResumeCause::Reachable, t0);
        other.mark_parked("e2", Some("Codex".into()), "room", t0 + REPARK_WINDOW);
        assert!(!other.held("e2").unwrap().distrust_probe);
    }

    #[test]
    fn a_silence_between_two_reports_starts_a_new_failure() {
        let t0 = Instant::now();
        let mut run = ReportRun::default();
        assert_eq!(run.note(t0), Duration::ZERO);
        // Two blips 3 min apart: the second starts over.
        assert_eq!(run.note(t0 + Duration::from_secs(180)), Duration::ZERO);
        // The captured Codex cadence (gaps up to 63 s) still lasts.
        let mut codex = ReportRun::default();
        let mut lasted = Duration::ZERO;
        for at in [3.8, 11.9, 25.0, 48.0, 90.8, 153.9] {
            lasted = codex.note(t0 + Duration::from_secs_f64(at));
        }
        assert!(lasted >= SIGNAL_PERSISTS, "{lasted:?}");
    }

    #[tokio::test]
    async fn an_older_probe_finishing_last_does_not_overwrite_a_newer_one() {
        let memory = OutageMemory::default();
        let endpoint = Endpoint::new("api.openai.com", 443, true);
        let t0 = Instant::now();
        memory.set_probe(Arc::new(|_| Box::pin(async { ProbeOutcome::Reachable })));
        memory.probe(&endpoint, t0 + Duration::from_secs(10)).await;
        memory.set_probe(Arc::new(|_| Box::pin(async { ProbeOutcome::Unreachable })));
        memory.probe(&endpoint, t0).await;
        assert_eq!(
            memory.latest_probe(&endpoint),
            Some(ProbeOutcome::Reachable)
        );
    }

    #[test]
    fn every_park_restarts_the_hold_and_released_executions_are_pruned() {
        let memory = OutageMemory::default();
        let t0 = Instant::now();
        memory.mark_parked("e1", Some("Codex".into()), "room", t0);
        memory.resumed("e1", ResumeCause::Cap, t0 + MAX_HOLD);
        let later = t0 + MAX_HOLD + Duration::from_secs(5);
        memory.mark_parked("e1", Some("Codex".into()), "room", later);
        assert_eq!(memory.held_for("e1", later), Duration::ZERO);
        assert_eq!(memory.held("e1").unwrap().backoff_step, 1);
        // Resumed outside the monitor (a person, a child-room wake) then parked
        // again before any tick: the hold still restarts.
        let again = later + Duration::from_secs(40 * 60);
        memory.mark_parked("e1", Some("Codex".into()), "room", again);
        assert_eq!(memory.held_for("e1", again), Duration::ZERO);
        // No longer parked in the database: released, then forgotten.
        memory.sync_parked(&[], again);
        assert!(memory.held("e1").is_none());
    }
}
