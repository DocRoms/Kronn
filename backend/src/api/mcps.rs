use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rusqlite::{params, Connection};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::{timeout, Duration},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::security_scan::ToolsListing;
use crate::core::{cli_access_probe, mcp_scanner, plugin_launch, registry};
use crate::db;
use crate::models::*;
use crate::AppState;

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

/// KT-829 — `?dry_run=true` on `POST /api/mcps/refresh` previews the scan's
/// effect (counts only) without writing to the database or the filesystem.
#[derive(Deserialize)]
pub struct RescanQuery {
    #[serde(default)]
    pub dry_run: bool,
}

/// GET /api/mcps/registry?q=search
pub async fn list_registry(
    Query(params): Query<SearchQuery>,
) -> Json<ApiResponse<Vec<McpDefinition>>> {
    let results = match params.q {
        Some(q) if !q.is_empty() => registry::search(&q),
        _ => registry::builtin_registry(),
    };
    Json(ApiResponse::ok(results))
}

/// GET /api/mcps/registry/missing-runtimes — the catalogue plugins whose
/// programs are absent from this machine, so the add dialog warns first.
pub async fn missing_runtimes() -> Json<ApiResponse<Vec<McpMissingRuntime>>> {
    let path = crate::core::child_env::var_os("PATH");
    match tokio::task::spawn_blocking(move || missing_runtimes_on(path.as_deref())).await {
        Ok(missing) => Json(ApiResponse::ok(missing)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginCheckFailed,
            format!("Runtime check failed: {error}"),
        )),
    }
}

/// The catalogue plugins whose programs do not resolve on `path`, the way a
/// launch finds them: a PATH lookup only, never a shell or WSL (KT-2333).
fn missing_runtimes_on(path: Option<&std::ffi::OsStr>) -> Vec<McpMissingRuntime> {
    let mut present: std::collections::HashMap<String, bool> = Default::default();
    registry::builtin_registry()
        .iter()
        .filter_map(|definition| {
            let tools: Vec<String> = registry::required_programs(definition)
                .into_iter()
                .filter(|tool| {
                    !*present
                        .entry(tool.clone())
                        .or_insert_with(|| crate::core::contribution::resolves_on_path(tool, path))
                })
                .collect();
            (!tools.is_empty()).then(|| McpMissingRuntime {
                server_id: definition.id.clone(),
                tools,
            })
        })
        .collect()
}

/// GET /api/mcps — full overview: servers + configs (masked)
pub async fn overview(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<McpOverview>> {
    // At Accès complet every project's configs, still as an agent reads them (KT-2286).
    let bound: Option<Option<String>> = bridge
        .as_ref()
        .filter(|caller| !caller.0.full_access)
        .map(|caller| caller.0.project.clone());
    // A host-launched CLI has no bridge token but carries the marker: it is still an agent.
    let reader = if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        ScanReader::Agent
    } else {
        ScanReader::Person
    };
    match overview_for(&state, bound, reader).await {
        Ok(data) => Json(ApiResponse::ok(data)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// The overview as one caller may read it. `bound` is the project an agent
/// is held to (`Some(None)`: no project); `for_agent` leaves the decoded
/// payloads out of the security findings.
/// Who reads the overview's security statuses, if anyone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanReader {
    Person,
    /// Findings without payloads, drift with tool names only.
    Agent,
    /// The caller needs the lists only: no decrypting, no scan.
    Nobody,
}

pub async fn overview_for(
    state: &AppState,
    bound: Option<Option<String>>,
    reader: ScanReader,
) -> anyhow::Result<McpOverview> {
    let secret = state.config.read().await.encryption_secret.clone();
    let key = secret.clone();
    let scope = bound.clone();
    let (mut data, servers, in_reach, stored, env_rows) = state
        .db
        .with_read_conn(move |conn| {
            // One snapshot: the servers and the configs whose values mask
            // their descriptions are read together, as `refresh` reads them.
            let tx = conn.unchecked_transaction()?;
            let conn = &*tx;
            let servers = db::mcps::list_servers(conn)?;
            let mut configs = db::mcps::list_configs_display(conn, secret.as_deref())?;
            if let Some(secret) = &secret {
                attach_launch_reviews(conn, &mut configs, secret)?;
            }
            let projects = db::projects::list_projects(conn)?;
            let customized_contexts = build_customized_contexts(&configs, &projects);
            let incompatibilities = mcp_scanner::get_incompatibilities(&servers);

            // Compute incomplete configs (env_keys declared but values missing
            // or cipher unreadable). We do this against the FULL configs list
            // — `list_configs_display` returns masked configs which won't
            // decrypt; pull the raw configs separately.
            let raw_configs = db::mcps::list_configs(conn)?;
            let server_map: std::collections::HashMap<String, &crate::models::McpServer> =
                servers.iter().map(|s| (s.id.clone(), s)).collect();
            let incomplete_configs = if let Some(ref s) = secret {
                mcp_scanner::find_incomplete_configs(&raw_configs, &server_map, s)
            } else {
                Vec::new()
            };
            let name_clashes = mcp_scanner::name_clashes(&raw_configs, &server_map, &projects);

            let access_policies = db::api_access_policies::list(conn)?;
            // Decrypted off the connection, for a reader who is not the person.
            let env_rows: Vec<McpConfig> = if reader == ScanReader::Person {
                Vec::new()
            } else {
                raw_configs
                    .iter()
                    .filter(|config| !config.env_encrypted.is_empty())
                    .cloned()
                    .collect()
            };
            // A bound caller's statuses are computed over the configs it may
            // use only, so that no finding names a server of another project.
            let in_reach: Vec<McpConfig> = raw_configs
                .into_iter()
                .filter(|config| match &scope {
                    None => true,
                    Some(_) if config.is_global => true,
                    Some(Some(project)) => config.project_ids.iter().any(|id| id == project),
                    Some(None) => config.include_general,
                })
                .collect();
            let stored = db::mcp_tools_pins::list(conn)?;
            let overview = McpOverview {
                servers: servers.clone(),
                configs,
                customized_contexts,
                incompatibilities,
                incomplete_configs,
                access_policies,
                security: Vec::new(),
                name_clashes,
                internal_bridge_missing: mcp_scanner::internal_bridge_missing(),
                withheld_descriptions: Vec::new(),
            };
            tx.finish()?;
            Ok((overview, servers, in_reach, stored, env_rows))
        })
        .await?;
    // KT-2343: every reader, the owner included, reads launch arguments
    // masked; off the runtime, as the list can be long.
    let mut data = tokio::task::spawn_blocking(move || {
        let own = own_env_values(&data.servers, &env_rows, key.as_deref());
        mask_overview_args(&mut data, reader, &own);
        data
    })
    .await?;
    if reader == ScanReader::Nobody {
        if let Some(project) = bound {
            scope_overview(&mut data, project.as_deref());
        }
        return Ok(data);
    }
    let secret = state.config.read().await.encryption_secret.clone();
    // Decrypting and scanning launch settings is slow: never under a connection.
    let mut security = tokio::task::spawn_blocking(move || {
        super::security_scan::statuses_from(&stored, &servers, &in_reach, secret.as_deref())
    })
    .await?;
    if reader == ScanReader::Agent {
        for status in &mut security {
            super::security_scan::withhold_for_agent(status);
        }
    }
    data.security = security;
    if let Some(project) = bound {
        scope_overview(&mut data, project.as_deref());
    }
    Ok(data)
}

/// A plugin save judged against its stored row in the transaction that writes
/// it (KT-2342): `NeedsProof` wrote nothing and waits for the strong
/// confirmation, for a widening or a new launch (KT-2355).
pub(crate) enum Judged<T> {
    Saved(T),
    NeedsProof,
}

/// KT-1026: only a person grants or widens a plugin's reach. A bridge token is
/// refused on these routes, code or not, as it was before they asked for one.
#[allow(clippy::result_large_err)] // the refusal is the response
fn refuse_bridge(
    bridge: &Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> Result<(), Response> {
    if bridge.is_none() {
        return Ok(());
    }
    Err((
        StatusCode::FORBIDDEN,
        Json(ApiResponse::<()>::err_coded(
            ApiErrorCode::Validation,
            "Only a person changes a plugin's reach: a Kronn-launched agent's bridge token cannot",
        )),
    )
        .into_response())
}

/// A link to a project that does not exist is refused before the judge, so no
/// code is spent on a save the database then refuses (KT-2342).
fn require_projects(conn: &Connection, ids: &[String]) -> anyhow::Result<()> {
    let mut unknown = Vec::new();
    for id in ids {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )?;
        if !exists {
            unknown.push(id.clone());
        }
    }
    if !unknown.is_empty() {
        return Err(plugin_error(
            ApiErrorCode::PluginProjectMissing,
            projects_not_found(&unknown),
        ));
    }
    Ok(())
}

/// Names every id no project holds, on both link routes.
fn projects_not_found(unknown: &[String]) -> String {
    match unknown {
        [id] => format!("Project `{id}` not found"),
        ids => format!(
            "Projects {} not found",
            ids.iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `PUT /api/mcps/servers/{server_id}/access-policy` — set or remove a
/// plugin's agent access policy (KT-1026). Never a bridge route: only a person
/// grants or widens access. A widening asks for the strong confirmation once
/// one is enrolled (KT-2342).
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn set_access_policy(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<crate::models::SetApiAccessPolicyRequest>,
) -> Result<Json<ApiResponse<Option<crate::models::ApiAccessPolicy>>>, Response> {
    refuse_bridge(&bridge)?;
    let policy = match req.policy.map(crate::core::api_access::normalize_policy) {
        Some(Err(error)) => {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::PluginPolicyInvalid,
                error,
            )))
        }
        Some(Ok(policy)) => Some(policy),
        None => None,
    };
    let save = |proven: bool| {
        let (database, server_id, requested) =
            (state.db.clone(), server_id.clone(), policy.clone());
        async move {
            database
                .with_conn(move |conn| {
                    let servers = db::mcps::list_servers(conn)?;
                    let Some(server) = servers.iter().find(|s| s.id == server_id) else {
                        return Err(plugin_error(
                            ApiErrorCode::PluginServerMissing,
                            format!("plugin `{server_id}` not found"),
                        ));
                    };
                    if server.api_spec.is_none() {
                        return Err(plugin_error(
                            ApiErrorCode::PluginPolicyInvalid,
                            format!("plugin `{server_id}` has no API to restrict"),
                        ));
                    }
                    // An unreadable policy refuses every call: any request widens it,
                    // so the owner can still replace or remove it with the code.
                    let widens = match db::api_access_policies::get(conn, &server_id) {
                        Ok(stored) => crate::core::plugin_reach::policy_widens(
                            stored.as_ref(),
                            requested.as_ref(),
                        ),
                        Err(error) => {
                            tracing::warn!("{error}: judged a widening");
                            true
                        }
                    };
                    if !proven && widens {
                        return Ok(Judged::NeedsProof);
                    }
                    match &requested {
                        Some(policy) => db::api_access_policies::set(conn, &server_id, policy)?,
                        None => db::api_access_policies::delete(conn, &server_id)?,
                    }
                    Ok(Judged::Saved(()))
                })
                .await
        }
    };
    let result = match save(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            save(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Judged::Saved(())) => Ok(Json(ApiResponse::ok(policy))),
        Ok(Judged::NeedsProof) => Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Ok(Json(plugin_failure(&e, ApiErrorCode::PluginSaveFailed))),
    }
}

/// A bridge token's view of the overview: the configs its project may use
/// (same rule as `agent_api::config_visible_to`), only its own project named
/// on them, its own customised contexts, and the servers those configs or the
/// catalogue provide (never one detected in another project).
fn scope_overview(overview: &mut McpOverview, bound: Option<&str>) {
    // Clashes name other projects' plugins: a person's view only.
    overview.name_clashes.clear();
    overview.configs.retain(|config| {
        config.is_global
            || match bound {
                Some(project) => config.project_ids.iter().any(|id| id == project),
                None => config.include_general,
            }
    });
    for config in &mut overview.configs {
        let kept: Vec<(String, String)> = config
            .project_ids
            .iter()
            .zip(config.project_names.iter())
            .filter(|(id, _)| Some(id.as_str()) == bound)
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        config.project_ids = kept.iter().map(|(id, _)| id.clone()).collect();
        config.project_names = kept.into_iter().map(|(_, name)| name).collect();
    }
    let suffix = bound.map(|project| format!(":{project}"));
    overview.customized_contexts.retain(|context| {
        suffix
            .as_deref()
            .is_some_and(|suffix| context.ends_with(suffix))
    });
    let used: std::collections::HashSet<String> = overview
        .configs
        .iter()
        .map(|config| config.server_id.clone())
        .collect();
    overview.servers.retain(|server| {
        used.contains(&server.id) || !matches!(server.source, McpSource::Detected)
    });
    let servers: std::collections::HashSet<String> = overview
        .servers
        .iter()
        .map(|server| server.id.clone())
        .collect();
    overview
        .incompatibilities
        .retain(|incompatibility| servers.contains(&incompatibility.server_id));
    let configs: std::collections::HashSet<String> = overview
        .configs
        .iter()
        .map(|config| config.id.clone())
        .collect();
    overview
        .incomplete_configs
        .retain(|incomplete| configs.contains(&incomplete.config_id));
    overview
        .security
        .retain(|status| configs.contains(&status.config_id));
}

/// Above these a save is refused and the masker reads no further: every
/// argument past them is masked (KT-2343).
pub const MAX_LAUNCH_ARGS: usize = 256;
pub const MAX_LAUNCH_ARG_BYTES: usize = 64 * 1024;
/// An argument is read after the command and at most this many arguments
/// before it, within this many bytes, so a long list costs linear time.
const CONTEXT_ARGS: usize = 8;
const CONTEXT_BYTES: usize = 4 * 1024;
/// A command or an argument longer than this is never read: the whole list
/// is masked unread (fail closed, constant time).
const MAX_READ_ARG_BYTES: usize = 4 * 1024;
/// Words a header's value can open with before its credential.
const AUTH_SCHEMES: &[&str] = &["bearer", "basic", "token", "digest"];

/// Vendor prefixes the import preview masked on.
const KNOWN_TOKEN_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "github_pat_",
    "glpat-",
    "sk-",
    "xox",
    "AKIA",
    "eyJ",
];

/// Why a list of launch arguments cannot be stored, if it cannot.
pub(crate) fn launch_args_refusal(args: &[String]) -> Option<String> {
    if args.len() > MAX_LAUNCH_ARGS {
        return Some(format!(
            "a plugin launch takes at most {MAX_LAUNCH_ARGS} arguments"
        ));
    }
    if args.iter().map(String::len).sum::<usize>() > MAX_LAUNCH_ARG_BYTES {
        return Some(format!(
            "a plugin launch's arguments take at most {MAX_LAUNCH_ARG_BYTES} bytes"
        ));
    }
    None
}

/// Counts the bytes the masker hands to a reader, so that a test can prove
/// it stays linear in the argument list. Nothing outside tests.
#[inline]
fn mask_work(bytes: usize) {
    #[cfg(test)]
    MASK_WORK.with(|work| work.set(work.get().saturating_add(bytes)));
    #[cfg(not(test))]
    let _ = bytes;
}

#[cfg(test)]
thread_local! {
    static MASK_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn read_stored(text: &str) -> String {
    mask_work(text.len());
    crate::core::redact::redact_stored_text(text)
}

/// An argument as one shell word, so the line reader sees where it ends.
fn shell_word(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./:=@%+,~".contains(&byte));
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// A bare key: base64 (`+`, `/`, `=` padding) or letters, digits, `-` and
/// `_`, with a run of 16 or more holding both a letter and a digit.
fn looks_opaque(value: &str) -> bool {
    let body = value.trim_end_matches('=');
    !body.starts_with(['-', '/'])
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/-_".contains(&byte))
        && body.split(['-', '_']).any(|run| {
            run.len() >= 16
                && run.bytes().any(|byte| byte.is_ascii_digit())
                && run.bytes().any(|byte| byte.is_ascii_alphabetic())
        })
}

/// A UUID, or another key written as groups of hex digits.
fn hex_groups(value: &str) -> bool {
    let mut groups = 0;
    value.split('-').all(|group| {
        groups += 1;
        group.len() >= 4 && group.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) && groups >= 3
}

/// Shaped like a key whatever names it: the import preview's old rules (a
/// vendor prefix, 32 or more letters, digits, `-` and `_`), an opaque run,
/// hex groups.
fn shaped_like_a_key(value: &str) -> bool {
    KNOWN_TOKEN_PREFIXES
        .iter()
        .any(|prefix| value.starts_with(prefix))
        || (value.chars().count() >= 32
            && value
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_'))
        || looks_opaque(value)
        || hex_groups(value)
}

/// The value of a header whose name names a secret (`X-Auth: x`, `Cookie: x`).
fn secret_header_value(text: &str) -> Option<&str> {
    let (name, value) = text.split_once(':')?;
    let name = name.trim();
    (!name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        && crate::core::export_secrets::launch_secret_name(name))
    .then(|| value.trim())
}

fn secret_header(text: &str) -> bool {
    secret_header_value(text).is_some_and(|value| !value.is_empty())
}

/// A secret header still waiting for its credential (`Authorization: Bearer`,
/// `X-Api-Key:`): the next argument is that credential.
fn header_awaits_value(arg: &str) -> bool {
    let awaits = |text: &str| {
        secret_header_value(text).is_some_and(|value| {
            value.is_empty()
                || AUTH_SCHEMES
                    .iter()
                    .any(|scheme| value.eq_ignore_ascii_case(scheme))
        })
    };
    awaits(arg) || arg.split_once('=').is_some_and(|(_, value)| awaits(value))
}

/// A flag naming a secret: the argument after it is its value, whatever its shape.
fn secret_flag(arg: &str) -> bool {
    arg.len() > 1
        && arg.starts_with('-')
        && !arg.contains('=')
        && crate::core::export_secrets::launch_secret_name(arg)
}

/// Whether `arg` holds a secret read on its own.
fn secret_alone(arg: &str) -> bool {
    mask_work(arg.len());
    read_stored(arg) != arg
        || shaped_like_a_key(arg)
        || secret_header(arg)
        || arg.split_once('=').is_some_and(|(name, value)| {
            // The import preview's old rule: a vendor prefix anywhere in it.
            crate::core::export_secrets::launch_secret_name(name)
                || KNOWN_TOKEN_PREFIXES
                    .iter()
                    .any(|prefix| arg.contains(prefix))
                || shaped_like_a_key(value)
                || secret_header(value)
        })
}

/// How `word` reads after `before`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Plain,
    /// It changes how the line reads.
    Secret,
    /// A value opened before it runs over it: the word adds nothing to the
    /// masked line (fail closed).
    Swallowed,
}

fn read_in_context(before: &str, word: &str) -> Reading {
    if before.is_empty() {
        return Reading::Plain;
    }
    let masked = read_stored(before);
    let after = read_stored(&format!("{before} {word}"));
    if after == masked {
        Reading::Swallowed
    } else if after != format!("{masked} {word}") {
        Reading::Secret
    } else {
        Reading::Plain
    }
}

/// A word that can end a value a swallowed argument sits in.
fn closes_a_value(arg: &str) -> bool {
    arg.contains(['}', '"'])
}

/// KT-2343 — a command every reader is shown masked: it holds a secret, or
/// it is too long to read.
fn masked_command(command: &str) -> bool {
    command.len() > MAX_READ_ARG_BYTES
        || secret_alone(command)
        || crate::core::export_secrets::secret_command(command)
}

inventory::submit! { crate::core::uplink::MaskedCommand(masked_command) }

/// Which `args` hold a secret (KT-2343): read on their own, as the value of a
/// flag or a header naming a secret, by the export's argv reader, and by
/// `redact_stored_text` after the command and the arguments just before.
/// Every one does in a list past [`MAX_LAUNCH_ARGS`] or
/// [`MAX_LAUNCH_ARG_BYTES`], or with a command or an argument longer than
/// [`MAX_READ_ARG_BYTES`].
fn secret_args(command: Option<&str>, args: &[String]) -> Vec<bool> {
    // What is left unread could close a value opened before it (a private key
    // split over arguments): nothing is shown, and nothing is read.
    if command.is_some_and(|command| command.len() > MAX_READ_ARG_BYTES)
        || launch_args_refusal(args).is_some()
        || args.iter().any(|arg| arg.len() > MAX_READ_ARG_BYTES)
    {
        return vec![true; args.len()];
    }
    mask_work(command.map_or(0, str::len) + args.iter().map(String::len).sum::<usize>());
    let strict = crate::core::export_secrets::secret_argv_positions(command, args);
    // A command longer than the window is read by the argv reader only.
    let command_word = command
        .map(shell_word)
        .filter(|word| word.len() <= CONTEXT_BYTES);
    let words: Vec<String> = args.iter().map(|arg| shell_word(arg)).collect();
    let line = |from: &[String]| {
        command_word
            .iter()
            .chain(from)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let in_context = |index: usize| {
        let (mut start, mut context) = (index, 0);
        while start > 0
            && index - start < CONTEXT_ARGS
            && context + words[start - 1].len() < CONTEXT_BYTES
        {
            start -= 1;
            context += words[start].len() + 1;
        }
        let window = read_in_context(&line(&words[start..index]), &words[index]);
        // The command and the argument just before alone, as round 1 read them, unless
        // the window is that pair: a wider or an empty window can miss an opener.
        let pair = if index > 0 && start + 1 != index {
            read_in_context(&line(&words[index - 1..index]), &words[index])
        } else {
            Reading::Plain
        };
        [window, pair]
    };
    let swallowed = |index: usize| in_context(index).contains(&Reading::Swallowed);
    let mut secret = Vec::with_capacity(args.len());
    let (mut awaits_value, mut swallowing) = (false, false);
    // Masked without a read in context: read back only when a later argument
    // needs to know whether a value opened before runs on over them.
    let mut unread: Vec<usize> = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        let masked = strict[index] || awaits_value || secret_alone(arg);
        if !masked && !unread.is_empty() {
            swallowing = unread.drain(..).rev().any(swallowed);
        }
        if masked || swallowing {
            secret.push(true);
            if closes_a_value(arg) {
                swallowing = false;
                unread.clear();
            } else if !swallowing {
                unread.push(index);
            }
        } else {
            let readings = in_context(index);
            secret.push(readings.iter().any(|reading| *reading != Reading::Plain));
            // A swallowed value runs on until an argument closes it, however far.
            swallowing = readings.contains(&Reading::Swallowed) && !closes_a_value(arg);
        }
        awaits_value = secret_flag(arg) || header_awaits_value(arg);
    }
    secret
}

/// `args` as every reader of the API sees them: the same count and order,
/// each argument that holds a secret replaced whole.
pub(crate) fn mask_args(command: Option<&str>, args: &[String]) -> Vec<String> {
    secret_args(command, args)
        .into_iter()
        .zip(args)
        .map(|(secret, arg)| {
            if secret {
                MASKED_VALUE.to_owned()
            } else {
                arg.clone()
            }
        })
        .collect()
}

/// A transport as [`mask_args`] shows it; a command or an address that holds
/// a secret is replaced whole.
fn mask_transport(transport: &mut McpTransport) {
    match transport {
        McpTransport::Stdio { command, args } => {
            *args = mask_args(Some(command), args);
            if masked_command(command) {
                *command = MASKED_VALUE.to_owned();
            }
        }
        McpTransport::Sse { url } | McpTransport::Streamable { url } => {
            *url = shown_url(url).to_owned();
        }
        McpTransport::ApiOnly => {}
    }
}

/// A command as every reader is shown it, a log line included: whole, or the
/// mask in its place.
fn shown_command(command: &str) -> &str {
    if masked_command(command) {
        MASKED_VALUE
    } else {
        command
    }
}

/// An address as every reader is shown it: whole, or the mask in its place.
fn shown_url(url: &str) -> &str {
    if masked_url(url) {
        MASKED_VALUE
    } else {
        url
    }
}

/// An address every reader is shown masked: any scheme's userinfo, query and
/// fragment, not only http(s).
fn masked_url(url: &str) -> bool {
    read_stored(url) != url || crate::core::redact::mask_endpoint_secrets(url).as_ref() != url
}

/// KT-2343 — a launch every reader sees whole: no env value, and nothing the
/// masker hides in its command, arguments or address. Only such a launch
/// merges into another config: any other merge would confirm a guess.
pub(crate) fn shows_everything(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env: &std::collections::HashMap<String, String>,
) -> bool {
    let shown =
        |command: Option<&str>, args: &[String]| !secret_args(command, args).contains(&true);
    env.is_empty()
        && match &server.transport {
            McpTransport::Stdio { command, args } => {
                !masked_command(command) && shown(Some(command), args_override.unwrap_or(args))
            }
            // An override is stored and compared on every transport, and read
            // without a command off stdio, as `mask_display_args` reads it.
            McpTransport::Sse { url } | McpTransport::Streamable { url } => {
                !masked_url(url) && args_override.is_none_or(|args| shown(None, args))
            }
            McpTransport::ApiOnly => args_override.is_none_or(|args| shown(None, args)),
        }
}

/// The command a config's override is read after.
fn stdio_command<'a>(servers: &'a [McpServer], server_id: &str) -> Option<&'a str> {
    servers
        .iter()
        .find(|server| server.id == server_id)
        .and_then(|server| match &server.transport {
            McpTransport::Stdio { command, .. } => Some(command.as_str()),
            _ => None,
        })
}

fn mask_display_args(config: &mut McpConfigDisplay, command: Option<&str>) {
    if let Some(args) = config.args_override.as_mut() {
        *args = mask_args(command, args);
    }
    // A probe stored before its command was masked may name it, quoted as the
    // MCP probes wrote it; any other text is left as it reads.
    if let Some(command) = command.filter(|command| masked_command(command)) {
        let program = program_name(command);
        let names = [command, program.as_str()].map(|name| format!("`{name}`"));
        let shown = format!("`{MASKED_VALUE}`");
        for probe in config
            .last_probes
            .iter_mut()
            .filter(|probe| probe.access == "mcp")
        {
            for name in names.iter().filter(|name| name.len() > 2) {
                probe.summary = probe.summary.replace(name.as_str(), &shown);
            }
            if probe.missing_tool.is_some() {
                probe.missing_tool = Some(MASKED_VALUE.to_owned());
            }
        }
    }
    // A name no launch may carry may be a pasted `TOKEN=value` (Claude round 5 S3).
    let names = config.env_masked.iter_mut().map(|entry| &mut entry.key);
    for name in config.env_keys.iter_mut().chain(names) {
        if plugin_launch::env_entry_invalid(name.as_bytes(), b"") {
            *name = plugin_launch::shown_env_name(name);
        }
    }
}

/// Every launch argument of an overview, as [`mask_args`] shows it, and each
/// server as `reader` is shown it, `own` holding each plugin's env values; the
/// plugins whose description is held back are listed.
fn mask_overview_args(
    overview: &mut McpOverview,
    reader: ScanReader,
    own: &std::collections::HashMap<String, db::assistant_conversations::PluginValues>,
) {
    for config in &mut overview.configs {
        mask_display_args(config, stdio_command(&overview.servers, &config.server_id));
    }
    let mut withheld = Vec::new();
    for server in &mut overview.servers {
        if mask_server(server, reader, own.get(&server.id)) {
            withheld.push(server.id.clone());
        }
    }
    overview.withheld_descriptions = withheld;
}

/// KT-2343 — each manual or host-imported plugin's own stored env values,
/// for a reader who is not the person: a description repeating one reads it
/// masked. A plugin with a config the key cannot decrypt is kept with that
/// flag: its description is then held back.
fn own_env_values(
    servers: &[McpServer],
    configs: &[McpConfig],
    key: Option<&str>,
) -> std::collections::HashMap<String, db::assistant_conversations::PluginValues> {
    servers
        .iter()
        .filter(|server| {
            matches!(server.source, McpSource::Manual | McpSource::HostImported)
                && !server.description.trim().is_empty()
        })
        .map(|server| (server.id.clone(), env_values_of(server, configs, key)))
        .filter(|(_, values)| values.undecryptable || !values.set.is_empty())
        .collect()
}

/// The values the configs of `server` hold, through the builder every
/// masking reader shares; a config `key` cannot decrypt is logged.
fn env_values_of(
    server: &McpServer,
    configs: &[McpConfig],
    key: Option<&str>,
) -> db::assistant_conversations::PluginValues {
    let values = db::assistant_conversations::plugin_values(
        Some(server),
        configs
            .iter()
            .filter(|config| config.server_id == server.id)
            .map(|config| config.env_encrypted.as_str()),
        key,
    );
    if values.undecryptable {
        tracing::warn!(
            target: "kronn::mcps",
            server_id = %server.id,
            "a stored config could not be decrypted: the plugin's description is held back from agents"
        );
    }
    values
}

/// Why a description is held back from a reader who is not the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldBack {
    /// A config of the plugin could not be decrypted: its values are unknown.
    Undecryptable,
    /// Longer than [`SCRUB_MAX_BYTES`](crate::core::secret_scrub::SCRUB_MAX_BYTES),
    /// or reading it would take more work than
    /// [`SCRUB_WORK_BUDGET`](crate::core::secret_scrub::SCRUB_WORK_BUDGET).
    TooLarge,
}

/// What a reader who is not the person reads of a description a person
/// wrote: stored text, the plugin's own env values masked whole before the
/// stored-text reading runs (KT-2343), which leaves none to mask after it.
/// Held back when a config of the plugin could not be decrypted, or when
/// the text is too large to read masked.
fn description_for_agent(
    server_id: &str,
    text: &str,
    own: Option<&db::assistant_conversations::PluginValues>,
) -> Result<String, HeldBack> {
    if own.is_some_and(|own| own.undecryptable) && !text.trim().is_empty() {
        return Err(HeldBack::Undecryptable);
    }
    let read = match own {
        Some(own) if !own.set.is_empty() => own.set.scrub_with(text, read_stored),
        _ => (text.len() <= crate::core::secret_scrub::SCRUB_MAX_BYTES).then(|| read_stored(text)),
    };
    read.ok_or_else(|| {
        tracing::warn!(
            target: "kronn::mcps",
            server_id = %server_id,
            "the plugin's description is too long to read masked: it is held back from agents"
        );
        HeldBack::TooLarge
    })
}

/// A server as `reader` is shown it: its launch masked, and a description
/// that cannot spell what the launch hides. A detected server's description
/// is read again from its masked launch, a row stored raw included. A manual
/// or host-imported one holds words a person wrote (or « Adopted from »): the
/// person reads them whole, as the edit form saves them back; an agent or a
/// lists-only reader reads them masked as stored text, the plugin's own env
/// values (`own`) masked too (KT-2343). Returns whether the description was
/// held back (sent empty).
fn mask_server(
    server: &mut McpServer,
    reader: ScanReader,
    own: Option<&db::assistant_conversations::PluginValues>,
) -> bool {
    mask_transport(&mut server.transport);
    if reader != ScanReader::Person && !matches!(server.source, McpSource::Registry) {
        mask_default_headers(server);
    }
    match server.source {
        McpSource::Registry => false,
        McpSource::Detected => {
            server.description = launch_description(&server.transport, &server.name);
            false
        }
        McpSource::Manual | McpSource::HostImported => {
            if reader == ScanReader::Person {
                return false;
            }
            match description_for_agent(&server.id, &server.description, own) {
                Ok(read) => {
                    server.description = read;
                    false
                }
                Err(_) => {
                    server.description = String::new();
                    true
                }
            }
        }
    }
}

/// What a default header reads masked.
const MASKED_HEADER: &str = "***";

/// KT-2343 — the default headers as a reader who is not the person reads
/// them: a value that only names values ([`header_reads_env_only`]) reads as
/// written; any other is `***`, as it may be a credential typed in the spec
/// (a bundle imports one under any name, as in 0.15.3). A registry plugin's
/// headers are Kronn's own spec.
fn mask_default_headers(server: &mut McpServer) {
    if let Some(spec) = server.api_spec.as_mut() {
        let declared = declared_keys(spec);
        for header in &mut spec.default_headers {
            if !header_reads_env_only(&header.value, &declared) {
                header.value = MASKED_HEADER.to_string();
            }
        }
    }
}

/// The env keys the fields of a spec declare.
fn declared_keys(spec: &ApiSpec) -> Vec<String> {
    spec.config_keys
        .iter()
        .map(|key| key.env_key.clone())
        .collect()
}

/// Whether a default header's value only names values, as an export reads
/// one: an optional scheme word ([`scheme_word`]) and whitespace, then
/// `${ENV.K}` references (any case of `env`, as substitution reads them),
/// each `K` a key an export may carry that a field declares, one `:` or
/// whitespace between two (`Basic ${ENV.U}:${ENV.P}`). Any other character,
/// a word, or a reference to an undeclared or token-shaped key may be a
/// credential typed in the spec (round-14 review, A9).
///
/// [`scheme_word`]: crate::core::secret_scrub::scheme_word
fn header_reads_env_only(value: &str, declared: &[String]) -> bool {
    let mut rest = value.trim();
    if let Some((word, after)) = rest.split_once(char::is_whitespace) {
        if crate::core::secret_scrub::scheme_word(word) {
            rest = after.trim_start();
        }
    }
    loop {
        if !rest
            .get(..6)
            .is_some_and(|start| start.eq_ignore_ascii_case("${env."))
        {
            return false;
        }
        let Some(length) = rest[6..].find('}') else {
            return false;
        };
        let key = &rest[6..6 + length];
        if !(crate::api::plugin_portability::env_key_allowed(key)
            && declared
                .iter()
                .any(|declared| declared.eq_ignore_ascii_case(key)))
        {
            return false;
        }
        rest = &rest[6 + length + 1..];
        if rest.is_empty() {
            return true;
        }
        rest = match rest.strip_prefix(':') {
            Some(after) => after,
            None => rest.trim_start(),
        };
    }
}

/// What a detected server is described by: its command and first word, its
/// address, or its name, read from a launch as shown.
fn launch_description(shown: &McpTransport, name: &str) -> String {
    match shown {
        McpTransport::Stdio { command, args } => {
            let word = args
                .iter()
                .find(|arg| !arg.starts_with('-'))
                .map_or("", String::as_str);
            format!("{command} {word}").trim().to_string()
        }
        McpTransport::Sse { url } | McpTransport::Streamable { url } => url.clone(),
        McpTransport::ApiOnly => name.to_string(),
    }
}

/// KT-2355 — each launch no human approved yet, as its approval shows it,
/// on its config's display, or the env variable no launch may carry. One whose
/// env cannot be read has nothing to show.
fn attach_launch_reviews(
    conn: &Connection,
    configs: &mut [McpConfigDisplay],
    secret: &str,
) -> anyhow::Result<()> {
    let marks = db::mcps::launch_marks(conn)?;
    let servers: std::collections::HashMap<String, McpServer> = db::mcps::list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let stored: std::collections::HashMap<String, McpConfig> = db::mcps::list_configs(conn)?
        .into_iter()
        .map(|config| (config.id.clone(), config))
        .collect();
    for display in configs {
        let Some((config, server)) = stored
            .get(&display.id)
            .and_then(|config| Some((config, servers.get(&config.server_id)?)))
        else {
            continue;
        };
        let env = db::mcps::decrypt_env(&config.env_encrypted, secret).ok();
        // An env no launch may carry has a state of its own, never a review to
        // approve; its names are read even where its values are not.
        if let Some(invalid) = plugin_launch::invalid_entry(env.as_ref(), &config.env_keys) {
            display.env_invalid = Some(invalid.key);
            continue;
        }
        let Some(env) = env else {
            continue;
        };
        let args = config.args_override.as_ref();
        let McpTransport::Stdio {
            command,
            args: own_args,
        } = &server.transport
        else {
            continue;
        };
        let synced = plugin_launch::host_synced(&config.host_sync);
        if !plugin_launch::needs_approval_of(server, args, &config.env_keys, Some(&env), synced) {
            continue;
        }
        let Some(digest) = plugin_launch::launch_digest(server, args, &env, secret, synced)
            .filter(|digest| !digest.is_empty() && marks.get(&config.id) != Some(digest))
        else {
            continue;
        };
        let mut shown = McpTransport::Stdio {
            command: command.clone(),
            args: args.unwrap_or(own_args).clone(),
        };
        mask_transport(&mut shown);
        let McpTransport::Stdio { command, args } = shown else {
            continue;
        };
        let mut env: Vec<McpLaunchEnvEntry> = env
            .into_iter()
            .map(|(key, value)| launch_env_entry(&server.id, key, value))
            .collect();
        env.sort_by(|left, right| left.key.cmp(&right.key));
        display.launch_review = Some(McpLaunchReview {
            command,
            args,
            env,
            digest,
        });
    }
    Ok(())
}

/// One env key as an approval shows it: every value through
/// [`plugin_launch::shown_env_value`], but one a declared credential or a
/// secret's name holds ([`plugin_launch::hides_env_value`]).
fn launch_env_entry(server_id: &str, key: String, value: String) -> McpLaunchEnvEntry {
    let credential = plugin_launch::is_declared(server_id, &key);
    let hidden = credential || plugin_launch::hides_env_value(&key, &value);
    let (value, masked) = match (!hidden).then(|| plugin_launch::shown_env_value(&key, &value)) {
        Some((value, masked)) => (Some(value), masked),
        None => (None, false),
    };
    McpLaunchEnvEntry {
        key,
        credential,
        value,
        masked,
    }
}

fn config_display(conn: &Connection, config_id: &str) -> anyhow::Result<Option<McpConfigDisplay>> {
    config_display_with_review(conn, config_id, None)
}

/// One config's display with its launch to approve when
/// `secret` reads it (KT-2355).
fn config_display_with_review(
    conn: &Connection,
    config_id: &str,
    secret: Option<&str>,
) -> anyhow::Result<Option<McpConfigDisplay>> {
    let Some(mut display) = db::mcps::list_configs_display(conn, None)?
        .into_iter()
        .find(|config| config.id == config_id)
    else {
        return Ok(None);
    };
    if let Some(secret) = secret {
        attach_launch_reviews(conn, std::slice::from_mut(&mut display), secret)?;
    }
    let servers = db::mcps::list_servers(conn)?;
    let command = stdio_command(&servers, &display.server_id);
    mask_display_args(&mut display, command);
    Ok(Some(display))
}

/// KT-2343 — the arguments a save stores. A list holding a placeholder must
/// be the stored list exactly as it reads masked, and keeps it whole; any
/// change is a full list with every value typed. Nothing else is stored, so
/// a kept secret is never moved, copied or handed to another flag or address.
pub(crate) fn restore_masked_args(
    command: Option<&str>,
    stored: &[String],
    incoming: &[String],
) -> Result<Vec<String>, String> {
    if !incoming.iter().any(|arg| arg.contains(MASKED_VALUE)) {
        return Ok(incoming.to_vec());
    }
    if incoming == mask_args(command, stored).as_slice() {
        return Ok(stored.to_vec());
    }
    Err(format!(
        "a list holding a masked argument ({MASKED_VALUE}) must come back exactly as it was \
         read, and then keeps every stored argument; to change one, send every argument \
         with its value"
    ))
}

/// GET /api/mcps/project-environment-names/{project_id}
///
/// Returns only the names of environment variables available to a project.
/// This deliberately reads the stored declarations without decrypting or
/// serializing the corresponding values, so authoring interfaces can offer
/// safe template completions.
pub async fn project_environment_names(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Json<ApiResponse<Vec<String>>> {
    match state
        .db
        .with_conn(move |conn| {
            let configs = db::mcps::configs_for_project(conn, &project_id)?;
            Ok::<_, anyhow::Error>(project_environment_names_from_configs(&configs))
        })
        .await
    {
        Ok(names) => Json(ApiResponse::ok(names)),
        Err(error) => Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Internal,
            format!("DB error: {error}"),
        )),
    }
}

fn project_environment_names_from_configs(configs: &[McpConfig]) -> Vec<String> {
    configs
        .iter()
        .flat_map(|config| config.env_keys.iter())
        .map(|name| plugin_launch::listed_env_name(name))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// POST /api/mcps/configs/{id}/probe — prove that a configured plugin can
/// actually authenticate and speak its declared protocol.
pub async fn probe_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<McpProbeResponse>> {
    let secret = match state.config.read().await.encryption_secret.clone() {
        Some(secret) => secret,
        None => return Json(missing_plugin_key()),
    };
    let target = state
        .db
        .with_conn(move |conn| {
            let config = db::mcps::get_config(conn, &id)?.ok_or_else(|| {
                plugin_error(ApiErrorCode::PluginConfigMissing, "Config not found")
            })?;
            let server = db::mcps::list_servers(conn)?
                .into_iter()
                .find(|server| server.id == config.server_id)
                .ok_or_else(|| {
                    plugin_error(ApiErrorCode::PluginServerMissing, "Plugin server not found")
                })?;
            let env = db::mcps::decrypt_env(&config.env_encrypted, &secret)
                .map_err(|error| anyhow::anyhow!("Cannot decrypt plugin configuration: {error}"))?;
            let preference = db::mcps::get_config_preference(conn, &id)?;
            let roots = cli_probe_roots(conn)?;
            let approved = launch_approved(conn, &server, &config, Some(&env), &secret)?;
            Ok((server, config, env, preference, roots, approved))
        })
        .await;

    let (server, config, env, preference, roots, approved) = match target {
        Ok(target) => target,
        Err(error) => return Json(plugin_failure(&error, ApiErrorCode::PluginCheckFailed)),
    };

    let result = probe_plugin(&state, &server, &config, &env, preference, &roots, approved).await;
    persist_probe_checks(&state, &config.id, &result.checks).await;
    Json(ApiResponse::ok(result))
}

/// KT-2355 — whether a human approved the launch `config` holds; the
/// catalogue's own is. `env` is its decrypted env, `None` when unreadable.
fn launch_approved(
    conn: &Connection,
    server: &McpServer,
    config: &McpConfig,
    env: Option<&std::collections::HashMap<String, String>>,
    secret: &str,
) -> anyhow::Result<bool> {
    let marks = db::mcps::launch_marks(conn)?;
    Ok(plugin_launch::approved(
        server,
        config.args_override.as_ref(),
        &config.env_keys,
        env,
        marks.get(&config.id).map(String::as_str),
        secret,
        plugin_launch::host_synced(&config.host_sync),
    ))
}

/// Any project directory Quick Exec can declare as a root for the CLI access
/// probe — `fastly`/`glab` report on their own login state, not on a
/// project's code, so which one is picked doesn't matter, only that one
/// exists (mirrors `api::rtk_state`'s rule for the same reason).
fn cli_probe_roots(conn: &Connection) -> anyhow::Result<Vec<PathBuf>> {
    Ok(db::projects::list_projects(conn)?
        .into_iter()
        .map(|project| PathBuf::from(project.path))
        .collect())
}

/// Write every check from a probe run to `mcp_probe_results`, keyed by
/// (config, access) — KT-829. Best-effort: a persistence failure must not
/// turn a successful probe response into an error for the caller.
async fn persist_probe_checks(state: &AppState, config_id: &str, checks: &[McpProbeCheck]) {
    let config_id = config_id.to_string();
    let checks = checks.to_vec();
    let result = state
        .db
        .with_conn(move |conn| {
            for check in &checks {
                db::mcps::upsert_probe_result(
                    conn,
                    &config_id,
                    &check.id,
                    check.ok,
                    check.code,
                    &check.detail,
                )?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await;
    if let Err(error) = result {
        tracing::warn!("Failed to persist MCP probe results: {error}");
    }
}

async fn probe_plugin(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    preference: PluginInterface,
    cli_roots: &[PathBuf],
    launch_approved: bool,
) -> McpProbeResponse {
    let available = registry::available_plugin_interfaces(server);
    let only_interface = available.len() == 1;
    let mut checks = Vec::with_capacity(3);

    if server.api_spec.is_some() {
        checks.push(
            probe_api(
                state,
                server,
                config,
                env,
                preference == PluginInterface::Api || only_interface,
            )
            .await,
        );
    }
    if !matches!(server.transport, McpTransport::ApiOnly) {
        let (mut check, listing) = probe_mcp(
            server,
            config,
            env,
            preference == PluginInterface::Mcp || only_interface,
            launch_approved,
        )
        .await;
        // An older glab still serves MCP. Only diagnose the exact legacy
        // launch after a failed handshake, never on a user's override.
        if needs_glab_help(server, config, &check)
            && cli_access_probe::glab_mcp_unavailable(cli_roots).await
        {
            check.code = ProbeDiagnosticCode::GitlabMcpUnavailable;
            check.detail =
                "glab mcp serve is unavailable. Use GitLab.com (HTTP) or glab 1.130.0.".into();
        }
        checks.push(check);
        // KT-2257: every connection that got through the handshake has its
        // tools/list answer hashed, scanned and compared with the pinned one.
        if let Some(listing) = listing {
            super::security_scan::record_listing(state, &config.id, listing).await;
        }
    }
    if available.contains(&PluginInterface::Cli) {
        // CLI-wrapper authentication remains a runtime prerequisite when its
        // tools are surfaced through MCP (`glab mcp serve`, `fastly-mcp`).
        checks.push(probe_cli(server, cli_roots, true).await);
    }

    build_probe_response(&server.id, checks)
}

pub(crate) async fn probe_api(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
) -> McpProbeCheck {
    probe_api_with_policy(
        state,
        server,
        config,
        env,
        required,
        crate::workflows::api_call_executor::SecurityPolicy::production(),
    )
    .await
}

pub(crate) async fn probe_api_with_policy(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
    policy: crate::workflows::api_call_executor::SecurityPolicy,
) -> McpProbeCheck {
    let declared = registry::api_readiness_probe(&server.id);
    let custom_path = server
        .id
        .starts_with("custom-")
        .then(|| server.api_spec.as_ref().and_then(ApiSpec::probe_endpoint))
        .flatten();
    let (probe_path, query_from_config) = match (&declared, custom_path) {
        (Some(definition), _) => (definition.path.to_string(), definition.query_from_config),
        (None, Some(path)) => (path.to_string(), &[][..]),
        (None, None) => {
            return failed_probe(
                "api",
                "Authenticated API",
                required,
                ProbeDiagnosticCode::Other,
                "No test endpoint: declare a GET endpoint without path parameters and select it as the test endpoint",
            );
        }
    };
    let mut query = std::collections::HashMap::new();
    for (parameter, env_key) in query_from_config {
        let Some(value) = env.get(*env_key).filter(|value| !value.trim().is_empty()) else {
            return failed_probe(
                "api",
                "Authenticated API",
                required,
                ProbeDiagnosticCode::Other,
                &format!("Missing required probe parameter `{env_key}`"),
            );
        };
        query.insert((*parameter).to_string(), value.clone());
    }

    let step = WorkflowStep {
        name: "plugin-readiness-probe".into(),
        step_type: StepType::ApiCall,
        api_plugin_slug: Some(server.id.clone()),
        api_config_id: Some(config.id.clone()),
        api_endpoint_path: Some(probe_path.clone()),
        api_method: Some("GET".into()),
        api_query: (!query.is_empty()).then_some(query),
        ..WorkflowStep::default()
    };
    let context = crate::workflows::template::TemplateContext::new();
    let execution = crate::workflows::api_call_executor::execute_api_call_probe(
        &step, server, &config.id, env, state, &context, policy,
    );
    match timeout(Duration::from_secs(15), execution).await {
        Ok(outcome) if outcome.result.status == RunStatus::Success => passed_probe(
            "api",
            "Authenticated API",
            required,
            &format!("GET {probe_path} authenticated successfully"),
        ),
        Ok(outcome) => {
            let code = classify_probe_failure(&outcome.result.output);
            let detail = api_probe_failure_detail(&outcome.result.output, code);
            failed_probe("api", "Authenticated API", required, code, &detail)
        }
        Err(_) => failed_probe(
            "api",
            "Authenticated API",
            required,
            ProbeDiagnosticCode::Network,
            "The safe authentication request timed out after 15 seconds",
        ),
    }
}

fn api_probe_failure_detail(output: &str, code: ProbeDiagnosticCode) -> String {
    if output.contains("Azure CLI `az`") {
        return output.to_string();
    }
    match code {
        ProbeDiagnosticCode::Unauthorized => {
            "The safe authentication request was rejected (401) — credentials are invalid or expired".into()
        }
        ProbeDiagnosticCode::Forbidden => {
            "The safe authentication request was refused (403) — credentials are valid but lack the required scope".into()
        }
        ProbeDiagnosticCode::NotFound => {
            "The safe authentication request hit a 404 — the declared endpoint may no longer exist".into()
        }
        ProbeDiagnosticCode::InvalidHeader => {
            "A header built from this config's values could not be sent as-is".into()
        }
        ProbeDiagnosticCode::UnexpectedOutput => {
            "A local CLI credential could not be resolved into a usable token".into()
        }
        ProbeDiagnosticCode::Network => {
            "The safe authentication request could not reach the server".into()
        }
        _ => "The safe authentication request failed; check credentials and plugin scope".into(),
    }
}

/// KT-829 — classify a probe failure's free-text detail into a stable code
/// shared by every access (API, MCP, CLI-wrapper). Order matters: the
/// specific patterns below are checked before the generic fallback.
fn classify_probe_failure(detail: &str) -> ProbeDiagnosticCode {
    if let Some(status) = extract_http_status(detail) {
        return match status {
            401 => ProbeDiagnosticCode::Unauthorized,
            403 => ProbeDiagnosticCode::Forbidden,
            404 => ProbeDiagnosticCode::NotFound,
            _ => ProbeDiagnosticCode::Other,
        };
    }
    if detail.contains("Invalid auth header")
        || detail.contains("Invalid value resolved for auth header")
        || detail.contains("Invalid value for request header")
        || detail.contains("Invalid request header name")
    {
        return ProbeDiagnosticCode::InvalidHeader;
    }
    if detail.contains("CLI token unavailable")
        || detail.contains("non-UTF-8 output")
        || detail.contains("returned an empty token")
    {
        return ProbeDiagnosticCode::UnexpectedOutput;
    }
    if detail.contains("HTTP request failed after")
        || detail.contains("Could not connect")
        || detail.contains("timed out")
    {
        return ProbeDiagnosticCode::Network;
    }
    ProbeDiagnosticCode::Other
}

/// Extract an HTTP status from either shape a probe failure message uses:
/// `"HTTP 404 on GET https://…"` (api_call_executor) or `"… (HTTP 404)"`
/// (the MCP SSE/streamable probes below).
fn extract_http_status(text: &str) -> Option<u16> {
    if let Some(rest) = text.strip_prefix("HTTP ") {
        if let Some(token) = rest.split_whitespace().next() {
            if let Ok(code) = token.parse::<u16>() {
                return Some(code);
            }
        }
    }
    let regex = regex_lite::Regex::new(r"\(HTTP (\d{3})\)").ok()?;
    let captures = regex.captures(text)?;
    captures.get(1)?.as_str().parse().ok()
}

/// KT-2355 — what a probe of a launch no human approved says, before anything
/// is looked up or started (KT-2212's wording).
const LAUNCH_UNAPPROVED: &str =
    "This launch has not been approved by a human; nothing was started. Approve it to use it.";

/// KT-2355 — what a probe of a config whose env no launch may carry says: the
/// key, never a value. No approval can make it start.
fn env_invalid_detail(invalid: &plugin_launch::EnvInvalid) -> String {
    format!(
        "Invalid environment variable `{}`: a name must not be empty or hold `=` or a NUL \
         byte, and a value must not hold a NUL byte. Nothing was started; correct it in this \
         plugin's configuration.",
        invalid.key.escape_debug()
    )
}

fn needs_glab_help(server: &McpServer, config: &McpConfig, check: &McpProbeCheck) -> bool {
    server.id == "mcp-gitlab"
        && config.args_override.is_none()
        && matches!(&server.transport, McpTransport::Stdio {command,args} if command=="glab" && args==&["mcp","serve"])
        && check.code == ProbeDiagnosticCode::Other
}

async fn probe_mcp(
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
    launch_approved: bool,
) -> (McpProbeCheck, Option<ToolsListing>) {
    if let Err(invalid) = plugin_launch::check_env(env) {
        let detail = env_invalid_detail(&invalid);
        let check = failed_probe(
            "mcp",
            "MCP handshake",
            required,
            ProbeDiagnosticCode::EnvInvalid,
            &detail,
        );
        return (check, None);
    }
    let (result, listing) = match &server.transport {
        McpTransport::Stdio { .. } if !launch_approved => {
            let check = failed_probe(
                "mcp",
                "MCP handshake",
                required,
                ProbeDiagnosticCode::LaunchUnapproved,
                LAUNCH_UNAPPROVED,
            );
            return (check, None);
        }
        McpTransport::Stdio { command, args } => {
            let effective_args = config.args_override.as_ref().unwrap_or(args);
            let (result, listing) =
                stdio_session(command, effective_args, env, Duration::from_secs(15)).await;
            match result {
                Ok(()) => (Ok(()), listing),
                Err(StdioFailure::Other(detail)) => (Err(detail), listing),
                // A missing program is the spawn error's kind, never a message's
                // text; only its name is shown, never a host path (KT-2333).
                Err(StdioFailure::ProgramNotFound) => {
                    let program = program_shown(command);
                    let mut check = failed_probe(
                        "mcp",
                        "MCP handshake",
                        required,
                        ProbeDiagnosticCode::CliMissing,
                        &format!("`{program}` is not installed on this machine"),
                    );
                    check.missing_tool = Some(program);
                    return (check, None);
                }
            }
        }
        McpTransport::Sse { url } => {
            let result = probe_mcp_sse(url).await;
            let listing = result.is_ok().then(|| {
                ToolsListing::failed("Kronn does not read the tools of an SSE server yet")
            });
            (result, listing)
        }
        McpTransport::Streamable { url } => probe_mcp_streamable(url).await,
        McpTransport::ApiOnly => {
            let check = failed_probe(
                "mcp",
                "MCP handshake",
                required,
                ProbeDiagnosticCode::Other,
                "This plugin has no MCP transport",
            );
            return (check, None);
        }
    };
    let check = match result {
        Ok(()) => passed_probe(
            "mcp",
            "MCP handshake",
            required,
            "MCP initialize handshake succeeded",
        ),
        Err(detail) => {
            let code = match classify_probe_failure(&detail) {
                ProbeDiagnosticCode::Unauthorized if server.id == "mcp-gitlab-http" => {
                    ProbeDiagnosticCode::GitlabClientAuth
                }
                code => code,
            };
            failed_probe("mcp", "MCP handshake", required, code, &detail)
        }
    };
    (check, listing)
}

async fn probe_cli(server: &McpServer, roots: &[PathBuf], required: bool) -> McpProbeCheck {
    let Some(declared) = registry::cli_access_probe(&server.id) else {
        return failed_probe(
            "cli",
            "Authenticated CLI",
            required,
            ProbeDiagnosticCode::Other,
            "No CLI access probe is declared for this plugin",
        );
    };
    let result = cli_access_probe::probe(&declared, roots, &CancellationToken::new()).await;
    cli_check(&server.id, declared.binary, result, required)
}

fn cli_check(
    server_id: &str,
    binary: &str,
    result: cli_access_probe::CliAccessResult,
    required: bool,
) -> McpProbeCheck {
    if server_id == "mcp-gitlab" && result.code == ProbeDiagnosticCode::CliNotAuthenticated {
        // Never persist the output of glab auth status. A mounted config
        // can name a host even when its keyring is unavailable here.
        return failed_probe(
            "cli",
            "Authenticated CLI",
            required,
            ProbeDiagnosticCode::GitlabCliAuth,
            "Check glab auth status in this environment. Docker cannot use the host keyring.",
        );
    }
    if result.code == ProbeDiagnosticCode::Ok {
        passed_probe("cli", "Authenticated CLI", required, &result.detail)
    } else {
        let mut check = failed_probe(
            "cli",
            "Authenticated CLI",
            required,
            result.code,
            &result.detail,
        );
        if result.code == ProbeDiagnosticCode::CliMissing {
            check.missing_tool = Some(binary.to_string());
        }
        check
    }
}

fn passed_probe(id: &str, label: &str, required: bool, detail: &str) -> McpProbeCheck {
    McpProbeCheck {
        id: id.into(),
        label: label.into(),
        ok: true,
        required,
        detail: detail.into(),
        code: ProbeDiagnosticCode::Ok,
        missing_tool: None,
    }
}

fn failed_probe(
    id: &str,
    label: &str,
    required: bool,
    code: ProbeDiagnosticCode,
    detail: &str,
) -> McpProbeCheck {
    McpProbeCheck {
        id: id.into(),
        label: label.into(),
        ok: false,
        required,
        detail: detail.into(),
        code,
        missing_tool: None,
    }
}

fn build_probe_response(server_id: &str, checks: Vec<McpProbeCheck>) -> McpProbeResponse {
    McpProbeResponse {
        server_id: server_id.into(),
        ready: !checks.is_empty()
            && checks
                .iter()
                .filter(|check| check.required)
                .all(|check| check.ok),
        checks,
    }
}

#[cfg(all(test, feature = "full-tests"))]
async fn probe_mcp_stdio(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    probe_mcp_stdio_with_timeout(command, args, env, Duration::from_secs(15)).await
}

/// The MCP server a probe starts, once a human approved its launch (KT-2355).
/// Its command may come from a repository's `.mcp.json`, so it gets a built
/// environment (KT-1006): the base allow-list and the server's own configured
/// values, nothing else of the backend's. It runs under the vault sandbox of an
/// agent launch, in a session of its own.
fn mcp_probe_command(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
) -> Result<tokio::process::Command, StdioFailure> {
    mcp_probe_command_under(
        crate::core::vault_guard::plugin_launch_confinement(),
        command,
        args,
        env,
    )
}

/// [`mcp_probe_command`] under `confinement`. Without one (the vault setting is
/// off, or the host has no sandbox) it runs as an agent's launch does: as is.
/// The launcher is the one Kronn's own `PATH` names, never the plugin's: a
/// launcher Kronn cannot find refuses the launch (KT-2355).
fn mcp_probe_command_under(
    confinement: Option<crate::core::trust_sandbox::LevelConfinement>,
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
) -> Result<tokio::process::Command, StdioFailure> {
    use crate::core::child_env::{self, AgentFamily, ChildRoute};
    use crate::core::task_worker_sandbox::Mechanism;
    // Every plugin launch passes here: an env no launch may carry starts nothing.
    if let Err(invalid) = plugin_launch::check_env(env) {
        return Err(StdioFailure::Other(format!(
            "{invalid}; nothing was started"
        )));
    }
    let route = ChildRoute::Agent(AgentFamily::Other);
    // The program's own environment: the route's base and its values, sealed.
    let mut process = crate::core::cmd::async_cmd(command, route);
    process
        .args(args)
        .envs(env)
        .current_dir(std::env::temp_dir());
    let granted: Vec<&str> = env.keys().map(String::as_str).collect();
    child_env::seal(process.as_std_mut(), route, &granted);
    let Some(confinement) = confinement else {
        tracing::debug!("plugin probe runs unconfined: vault sandbox off or unavailable");
        detach(&mut process);
        return Ok(process);
    };
    // The launcher starts whatever the plugin names: a missing program would
    // only show as a failed handshake (KT-2333).
    if !program_found(process.as_std(), command) {
        return Err(StdioFailure::ProgramNotFound);
    }
    let mechanism = confinement.mechanism();
    let launcher = sandbox_launcher(mechanism).ok_or_else(|| {
        StdioFailure::Other(format!(
            "the sandbox launcher `{}` is not on Kronn's own PATH; nothing was started",
            mechanism.launcher()
        ))
    })?;
    let inner: Vec<(std::ffi::OsString, std::ffi::OsString)> = process
        .as_std()
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect();
    let (_, wrapped) = confinement
        .wrap(command, args)
        .map_err(StdioFailure::Other)?;
    let mut launch = crate::core::cmd::async_cmd(&launcher, route);
    launch.current_dir(std::env::temp_dir());
    launch.as_std_mut().env_clear();
    match mechanism {
        // An absolute, SIP-protected launcher: the env passes through it to the
        // program, and none of it can pick or load the launcher.
        Mechanism::Seatbelt => {
            launch.args(&wrapped).envs(inner);
        }
        // bwrap starts with no env; the program's comes through a pipe, so no
        // value shows in the launcher's command line.
        Mechanism::Bubblewrap => {
            let fd = bwrap_env_pipe(&mut launch, &inner)?;
            launch.arg("--args").arg(fd).args(&wrapped);
        }
    }
    detach(&mut launch);
    Ok(launch)
}

/// A probe in a session of its own: no terminal, and its whole process group
/// ends with it ([`GroupKill`]), as `CommandConfinement::command` does.
fn detach(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    crate::core::task_worker_env::detach_from_terminal(command.as_std_mut());
    #[cfg(not(unix))]
    let _ = command;
}

/// The launcher of `mechanism`, absolute, as Kronn's own `PATH` names it
/// (KT-2355): a plugin's env never decides which launcher runs. Only a found
/// one is remembered, so a host that gains it needs no restart.
fn sandbox_launcher(
    mechanism: crate::core::task_worker_sandbox::Mechanism,
) -> Option<std::path::PathBuf> {
    static FOUND: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let named = std::path::Path::new(mechanism.launcher());
    if named.is_absolute() {
        return executable(named).then(|| named.to_path_buf());
    }
    if let Some(found) = FOUND.get().filter(|found| found.ends_with(named)) {
        return Some(found.clone());
    }
    let path = crate::core::child_env::parent_var("PATH")?;
    let found = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(named))
        .find(|candidate| executable(candidate))?;
    Some(FOUND.get_or_init(|| found).clone())
}

fn executable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

/// bwrap's `--setenv` options, one per variable, NUL-separated as `--args`
/// reads them. bwrap itself starts with an empty env (`env_clear`), so the
/// program gets these alone, with no `--clearenv` (bubblewrap 0.5.0 and later
/// only). A pair a NUL would split into options of its own is refused.
#[cfg_attr(not(unix), allow(dead_code))]
fn bwrap_env_args(
    env: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<Vec<u8>, StdioFailure> {
    let mut payload = Vec::new();
    for (name, value) in env {
        let (name, value) = (name.as_encoded_bytes(), value.as_encoded_bytes());
        if plugin_launch::env_entry_invalid(name, value) {
            return Err(StdioFailure::Other(format!(
                "the plugin environment variable `{}` cannot be passed to the sandbox: a name \
                 must not be empty or hold `=` or a NUL byte, and a value must not hold a NUL \
                 byte; nothing was started",
                String::from_utf8_lossy(name).escape_debug()
            )));
        }
        for part in [b"--setenv".as_slice(), name, value] {
            payload.extend_from_slice(part);
            payload.push(0);
        }
    }
    Ok(payload)
}

/// [`bwrap_env_args`] on a pipe the launcher reads through `--args`: the
/// returned fd. The read end stays open with the command; a thread writes, so
/// a full pipe never blocks.
#[cfg(unix)]
fn bwrap_env_pipe(
    launch: &mut tokio::process::Command,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<String, StdioFailure> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let payload = bwrap_env_args(env)?;
    let unavailable = |_| StdioFailure::Other("the sandbox's env pipe could not be opened".into());
    let (reader, mut writer) = std::io::pipe().map_err(unavailable)?;
    let fd = reader.as_raw_fd();
    std::thread::spawn(move || {
        let _ = writer.write_all(&payload);
    });
    // SAFETY: the hook calls `fcntl` alone, async-signal-safe, on the read end
    // the closure owns, so it is open in the parent until the command drops.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(launch.as_std_mut(), move || {
            let _owned = &reader;
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags == -1 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(fd.to_string())
}

#[cfg(not(unix))]
fn bwrap_env_pipe(
    _launch: &mut tokio::process::Command,
    _env: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<String, StdioFailure> {
    Err(StdioFailure::Other("bwrap runs on Linux only".into()))
}

/// Whether `command` names a file where the child would look for it: on its
/// `PATH`, or from its work dir. A child with no `PATH` is not judged.
fn program_found(process: &std::process::Command, command: &str) -> bool {
    let named = std::path::Path::new(command);
    if named.components().count() > 1 {
        let dir = process
            .get_current_dir()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        return dir.join(named).is_file();
    }
    let path = process
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value);
    path.is_none_or(|path| std::env::split_paths(path).any(|dir| dir.join(named).is_file()))
}

pub async fn probe_mcp_stdio_with_timeout(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    deadline: Duration,
) -> Result<(), String> {
    probe_mcp_stdio_listing(command, args, env, deadline)
        .await
        .0
}

/// The stdio handshake, then, on the same connection, the server's
/// `tools/list` answer (KT-2257). The handshake result does not depend on
/// the listing: a server that never lists its tools still passed.
pub(crate) async fn probe_mcp_stdio_listing(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    deadline: Duration,
) -> (Result<(), String>, Option<ToolsListing>) {
    let (result, listing) = stdio_session(command, args, env, deadline).await;
    let result = result.map_err(|failure| match failure {
        StdioFailure::ProgramNotFound => format!("`{}` is unavailable", program_shown(command)),
        StdioFailure::Other(detail) => detail,
    });
    (result, listing)
}

/// Why a stdio session failed: a program that is not installed is told apart
/// by the spawn error's kind (KT-2333).
enum StdioFailure {
    ProgramNotFound,
    Other(String),
}

/// The file name of a stdio command, never the directories of a host path.
fn program_name(command: &str) -> String {
    command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .to_string()
}

/// The program a probe result names: the placeholder for a command every
/// reader is shown masked (KT-2343), its file name otherwise.
fn program_shown(command: &str) -> String {
    if masked_command(command) {
        MASKED_VALUE.to_owned()
    } else {
        program_name(command)
    }
}

async fn stdio_session(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    deadline: Duration,
) -> (Result<(), StdioFailure>, Option<ToolsListing>) {
    let mut process = match mcp_probe_command(command, args, env) {
        Ok(process) => process,
        Err(failure) => return (Err(failure), None),
    };
    process
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Err(StdioFailure::ProgramNotFound), None);
        }
        Err(_) => {
            let program = program_shown(command);
            return (
                Err(StdioFailure::Other(format!(
                    "`{program}` could not be started"
                ))),
                None,
            );
        }
    };
    // Declared after the child: dropped first, so the group dies before the
    // child is reaped and its id cannot be another group's yet.
    let group = GroupKill(child.id());
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        drop(group);
        let _ = child.kill().await;
        return (
            Err(StdioFailure::Other(
                "MCP process did not expose its pipes".into(),
            )),
            None,
        );
    };
    let mut stdout = BufReader::new(stdout);
    let handshake = timeout(deadline, mcp_stdio_initialize(&mut stdin, &mut stdout))
        .await
        .unwrap_or_else(|_| Err("MCP initialize handshake timed out".to_string()))
        .map_err(StdioFailure::Other);
    let listing = match handshake {
        Ok(()) => Some(
            super::security_scan::list_tools_stdio(
                &mut stdin,
                &mut stdout,
                super::security_scan::TOOLS_LIST_DEADLINE.min(deadline),
            )
            .await,
        ),
        Err(_) => None,
    };
    drop(group);
    let _ = child.kill().await;
    (handshake, listing)
}

/// Kills a probe's whole process group (it leads its own session) when the
/// session ends, however it ends: what it started dies with it (KT-2355).
#[cfg_attr(not(unix), allow(dead_code))]
struct GroupKill(Option<u32>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = probe_group(self.0) {
            // SAFETY: `killpg` takes a plain process-group id, the unreaped
            // leader's own.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
}

/// The process group a probe leads, never 0: `killpg(0)` would end Kronn's own.
#[cfg(unix)]
fn probe_group(pid: Option<u32>) -> Option<libc::pid_t> {
    pid.and_then(|pid| libc::pid_t::try_from(pid).ok())
        .filter(|&pid| pid > 0)
}

async fn mcp_stdio_initialize(
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut BufReader<tokio::process::ChildStdout>,
) -> Result<(), String> {
    {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "kronn-readiness-probe",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| "Could not write the MCP initialize request".to_string())?;
        stdin
            .flush()
            .await
            .map_err(|_| "Could not flush the MCP initialize request".to_string())?;

        let mut lines = stdout.lines();
        for _ in 0..64 {
            let Some(line) = lines
                .next_line()
                .await
                .map_err(|_| "Could not read the MCP initialize response".to_string())?
            else {
                break;
            };
            let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(serde_json::Value::as_i64) != Some(1) {
                continue;
            }
            let accepted = message.get("result").is_some() && message.get("error").is_none();
            return if accepted {
                Ok(())
            } else {
                Err("MCP server rejected the initialize handshake".into())
            };
        }
        Err("MCP server closed without an initialize response".into())
    }
}

/// The configured MCP URL may be a local server on purpose, so any address is
/// allowed; a redirect may never leave that origin.
fn mcp_probe_client(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> Result<(crate::core::safe_http::SafeClient, reqwest::Url), String> {
    use crate::core::safe_http::{self, ClientOptions, Redirects};
    let url = reqwest::Url::parse(url).map_err(|_| "The remote MCP URL is invalid".to_string())?;
    let client = safe_http::client(
        policy,
        ClientOptions::new(Redirects::SameOrigin).timeout(Duration::from_secs(10)),
    )
    .map_err(|_| "Could not initialize the MCP probe client".to_string())?;
    Ok((client, url))
}

fn mcp_probe_send_error(error: crate::core::safe_http::SendError, what: &str) -> String {
    if error.is_blocked() {
        error.to_string()
    } else {
        format!("Could not connect to the remote MCP {what}")
    }
}

async fn probe_mcp_sse(url: &str) -> Result<(), String> {
    probe_mcp_sse_with(url, crate::core::safe_http::SafeHttpPolicy::Configured).await
}

async fn probe_mcp_sse_with(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> Result<(), String> {
    let (client, url) = mcp_probe_client(url, policy)?;
    let response = client
        .get(url)
        .header("accept", "text/event-stream")
        .send()
        .await
        .map_err(|e| mcp_probe_send_error(e, "SSE endpoint"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Remote MCP SSE endpoint rejected the connection (HTTP {})",
            response.status().as_u16()
        ));
    }
    let is_event_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    if !is_event_stream {
        return Err("Remote endpoint did not negotiate an MCP event stream".into());
    }
    Ok(())
}

async fn probe_mcp_streamable(url: &str) -> (Result<(), String>, Option<ToolsListing>) {
    probe_mcp_streamable_with(url, crate::core::safe_http::SafeHttpPolicy::Configured).await
}

/// The streamable handshake, then the server's `tools/list` answer in the
/// session the handshake opened (KT-2257).
async fn probe_mcp_streamable_with(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> (Result<(), String>, Option<ToolsListing>) {
    let (client, url) = match mcp_probe_client(url, policy) {
        Ok(client) => client,
        Err(error) => return (Err(error), None),
    };
    let session = match mcp_streamable_initialize(&client, url.clone()).await {
        Ok(session) => session,
        Err(error) => return (Err(error), None),
    };
    let listing =
        super::security_scan::list_tools_streamable(&client, &url, session.as_deref()).await;
    (Ok(()), Some(listing))
}

/// Returns the session id the server opened, when it opened one.
async fn mcp_streamable_initialize(
    client: &crate::core::safe_http::SafeClient,
    url: reqwest::Url,
) -> Result<Option<String>, String> {
    let response = client
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "kronn-readiness-probe",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }))
        .send()
        .await
        .map_err(|e| mcp_probe_send_error(e, "endpoint"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Remote MCP initialize was rejected (HTTP {})",
            response.status().as_u16()
        ));
    }
    Ok(response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 512)
        .map(str::to_string))
}

/// KT-2355 — an env no launch may carry is refused before anything is stored.
fn env_refusal<T: serde::Serialize>(
    env: &std::collections::HashMap<String, String>,
) -> Option<Json<ApiResponse<T>>> {
    plugin_launch::check_env(env).err().map(|invalid| {
        Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::PluginEnvInvalid,
            invalid.to_string(),
        ))
    })
}

fn missing_plugin_key<T: serde::Serialize>() -> ApiResponse<T> {
    ApiResponse::err_coded(
        ApiErrorCode::PluginKeyMissing,
        "No encryption secret configured",
    )
}

// KT-2377 — carry the reason through the database closure without parsing
// its English message or copying launch arguments into translation parameters.
#[derive(Debug)]
struct PluginRefusal(ApiErrorCode, String);

impl std::fmt::Display for PluginRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

fn plugin_error(code: ApiErrorCode, detail: impl Into<String>) -> anyhow::Error {
    anyhow::Error::msg(PluginRefusal(code, detail.into()))
}

fn plugin_failure<T: serde::Serialize>(
    error: &anyhow::Error,
    fallback: ApiErrorCode,
) -> ApiResponse<T> {
    if let Some(invalid) = error.downcast_ref::<plugin_launch::EnvInvalid>() {
        return ApiResponse::err_coded(ApiErrorCode::PluginEnvInvalid, invalid.to_string());
    }
    let code = error
        .downcast_ref::<PluginRefusal>()
        .map_or(fallback, |reason| reason.0);
    if code == ApiErrorCode::PluginArgsLimit {
        return args_limit_failure(error.to_string());
    }
    ApiResponse::err_coded(code, error.to_string())
}

fn args_limit_failure<T: serde::Serialize>(detail: String) -> ApiResponse<T> {
    ApiResponse::err_coded(ApiErrorCode::PluginArgsLimit, detail).with_error_params(
        [
            ("max".into(), MAX_LAUNCH_ARGS.to_string()),
            ("bytes".into(), MAX_LAUNCH_ARG_BYTES.to_string()),
        ]
        .into(),
    )
}

/// Imports keep their existing diagnostic prefix, except for an invalid environment.
pub(crate) fn write_failure<T: serde::Serialize>(
    error: &anyhow::Error,
    prefix: &str,
) -> ApiResponse<T> {
    match error.downcast_ref::<plugin_launch::EnvInvalid>() {
        Some(invalid) => ApiResponse::err_coded(
            crate::models::ApiErrorCode::PluginEnvInvalid,
            invalid.to_string(),
        ),
        None => {
            ApiResponse::err_coded(ApiErrorCode::PluginImportFailed, format!("{prefix}{error}"))
        }
    }
}

/// POST /api/mcps/configs — create a new MCP config
/// server_id can be an existing DB server ID or a registry ID (auto-creates server)
/// A launch only a human may approve asks for the strong confirmation once one
/// is enrolled, and the proven creation approves it (KT-2355).
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn create_config(
    State(state): State<AppState>,
    strong: crate::api::strong_confirm::Strong,
    Json(mut req): Json<CreateMcpConfigRequest>,
) -> Result<Json<ApiResponse<McpConfigDisplay>>, Response> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Ok(Json(missing_plugin_key())),
    };
    drop(config_read);

    // KT-2343: a new config has no stored argument a placeholder could stand for.
    if let Some(args) = &req.args_override {
        if let Some(refused) = launch_args_refusal(args) {
            return Ok(Json(args_limit_failure(refused)));
        }
        if let Err(refused) = restore_masked_args(None, &[], args) {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::PluginArgsMasked,
                refused,
            )));
        }
    }

    let reg = registry::builtin_registry();

    // Custom API: materialize a fresh McpServer from the user-provided
    // payload, then rewrite the request so the normal config-creation path
    // sees a regular per-instance server id. The sentinel `"api-custom"`
    // id is never persisted; each Custom plugin gets a unique
    // `custom-{slug}-{nano}` server id so two instances of e.g. "Salesforce"
    // can coexist with different credentials.
    let custom_server = if req.server_id == registry::CUSTOM_API_SERVER_ID {
        let payload = match req.custom_spec.take() {
            Some(p) => p,
            None => {
                return Ok(Json(ApiResponse::err_coded(
                    ApiErrorCode::PluginApiRequired,
                    "custom_spec is required when server_id is 'api-custom'",
                )))
            }
        };
        if payload.name.trim().is_empty() {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::PluginApiName,
                "Custom API requires a name",
            )));
        }
        if payload.base_url.trim().is_empty() {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::PluginApiUrl,
                "Custom API requires a base URL",
            )));
        }
        if let Err(error) = validate_custom_payload(&payload) {
            return Ok(Json(ApiResponse::err_coded(
                ApiErrorCode::PluginApiInvalid,
                error,
            )));
        }
        let server = materialize_custom_server(&payload);
        // Merge derived env (from form fields) on top of any existing env
        // entries in the request — form fields win.
        for f in &payload.fields {
            if f.label.trim().is_empty() {
                continue;
            }
            let key = slug_env_key(&f.label);
            req.env.insert(key, f.value.clone());
        }
        req.server_id = server.id.clone();
        Some(server)
    } else {
        None
    };
    if let Some(refused) = env_refusal(&req.env) {
        return Ok(refused);
    }

    let req = Arc::new(req);
    let create = |proven: bool| {
        let (database, req, secret, custom_server, reg) = (
            state.db.clone(),
            Arc::clone(&req),
            secret.clone(),
            custom_server.clone(),
            reg.clone(),
        );
        async move {
            database
                .with_conn(move |conn| {
                    create_in(conn, &req, custom_server.as_ref(), &reg, &secret, proven)
                })
                .await
        }
    };
    let result = match create(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            create(true).await
        }
        judged => judged,
    };

    Ok(match result {
        Ok(Judged::Saved(display)) => {
            // Trigger drift detection for affected audited projects
            let pids = if display.is_global {
                projects_for_global(&state).await
            } else {
                display.project_ids.clone()
            };
            trigger_mcp_drift(&state, pids);
            Json(ApiResponse::ok(display))
        }
        Ok(Judged::NeedsProof) => return Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Json(plugin_failure(&e, ApiErrorCode::PluginSaveFailed)),
    })
}

/// One creation, judged in the call that writes it: a launch only a human may
/// approve, new or merged into a config not yet approved, waits for the proof
/// and writes nothing; the proven creation approves it (KT-2355).
fn create_in(
    conn: &Connection,
    req: &CreateMcpConfigRequest,
    custom_server: Option<&McpServer>,
    reg: &[McpDefinition],
    secret: &str,
    proven: bool,
) -> anyhow::Result<Judged<McpConfigDisplay>> {
    // Find server in DB, or create from registry, or materialize Custom
    let servers = db::mcps::list_servers(conn)?;
    let (server, unsaved) = if let Some(custom) = custom_server {
        (custom.clone(), true)
    } else if let Some(s) = servers.iter().find(|s| s.id == req.server_id) {
        (s.clone(), false)
    } else if let Some(def) = reg.iter().find(|d| d.id == req.server_id) {
        // Auto-create server from registry
        let s = McpServer {
            id: def.id.clone(),
            name: def.name.clone(),
            description: def.description.clone(),
            transport: def.transport.clone(),
            source: McpSource::Registry,
            api_spec: def.api_spec.clone(),
        };
        (s, true)
    } else {
        return Err(plugin_error(
            ApiErrorCode::PluginServerMissing,
            format!("Server '{}' not found in DB or registry", req.server_id),
        ));
    };
    let env_keys: Vec<String> = req.env.keys().cloned().collect();
    let needs_approval = plugin_launch::needs_approval_of(
        &server,
        req.args_override.as_ref(),
        &env_keys,
        Some(&req.env),
        plugin_launch::host_synced(&req.host_sync),
    );

    // Compute config hash for dedup
    let hash = db::mcps::compute_config_hash(&server, &req.env, req.args_override.as_ref(), secret);

    // Check if an identical config exists: same server, args and env.
    let identical = if shows_everything(&server, req.args_override.as_ref(), &req.env) {
        db::mcps::find_identical_config(
            conn,
            &hash,
            &server.id,
            req.args_override.as_ref(),
            &req.env,
            secret,
        )?
    } else {
        None
    };
    if let Some(existing) = identical {
        let approved = launch_approved(conn, &server, &existing, Some(&req.env), secret)?;
        if !approved && !proven {
            return Ok(Judged::NeedsProof);
        }
        // Merge project_ids
        let mut all_pids: Vec<String> = existing.project_ids.clone();
        let mut added = Vec::new();
        for pid in &req.project_ids {
            if !all_pids.contains(pid) {
                all_pids.push(pid.clone());
                added.push(pid.clone());
            }
        }
        let merged = McpConfig {
            project_ids: all_pids.clone(),
            ..existing.clone()
        };
        refuse_namesake(conn, &added_reach(&existing, &merged))?;
        db::mcps::set_config_projects(conn, &existing.id, &all_pids)?;
        if !approved {
            db::mcps::approve_current_launch(conn, &existing.id, secret)?;
        }
        // The projects it just joined get their files now, as a creation's do;
        // a launch it just approved reaches every file it belongs in.
        if !approved {
            mcp_scanner::sync_all_projects(conn, secret);
        } else if !added.is_empty() {
            mcp_scanner::sync_affected_projects(conn, &added, secret);
        }

        // Return updated display, flagged as a merge: the caller's
        // label, scope and CLI-exposure choice for this request were
        // NOT applied to the pre-existing config — only project
        // scope was merged above. Silently returning `existing` here
        // used to look identical to a fresh creation.
        let mut display = config_display(conn, &existing.id)?
            .ok_or_else(|| anyhow::anyhow!("Config disappeared"))?;
        display.merged_into_existing = Some(existing.id.clone());
        return Ok(Judged::Saved(display));
    }
    if needs_approval && !proven {
        return Ok(Judged::NeedsProof);
    }
    if unsaved {
        db::mcps::upsert_server(conn, &server)?;
    }

    // Encrypt env
    let env_encrypted = db::mcps::encrypt_env(&req.env, secret)
        .map_err(|e| anyhow::anyhow!("Encryption error: {}", e))?;

    let config = McpConfig {
        id: Uuid::new_v4().to_string(),
        server_id: server.id.clone(),
        label: req.label.clone(),
        env_keys,
        env_encrypted,
        args_override: req.args_override.clone(),
        is_global: req.is_global,
        include_general: req.include_general,
        config_hash: hash,
        project_ids: req.project_ids.clone(),
        host_sync: req.host_sync.clone(),
    };
    refuse_namesake(conn, &config)?;

    db::mcps::insert_config(conn, &config)?;
    if needs_approval {
        db::mcps::approve_current_launch(conn, &config.id, secret)?;
    }

    // Sync .mcp.json to disk for affected projects
    let mut sync_pids = config.project_ids.clone();
    if config.is_global {
        // Global config affects all projects
        if let Ok(projects) = db::projects::list_projects(conn) {
            sync_pids = projects.iter().map(|p| p.id.clone()).collect();
        }
    }
    mcp_scanner::sync_affected_projects(conn, &sync_pids, secret);

    let display = config_display(conn, &config.id)?
        .ok_or_else(|| anyhow::anyhow!("Config disappeared after insert"))?;
    Ok(Judged::Saved(display))
}

/// Slugify a user-typed label into an `UPPER_SNAKE_CASE` env key.
/// Examples: "Bearer Token" → "BEARER_TOKEN", "Org ID" → "ORG_ID",
/// "x-api-key (header)" → "X_API_KEY_HEADER".
pub fn slug_env_key(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut prev_underscore = true; // skip leading underscores
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("FIELD");
    }
    out
}

/// Build an `McpServer` from the freeform `CustomApiPayload`. The id is a
/// unique `custom-{slug}-{nano}` so two instances of the same vendor with
/// different credentials don't collide. `source = Manual` to distinguish
/// from registry-sourced entries in the UI and analytics.
pub fn materialize_custom_server(payload: &CustomApiPayload) -> McpServer {
    let slug = name_slug(&payload.name);
    let nano: String = Uuid::new_v4().simple().to_string()[..8].to_string();
    let id = format!("custom-{}-{}", slug, nano);

    let config_keys: Vec<ApiConfigKey> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| ApiConfigKey {
            public: false,
            env_key: slug_env_key(&f.label),
            label: f.label.clone(),
            placeholder: String::new(),
            description: String::new(),
        })
        .collect();

    // 0.8.6 — endpoints land in ApiSpec.endpoints if the payload
    // declared any. Path is the only required field for a useful
    // entry; blank-path rows (likely a UI-form trailing-empty-row) are
    // silently dropped so the spec stays clean. Method defaults to GET
    // when blank — same forgiving stance as the form. Method casing is
    // normalized to UPPER for consistency in the registry view.
    let endpoints: Vec<ApiEndpoint> = payload
        .endpoints
        .iter()
        .filter(|e| !e.path.trim().is_empty())
        .map(|e| ApiEndpoint {
            path: e.path.trim().to_string(),
            method: {
                let m = e.method.trim();
                if m.is_empty() {
                    "GET".to_string()
                } else {
                    m.to_uppercase()
                }
            },
            description: e.description.trim().to_string(),
        })
        .collect();

    let api_spec = ApiSpec {
        base_url: payload.base_url.clone(),
        // 0.8.6 — propagate the user-declared auth scheme. Default
        // (ApiAuthKind::None) preserves pre-0.8.6 behaviour for any
        // back-compat payload that omits the field.
        auth: payload.auth.clone(),
        endpoints,
        docs_url: payload
            .docs_url
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        config_keys,
        default_headers: payload
            .default_headers
            .iter()
            .filter(|h| !h.name.trim().is_empty())
            .map(|h| ApiDefaultHeader {
                name: h.name.trim().to_string(),
                value: h.value.trim().to_string(),
            })
            .collect(),
        test_endpoint: payload
            .test_endpoint
            .as_ref()
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty()),
    };

    McpServer {
        id,
        name: payload.name.clone(),
        description: payload.description.clone(),
        transport: McpTransport::ApiOnly,
        source: McpSource::Manual,
        api_spec: Some(api_spec),
    }
}

/// CLI-backed credential providers execute a registry-declared local command
/// and are therefore never accepted from user-authored/imported plugin JSON.
fn validate_custom_auth(auth: &ApiAuthKind) -> Result<(), String> {
    if matches!(auth, ApiAuthKind::CliToken { .. }) {
        return Err("CLI token authentication is reserved for trusted built-in plugins".into());
    }
    Ok(())
}

/// Every check a user-authored or imported Custom API spec must pass.
pub fn validate_custom_payload(payload: &CustomApiPayload) -> Result<(), String> {
    validate_saved_payload(payload, &[])
}

/// How a default header of a save stands against the stored ones.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// Written by this save.
    New,
    /// A copy of a stored header, name and value byte for byte, by a person,
    /// or by an agent who read it as written ([`header_reads_env_only`], by
    /// the fields the stored spec declares).
    Unchanged,
    /// A header an agent read masked (`***`) and sent back so: it holds the
    /// stored value, which the agent never read (round-14 review, A1, A6).
    Restored,
}

/// [`validate_custom_payload`] for a save of a stored plugin, `kept[i]`
/// telling how the i-th default header stands against the stored ones. One
/// kept as stored is not refused for its name, managed by Kronn or looking
/// like a credential, nor for its length: it is sent already, as an import
/// of 0.15.3 stored it (decision (b)). Its references are checked against
/// the fields sent. A restored one is refused by its name alone: the error
/// would read the value the agent never read.
fn validate_saved_payload(payload: &CustomApiPayload, kept: &[Kept]) -> Result<(), String> {
    validate_custom_auth(&payload.auth)?;
    validate_default_headers(payload, kept)?;
    validate_test_endpoint(payload)
}

/// The test endpoint must be one of the plugin's declared `GET`s without
/// path parameters, so the "Test" button never changes anything remotely.
fn validate_test_endpoint(payload: &CustomApiPayload) -> Result<(), String> {
    let Some(path) = payload
        .test_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Ok(());
    };
    // An export placeholder (KT-1040) is checked once the import fills it.
    if crate::api::plugin_portability::is_export_placeholder(path) {
        return Ok(());
    }
    let declared: Vec<_> = payload
        .endpoints
        .iter()
        .filter(|e| e.path.trim() == path)
        .collect();
    if declared.is_empty() {
        return Err(format!(
            "Test endpoint `{path}` is not one of the declared endpoints"
        ));
    }
    if !declared.iter().any(|e| {
        ApiEndpoint {
            path: e.path.trim().to_string(),
            method: e.method.clone(),
            description: String::new(),
        }
        .is_testable()
    }) {
        return Err(format!(
            "Test endpoint `{path}` must be a GET without path parameters"
        ));
    }
    Ok(())
}

const MAX_DEFAULT_HEADERS: usize = 20;

/// The longest default-header value a save writes: common HTTP servers
/// refuse request headers past 8 KiB (nginx and Apache defaults), and each
/// value is a secret every reading of the plugin masks.
const MAX_DEFAULT_HEADER_VALUE_BYTES: usize = 8 * 1024;

/// Headers the broker owns: credentials come from the auth section, the
/// others are set by the HTTP client itself.
const RESERVED_DEFAULT_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
];

/// Header name the auth scheme itself injects, if any.
fn auth_header_name(auth: &ApiAuthKind) -> Option<String> {
    match auth {
        ApiAuthKind::ApiKeyHeader { header_name, .. } => Some(header_name.to_ascii_lowercase()),
        ApiAuthKind::TokenExchange {
            inject: TokenInjection::CustomHeader { name },
            ..
        }
        | ApiAuthKind::CliToken {
            inject: TokenInjection::CustomHeader { name },
            ..
        } => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

/// `${ENV.KEY}` references in a header value, keys upper-cased like the
/// runtime substitution does.
fn env_references(value: &str) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.to_ascii_lowercase().find("${env.") {
        let after = &rest[start + 6..];
        let end = after
            .find('}')
            .ok_or_else(|| format!("unclosed `${{ENV.…}}` reference in `{value}`"))?;
        let key = after[..end].trim();
        if key.is_empty() {
            return Err(format!("empty `${{ENV.}}` reference in `{value}`"));
        }
        keys.push(key.to_ascii_uppercase());
        rest = &after[end + 1..];
    }
    Ok(keys)
}

fn validate_default_headers(payload: &CustomApiPayload, kept: &[Kept]) -> Result<(), String> {
    let headers: Vec<_> = payload
        .default_headers
        .iter()
        .enumerate()
        .filter(|(_, h)| !(h.name.trim().is_empty() && h.value.trim().is_empty()))
        .collect();
    if headers.len() > MAX_DEFAULT_HEADERS {
        return Err(format!(
            "At most {MAX_DEFAULT_HEADERS} default headers can be declared"
        ));
    }
    let declared: std::collections::HashSet<String> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| slug_env_key(&f.label))
        .collect();
    let auth_header = auth_header_name(&payload.auth);
    let mut seen = std::collections::HashSet::new();
    for (index, header) in headers {
        let kept = kept.get(index).copied().unwrap_or(Kept::New);
        let checked = validate_default_header(
            header,
            kept != Kept::New,
            &declared,
            auth_header.as_deref(),
            &mut seen,
        );
        match checked {
            Err(_) if kept == Kept::Restored && header.name.trim().is_empty() => {
                return Err("A default header kept as stored has no name".into());
            }
            Err(_) if kept == Kept::Restored => {
                return Err(format!(
                    "Header `{}` kept as stored is not valid: only a person can fix it",
                    header.name.trim()
                ));
            }
            checked => checked?,
        }
    }
    Ok(())
}

/// One default header of a save, `kept` when it is one of the stored ones.
fn validate_default_header(
    header: &ApiDefaultHeader,
    kept: bool,
    declared: &std::collections::HashSet<String>,
    auth_header: Option<&str>,
    seen: &mut std::collections::HashSet<String>,
) -> Result<(), String> {
    let name = header.name.trim();
    let value = header.value.trim();
    if name.is_empty() {
        return Err(format!("Default header with value `{value}` has no name"));
    }
    // A name an export withheld (KT-1040) is checked once the import fills it.
    let withheld = crate::api::plugin_portability::is_export_placeholder(name);
    if !withheld && axum::http::HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err(format!("`{name}` is not a valid HTTP header name"));
    }
    let lower = name.to_ascii_lowercase();
    if !kept && RESERVED_DEFAULT_HEADERS.contains(&lower.as_str()) {
        return Err(format!(
            "Header `{name}` is managed by Kronn: declare credentials in the authentication section"
        ));
    }
    if auth_header == Some(lower.as_str()) {
        return Err(format!(
            "Header `{name}` is already sent by the authentication scheme"
        ));
    }
    if !seen.insert(lower) {
        return Err(format!("Default header `{name}` is declared twice"));
    }
    if value.is_empty() {
        return Err(format!("Default header `{name}` has no value"));
    }
    if !kept && header.value.len() > MAX_DEFAULT_HEADER_VALUE_BYTES {
        return Err(format!(
            "Header `{name}` is longer than {MAX_DEFAULT_HEADER_VALUE_BYTES} bytes"
        ));
    }
    let references = env_references(value).map_err(|e| format!("Header `{name}`: {e}"))?;
    // An export placeholder (KT-1040) is filled at import, not declared.
    if let Some(missing) = references.iter().find(|key| {
        !declared.contains(*key) && !crate::api::plugin_portability::placeholder_key(key)
    }) {
        return Err(format!(
            "Header `{name}` references `${{ENV.{missing}}}` but no field declares `{missing}`"
        ));
    }
    if axum::http::HeaderValue::from_str(value).is_err() {
        return Err(format!(
            "Header `{name}` contains characters not allowed in an HTTP header"
        ));
    }
    if references.is_empty()
        && !kept
        && crate::workflows::api_call_security::looks_like_secret_key(name)
    {
        return Err(format!(
            "Header `{name}` looks like a credential: store it in a field and use `${{ENV.KEY}}` as the value"
        ));
    }
    Ok(())
}

/// Lower-snake-case slug for server-id construction. Mirrors the env-key
/// slugifier but keeps lowercase: "Salesforce Sales API" → "salesforce-sales-api".
pub(crate) fn name_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("api");
    }
    out
}

/// Helper: get all project IDs (for global MCP changes)
async fn projects_for_global(state: &AppState) -> Vec<String> {
    state
        .db
        .with_conn(|conn| {
            Ok(crate::db::projects::list_projects(conn)?
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>())
        })
        .await
        .unwrap_or_default()
}

/// `PUT /api/mcps/custom/:server_id` — 0.8.6 — update a Custom API
/// plugin's spec (name, base_url, description, docs_url, fields,
/// endpoints) WITHOUT re-creating the plugin. Closes the UX gap where
/// users had to delete-and-recreate to fix a typo or add endpoints
/// surfaced after a doc fetch.
///
/// Critical invariants:
/// - `server_id` is preserved across the update. The slug is baked
///   into the id at creation (`custom-{slug}-{nano}`); renaming the
///   plugin must NOT mutate it, otherwise every `McpConfig.server_id`
///   referencing it and every workflow `ApiCall` step's
///   `api_plugin_slug` referencing it would break silently.
/// - `source` + `transport` are preserved from the existing row (no
///   weird "Manual → Registry" flips through the back door).
/// - Encrypted env stored per-config in `mcp_configs` is NOT touched
///   here. Effects:
///     * Add a field via this endpoint → existing configs are still
///       OK; the user opens "edit env" to fill the new key.
///     * Remove a field → orphan env entries persist in the
///       `mcp_configs` row but stop being surfaced (since the spec
///       no longer declares the key). Harmless; can be GC'd later.
/// - Endpoint deletion = endpoint disappears from `ApiSpec.endpoints`
///   → any existing workflow `ApiCall` step referencing it will fail
///   at run-time with the existing "endpoint not in allowlist"
///   diagnostic. Loud-and-clear failure, not silent corruption.
///
/// 0.8.6 (#60) — response wrapper that surfaces orphan env keys (slugs
/// that vanished from `api_spec.config_keys` but still exist in at
/// least one linked config's encrypted env). The frontend reads this
/// and offers a one-click cleanup so the user doesn't ship orphan
/// secrets to disk via the next host_sync pass.
#[derive(Debug, Clone, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UpdateCustomSpecResponse {
    pub server: McpServer,
    /// Keys that were removed from the spec (or renamed) but still
    /// exist in at least one linked config's stored env. Sorted alpha
    /// for deterministic UI rendering. Empty when no rename / removal
    /// happened (most common case).
    pub orphan_env_keys: Vec<String>,
    /// KT-2343 — the answer's description is held back (sent empty): a
    /// stored config could not be decrypted to mask its values.
    #[ts(as = "Option<bool>", optional)]
    pub description_withheld: bool,
}

/// KT-2343 — an agent's description holding a mask marker that is neither
/// reading of the stored one: saved, it would replace the stored words with
/// the marker. Compared with by [`update_custom_spec`] to code the refusal.
pub const MASKED_DESCRIPTION_REFUSAL: &str = "this description holds a masked value (***) and is \
     not the description you read: send the description back unchanged to keep the stored \
     one, or write the whole description without a masked value";

/// KT-2343 — an agent's new description for a plugin whose description is
/// held back from it: saved, it would replace words the agent never read.
pub const WITHHELD_DESCRIPTION_REFUSAL: &str = "this plugin's description is held back from \
     agents (a stored config could not be decrypted): send it back empty to keep the stored \
     one; only a person can change it";

/// KT-2343 — the same, for a description held back as too long to read
/// masked.
pub const DESCRIPTION_TOO_LARGE_REFUSAL: &str = "this plugin's description is held back from \
     agents (too long to read masked): send it back empty to keep the stored one; only a \
     person can change it";

/// KT-2343 — an agent's save of a plugin that changed after the save read
/// it as the agent reads it.
pub const CHANGED_MEANWHILE_REFUSAL: &str = "this plugin changed while the save was being \
     read: read it again, then send the save again";

/// KT-2343 — an agent's save of a default header holding the mask marker it
/// read (`***`), other than the masked header sent back whole: saved, the
/// marker would replace a value the agent never read.
pub const MASKED_HEADER_REFUSAL: &str = "a default header holding a masked value (***) must come \
     back exactly as it was read (`***`), and then keeps its stored value; to change it, send \
     the whole new value";

/// KT-2343 — the default headers an agent's save stores. A header sent back
/// as the agent read it masked (`***`) keeps its stored value: the k-th
/// `***` of a name takes the k-th stored header of that name the agent read
/// masked. Any other value holding `***` would store the mask in place of a
/// value the agent never read: refused. Which headers were restored, in
/// order.
fn restore_masked_headers(
    prev: &McpServer,
    headers: &mut [ApiDefaultHeader],
) -> Result<Vec<bool>, &'static str> {
    let (stored, declared) = prev
        .api_spec
        .as_ref()
        .map_or((&[][..], Vec::new()), |spec| {
            (spec.default_headers.as_slice(), declared_keys(spec))
        });
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut restored = vec![false; headers.len()];
    for (index, header) in headers.iter_mut().enumerate() {
        if !header.value.contains(MASKED_HEADER) {
            continue;
        }
        let name = header.name.trim().to_ascii_lowercase();
        let nth = seen.entry(name.clone()).or_default();
        let kept = stored
            .iter()
            .filter(|stored| {
                stored.name.trim().eq_ignore_ascii_case(&name)
                    && !header_reads_env_only(&stored.value, &declared)
            })
            .nth(*nth);
        *nth += 1;
        match kept {
            Some(kept) if header.value.trim() == MASKED_HEADER => {
                header.value = kept.value.clone();
                restored[index] = true;
            }
            _ => return Err(MASKED_HEADER_REFUSAL),
        }
    }
    Ok(restored)
}

/// 0.8.6 (#60) — pure orphan diff: given the previous server spec, the
/// new payload, the list of configs to inspect, and the target server_id,
/// returns the sorted list of env keys that:
///   1. Existed in `prev.api_spec.config_keys` but no longer appear in
///      `payload.fields` (after slug normalisation), AND
///   2. Are still present in at least one of `configs[i].env_keys`
///      where `configs[i].server_id == server_id`.
///
/// Secret-safe by construction: only key NAMES are read; values stay
/// encrypted at the DB layer. Pure fn = unit-testable without a DB.
pub(crate) fn compute_orphan_env_keys(
    prev: &McpServer,
    payload: &CustomApiPayload,
    configs: &[McpConfigDisplay],
    server_id: &str,
) -> Vec<String> {
    let prev_slugs: std::collections::HashSet<String> = prev
        .api_spec
        .as_ref()
        .map(|s| s.config_keys.iter().map(|k| k.env_key.clone()).collect())
        .unwrap_or_default();
    let new_slugs: std::collections::HashSet<String> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| slug_env_key(&f.label))
        .collect();
    let removed: std::collections::HashSet<String> =
        prev_slugs.difference(&new_slugs).cloned().collect();
    if removed.is_empty() {
        return Vec::new();
    }
    let mut orphans: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for cfg in configs {
        if cfg.server_id != server_id {
            continue;
        }
        for key in &cfg.env_keys {
            if removed.contains(key) {
                orphans.insert(key.clone());
            }
        }
    }
    orphans.into_iter().collect()
}

pub async fn update_custom_spec(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    strong: crate::api::strong_confirm::Strong,
    Json(payload): Json<CustomApiPayload>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // Answered as the overview shows this caller its servers.
    let reader = if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        ScanReader::Agent
    } else {
        ScanReader::Person
    };
    let save = |proven: bool| {
        update_custom_spec_inner(
            state.clone(),
            server_id.clone(),
            payload.clone(),
            proven,
            reader,
        )
    };
    let result = match save(false).await {
        Ok(Judged::NeedsProof) => {
            if let Err(refused) = strong.require(&state).await {
                return refused;
            }
            save(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Judged::Saved(resp)) => Json(ApiResponse::ok(resp)).into_response(),
        Ok(Judged::NeedsProof) => crate::api::strong_confirm::proof_required(),
        Err(error) if error == MASKED_DESCRIPTION_REFUSAL => {
            Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
                ApiErrorCode::MaskedDescriptionEdited,
                error,
            ))
            .into_response()
        }
        Err(error) if error == MASKED_HEADER_REFUSAL => {
            Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
                ApiErrorCode::MaskedHeaderEdited,
                error,
            ))
            .into_response()
        }
        Err(error) if error == WITHHELD_DESCRIPTION_REFUSAL => {
            Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
                ApiErrorCode::WithheldDescriptionEdited,
                error,
            ))
            .into_response()
        }
        Err(error) if error == DESCRIPTION_TOO_LARGE_REFUSAL => {
            Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
                ApiErrorCode::DescriptionTooLarge,
                error,
            ))
            .into_response()
        }
        Err(error) if error == CHANGED_MEANWHILE_REFUSAL => {
            Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
                ApiErrorCode::ChangedMeanwhile,
                error,
            ))
            .into_response()
        }
        Err(error) => Json(ApiResponse::<UpdateCustomSpecResponse>::err_coded(
            ApiErrorCode::PluginSaveFailed,
            error,
        ))
        .into_response(),
    }
}

/// Whether two base URLs are the same destination for a credential.
fn same_base_url(a: &str, b: &str) -> bool {
    let canonical = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
    canonical(a) == canonical(b)
}

/// The save, judged against the stored spec and policy in the transaction that
/// writes it (KT-2342): unproven, a widening writes nothing.
async fn update_custom_spec_inner(
    state: AppState,
    server_id: String,
    payload: CustomApiPayload,
    proven: bool,
    reader: ScanReader,
) -> Result<Judged<UpdateCustomSpecResponse>, String> {
    // Hard prefix gate: only custom plugins are editable through this
    // route. Registry plugins (`api-*`, `mcp-*`) are immutable by
    // design — their spec is hard-coded in `core::registry`.
    if !server_id.starts_with("custom-") {
        return Err(format!(
            "Server `{}` is not a Custom API plugin (id must start with `custom-`).",
            server_id
        ));
    }
    // Same field validation as the create path. Surfaces the error
    // before the DB round-trip.
    if payload.name.trim().is_empty() {
        return Err("Custom API requires a name".into());
    }
    if payload.base_url.trim().is_empty() {
        return Err("Custom API requires a base URL".into());
    }
    let agent = reader != ScanReader::Person;
    let key = state.config.read().await.encryption_secret.clone();

    // The stored plugin as an agent reads it, read before the write and off
    // the runtime: reading a description takes time, and the write
    // connection is not held for it. The write refuses a plugin changed
    // since.
    let view = if agent {
        let id = server_id.clone();
        let (prev, configs) = state
            .db
            .with_read_conn(move |conn| {
                let prev = db::mcps::list_servers(conn)?
                    .into_iter()
                    .find(|server| server.id == id);
                Ok((prev, db::mcps::list_configs(conn)?))
            })
            .await
            .map_err(|e| e.to_string())?;
        match prev {
            Some(prev) => {
                let key = key.clone();
                Some(
                    tokio::task::spawn_blocking(move || agent_view(prev, &configs, key.as_deref()))
                        .await
                        .map_err(|e| e.to_string())?,
                )
            }
            None => None,
        }
    } else {
        None
    };

    let result = state
        .db
        .with_conn(move |conn| {
            write_custom_spec(conn, &server_id, payload, agent, view.as_ref(), proven)
        })
        .await;

    // Answered as this caller reads it in the overview, outside the write
    // and off the runtime, with the configs the write read: the kept launch
    // may hold a secret this caller never sent, and the auth this call sets
    // derives values of its own.
    Ok(match result.map_err(|e| e.to_string())? {
        Judged::NeedsProof => Judged::NeedsProof,
        Judged::Saved(Written {
            mut server,
            orphan_env_keys,
            configs,
        }) => {
            let (server, description_withheld) = tokio::task::spawn_blocking(move || {
                let own = agent.then(|| env_values_of(&server, &configs, key.as_deref()));
                let withheld = mask_server(&mut server, reader, own.as_ref());
                (server, withheld)
            })
            .await
            .map_err(|e| e.to_string())?;
            Judged::Saved(UpdateCustomSpecResponse {
                server,
                orphan_env_keys,
                description_withheld,
            })
        }
    })
}

/// The stored plugin as an agent's save reads it before its write.
struct AgentView {
    name: String,
    description: String,
    api_spec: Option<serde_json::Value>,
    /// The plugin's stored configs, the values its reading masks.
    configs: Vec<(String, String)>,
    /// What the agent reads of the description, or why it is held back.
    shown: Result<String, HeldBack>,
    /// The stored-text reading alone, when the description is shown.
    read: Option<String>,
}

/// What an agent reads of `prev`, its save judged against it.
fn agent_view(prev: McpServer, configs: &[McpConfig], key: Option<&str>) -> AgentView {
    let own = env_values_of(&prev, configs, key);
    let shown = description_for_agent(&prev.id, &prev.description, Some(&own));
    // The stored-text reading alone, as an agent read it before its own
    // values were masked; bounded, as the description is shown.
    let read = shown.is_ok().then(|| read_stored(&prev.description));
    AgentView {
        configs: config_blobs(configs, &prev.id),
        api_spec: spec_json(prev.api_spec.as_ref()),
        name: prev.name,
        description: prev.description,
        shown,
        read,
    }
}

/// The encrypted env of each config of a plugin, by config, as compared
/// between the save's read and its write.
fn config_blobs(configs: &[McpConfig], server_id: &str) -> Vec<(String, String)> {
    let mut blobs: Vec<(String, String)> = configs
        .iter()
        .filter(|config| config.server_id == server_id)
        .map(|config| (config.id.clone(), config.env_encrypted.clone()))
        .collect();
    blobs.sort();
    blobs
}

/// What a save wrote: the plugin, the env keys it left without a field, and
/// the configs the write read (for an agent's answer).
struct Written {
    server: McpServer,
    orphan_env_keys: Vec<String>,
    configs: Vec<McpConfig>,
}

/// A spec as compared between the save's read and its write.
fn spec_json(spec: Option<&ApiSpec>) -> Option<serde_json::Value> {
    spec.and_then(|spec| serde_json::to_value(spec).ok())
}

/// The save's write, judged in its transaction against the stored plugin
/// and policy (KT-2342): unproven, a widening writes nothing. An agent's
/// save is judged against `view`, what it read: a plugin changed since, its
/// name, description, spec or configs, is refused. The configs the write
/// read come back with the saved plugin, for an agent's answer.
fn write_custom_spec(
    conn: &Connection,
    server_id: &str,
    payload: CustomApiPayload,
    agent: bool,
    view: Option<&AgentView>,
    proven: bool,
) -> anyhow::Result<Judged<Written>> {
    // Verify the server exists. We rely on `list_servers` since
    // there's no `get_server_by_id` helper today — N=registry+manual
    // count, ~20 max in practice, perfectly fine.
    let existing = db::mcps::list_servers(conn)?;
    let prev = existing
        .iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| anyhow::anyhow!("Custom plugin `{}` not found", server_id))?;
    let configs = if agent {
        db::mcps::list_configs(conn)?
    } else {
        Vec::new()
    };
    if agent
        && view.is_none_or(|view| {
            view.name != prev.name
                || view.description != prev.description
                || view.api_spec != spec_json(prev.api_spec.as_ref())
                || view.configs != config_blobs(&configs, server_id)
        })
    {
        anyhow::bail!(CHANGED_MEANWHILE_REFUSAL);
    }

    // 0.8.6 (#60) — compute orphan env keys BEFORE upsert so we can
    // diff old vs new slugs. The mcp_configs rows for this server
    // may still carry encrypted values keyed by slugs that just got
    // renamed / removed from the spec.
    let configs_for_diff = db::mcps::list_configs_display(conn, None)?;
    let orphan_env_keys = compute_orphan_env_keys(prev, &payload, &configs_for_diff, server_id);

    // An agent read a literal default header as `***`: sent back so, it
    // keeps its stored value (KT-2343). The save is checked once the
    // headers hold their values; one kept as stored keeps its name. For an
    // agent, a copy it typed of a header it read masked is judged as new,
    // or the check would tell a right guess from a wrong one (round-14
    // review, A6); one it read as written is kept, judged by the stored
    // spec's fields, never the ones it sends.
    let mut payload = payload;
    let restored = if agent {
        restore_masked_headers(prev, &mut payload.default_headers).map_err(anyhow::Error::msg)?
    } else {
        Vec::new()
    };
    let (stored, declared) = prev
        .api_spec
        .as_ref()
        .map_or((&[][..], Vec::new()), |spec| {
            (spec.default_headers.as_slice(), declared_keys(spec))
        });
    let kept: Vec<Kept> = payload
        .default_headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            if restored.get(index) == Some(&true) {
                Kept::Restored
            } else if stored.iter().any(|kept| {
                kept.name == header.name
                    && kept.value == header.value
                    && (!agent || header_reads_env_only(&kept.value, &declared))
            }) {
                Kept::Unchanged
            } else {
                Kept::New
            }
        })
        .collect();
    validate_saved_payload(&payload, &kept).map_err(anyhow::Error::msg)?;

    // Re-materialize the spec from the new payload, then force the
    // pre-existing id + source + transport so referential integrity
    // (configs, workflow steps) is preserved.
    let mut updated = materialize_custom_server(&payload);
    updated.id = server_id.to_string();
    updated.source = prev.source.clone();
    updated.transport = prev.transport.clone();
    // The description as an agent reads it, sent back unchanged, keeps
    // the stored words it masks (KT-2343). A person reads it whole, so
    // what a person sends is what they wrote, a removed query included.
    // An agent's edit holding a mask marker would store the marker in
    // place of the words: refused.
    if let Some(view) = view {
        match &view.shown {
            // Held back, it was read empty: sent back so, it is kept;
            // other words would replace ones the agent never read.
            Err(_) if updated.description.trim().is_empty() => {
                updated.description = prev.description.clone();
            }
            Err(HeldBack::Undecryptable) => anyhow::bail!(WITHHELD_DESCRIPTION_REFUSAL),
            Err(HeldBack::TooLarge) => anyhow::bail!(DESCRIPTION_TOO_LARGE_REFUSAL),
            Ok(shown)
                if view.read.as_ref() == Some(&updated.description)
                    || &updated.description == shown =>
            {
                updated.description = prev.description.clone();
            }
            Ok(_)
                if updated.description.contains("***")
                    || updated.description.contains(MASKED_VALUE) =>
            {
                anyhow::bail!(MASKED_DESCRIPTION_REFUSAL);
            }
            Ok(_) => {}
        }
    }

    // An unreadable policy counts as stored: the ask is the safe side.
    let policy = !matches!(db::api_access_policies::get(conn, server_id), Ok(None));
    let widens = prev.api_spec.as_ref().is_some_and(|spec| {
        // KT-1496: a new base URL receives the stored credentials of this plugin.
        !same_base_url(&spec.base_url, &payload.base_url)
            // KT-2342: under a policy, a newly declared endpoint is a path agents may call.
            || (policy
                && updated.api_spec.as_ref().is_some_and(|requested| {
                    crate::core::plugin_reach::spec_widens(&spec.endpoints, &requested.endpoints)
                }))
    });
    if !proven && widens {
        return Ok(Judged::NeedsProof);
    }

    db::mcps::upsert_server(conn, &updated)?;
    Ok(Judged::Saved(Written {
        server: updated,
        orphan_env_keys,
        configs,
    }))
}

/// 0.8.6 (#60) — `POST /api/mcps/custom/:server_id/cleanup-orphan-env`.
/// Removes the orphan env keys (those returned by the previous
/// `update_custom_spec` call) from every config of this server. Re-
/// encrypts the trimmed env and persists. Surfaces a count of removed
/// keys per config for the UI to confirm.
pub async fn cleanup_orphan_env(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    Json(req): Json<CleanupOrphanEnvRequest>,
) -> Json<ApiResponse<CleanupOrphanEnvResponse>> {
    if !server_id.starts_with("custom-") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PluginApiRequired,
            format!("Server `{}` is not a Custom API plugin.", server_id),
        ));
    }
    if req.keys.is_empty() {
        return Json(ApiResponse::ok(CleanupOrphanEnvResponse {
            configs_updated: 0,
            total_keys_removed: 0,
        }));
    }
    let secret_opt = { state.config.read().await.encryption_secret.clone() };
    let Some(secret) = secret_opt else {
        return Json(missing_plugin_key());
    };
    let keys_to_remove: std::collections::HashSet<String> = req.keys.into_iter().collect();
    let keys_for_logging = keys_to_remove.clone();
    let server_id_for_closure = server_id.clone();

    let result = state
        .db
        .with_conn(move |conn| -> anyhow::Result<CleanupOrphanEnvResponse> {
            let configs = db::mcps::list_configs(conn)?;
            let server = db::mcps::list_servers(conn)?
                .into_iter()
                .find(|server| server.id == server_id_for_closure);
            let mut configs_updated = 0usize;
            let mut total_keys_removed = 0usize;
            for cfg in configs {
                if cfg.server_id != server_id_for_closure {
                    continue;
                }
                let env = match db::mcps::decrypt_env(&cfg.env_encrypted, &secret) {
                    Ok(e) => e,
                    Err(e) => {
                        tracing::warn!("decrypt_env failed for config {}: {}", cfg.id, e);
                        continue;
                    }
                };
                let removed_here: Vec<String> = env
                    .keys()
                    .filter(|k| keys_to_remove.contains(k.as_str()))
                    .cloned()
                    .collect();
                if removed_here.is_empty() {
                    continue;
                }
                let trimmed: std::collections::HashMap<String, String> = env
                    .into_iter()
                    .filter(|(k, _)| !keys_to_remove.contains(k))
                    .collect();
                let new_encrypted = db::mcps::encrypt_env(&trimmed, &secret)
                    .map_err(|e| anyhow::anyhow!("encrypt_env: {e}"))?;
                let new_keys: Vec<String> = trimmed.keys().cloned().collect();
                // The hash covers the env: a trimmed env is another config (KT-2333).
                let new_hash = server.as_ref().map(|server| {
                    db::mcps::compute_config_hash(
                        server,
                        &trimmed,
                        cfg.args_override.as_ref(),
                        &secret,
                    )
                });
                db::mcps::update_config(
                    conn,
                    &cfg.id,
                    None,
                    Some(&new_encrypted),
                    Some(&new_keys),
                    None,
                    None,
                    new_hash.as_deref(),
                    None,
                    None,
                    None,
                )?;
                total_keys_removed += removed_here.len();
                configs_updated += 1;
            }
            Ok(CleanupOrphanEnvResponse {
                configs_updated,
                total_keys_removed,
            })
        })
        .await;

    match result {
        Ok(resp) => {
            tracing::info!(
                "cleanup_orphan_env on server {}: removed {} keys from {} configs (keys: {:?})",
                server_id,
                resp.total_keys_removed,
                resp.configs_updated,
                keys_for_logging,
            );
            Json(ApiResponse::ok(resp))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginSaveFailed,
            e.to_string(),
        )),
    }
}

#[derive(Debug, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanupOrphanEnvRequest {
    pub keys: Vec<String>,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanupOrphanEnvResponse {
    pub configs_updated: usize,
    pub total_keys_removed: usize,
}

/// PATCH /api/mcps/configs/:id — update config. A save that takes the plugin
/// to more projects, discussions or CLI files (KT-2342), or that changes a
/// launch only a human may approve (KT-2355), asks for the strong confirmation
/// once one is enrolled; the proven save approves the launch it wrote when the
/// one before it was approved.
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn update_config(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<UpdateMcpConfigRequest>,
) -> Result<Json<ApiResponse<McpConfigDisplay>>, Response> {
    refuse_bridge(&bridge)?;
    if let Some(pinned) = pin_only(&req) {
        // KT-1896 — a favourite changes nothing an agent or a project reads:
        // no host sync, no secret needed.
        let shown = state.config.read().await.encryption_secret.clone();
        let result = state
            .db
            .with_conn(move |conn| {
                if !db::mcps::set_config_pinned(conn, &config_id, pinned)? {
                    return Ok(None);
                }
                config_display_with_review(conn, &config_id, shown.as_deref())
            })
            .await;
        return Ok(match result {
            Ok(Some(display)) => Json(ApiResponse::ok(display)),
            Ok(None) => Json(ApiResponse::err_coded(
                ApiErrorCode::PluginConfigMissing,
                "Config not found",
            )),
            Err(e) => Json(ApiResponse::err_coded(
                ApiErrorCode::PluginSaveFailed,
                format!("{}", e),
            )),
        });
    }
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Ok(Json(missing_plugin_key())),
    };
    drop(config_read);
    if let Some(refused) = req.env.as_ref().and_then(env_refusal) {
        return Ok(refused);
    }

    let req = Arc::new(req);
    let save = |proven: bool| {
        let (database, config_id, secret, req) = (
            state.db.clone(),
            config_id.clone(),
            secret.clone(),
            Arc::clone(&req),
        );
        async move {
            database
                .with_conn(move |conn| {
                    // Get config before update to know old state
                    let old_config = db::mcps::get_config(conn, &config_id)?.ok_or_else(|| {
                        plugin_error(ApiErrorCode::PluginConfigMissing, "Config not found")
                    })?;
                    let mut updated = old_config.clone();
                    if let Some(label) = &req.label {
                        updated.label = label.clone();
                    }
                    updated.is_global = req.is_global.unwrap_or(old_config.is_global);
                    updated.include_general =
                        req.include_general.unwrap_or(old_config.include_general);
                    if let Some(host_sync) = &req.host_sync {
                        updated.host_sync = host_sync.clone();
                    }
                    if let Some(project_ids) = &req.project_ids {
                        require_projects(conn, project_ids)?;
                        updated.project_ids = project_ids.clone();
                    }
                    refuse_namesake(conn, &added_reach(&old_config, &updated))?;
                    if let Some(preferred_interface) = req.preferred_interface {
                        let server = db::mcps::list_servers(conn)?
                            .into_iter()
                            .find(|server| server.id == old_config.server_id)
                            .ok_or_else(|| {
                                plugin_error(ApiErrorCode::PluginServerMissing, "Server not found")
                            })?;
                        let available = registry::available_plugin_interfaces(&server);
                        if !available.contains(&preferred_interface) {
                            return Err(plugin_error(
                                ApiErrorCode::PluginInterfaceMissing,
                                format!(
                                    "Interface '{}' is unavailable for this plugin",
                                    db::mcps::plugin_interface_to_str(preferred_interface)
                                ),
                            ));
                        }
                    }

                    // KT-2343: a list read masked comes back whole and keeps the stored
                    // one as it was; a full list is stored as sent, so the answer never
                    // tells whether it matched the server's.
                    let args_override = match &req.args_override {
                        Some(incoming) => {
                            if let Some(refused) = launch_args_refusal(incoming) {
                                return Err(plugin_error(ApiErrorCode::PluginArgsLimit, refused));
                            }
                            let servers = db::mcps::list_servers(conn)?;
                            let command = stdio_command(&servers, &old_config.server_id);
                            let server_args = servers
                                .iter()
                                .find(|server| server.id == old_config.server_id)
                                .and_then(|server| match &server.transport {
                                    McpTransport::Stdio { args, .. } => Some(args.as_slice()),
                                    _ => None,
                                })
                                .unwrap_or_default();
                            let stored = old_config.args_override.as_deref().unwrap_or(server_args);
                            let kept = incoming.iter().any(|arg| arg.contains(MASKED_VALUE));
                            let restored = restore_masked_args(command, stored, incoming).map_err(
                                |refused| plugin_error(ApiErrorCode::PluginArgsMasked, refused),
                            )?;
                            (!kept).then_some(restored)
                        }
                        None => None,
                    };

                    // The env new args would start with: the stored one, unless the
                    // request sends its own. Unreadable, the hash gets none (KT-2333).
                    let stored_env = match (&req.env, &args_override) {
                        (None, Some(_)) => {
                            Some(db::mcps::decrypt_env(&old_config.env_encrypted, &secret).ok())
                        }
                        _ => None,
                    };

                    // KT-2342, KT-2355: judged against the stored row before any write.
                    let launch_changed =
                        launch_change(conn, &old_config, &req, args_override.as_ref(), &secret)?;
                    let carried =
                        !launch_changed && approval_carried(conn, &old_config, &req, &secret)?;
                    // A save approves the launch it writes only over an approved
                    // one: a pending launch waits for « Approuver », which shows it
                    // whole. With no authenticator, every write approves its own.
                    let approves = launch_changed
                        && (!crate::core::trust_proof::treat_as_enrolled(
                            crate::core::config::config_dir().ok().as_deref(),
                        ) || stored_launch_approved(conn, &old_config, &secret)?);
                    if !proven
                        && (crate::core::plugin_reach::config_widens(&old_config, &req)
                            || launch_changed)
                    {
                        return Ok(Judged::NeedsProof);
                    }

                    // The hash covers the launch and the env: a new env or new args
                    // recompute it.
                    let (env_encrypted, env_keys) = match &req.env {
                        Some(env) => {
                            let encrypted = db::mcps::encrypt_env(env, &secret)
                                .map_err(|e| anyhow::anyhow!("Encryption error: {}", e))?;
                            (
                                Some(encrypted),
                                Some(env.keys().cloned().collect::<Vec<_>>()),
                            )
                        }
                        None => (None, None),
                    };
                    let unreadable = matches!(stored_env, Some(None));
                    let new_hash = match req
                        .env
                        .as_ref()
                        .or(stored_env.as_ref().and_then(Option::as_ref))
                    {
                        None if unreadable => Some(String::new()),
                        Some(env) => {
                            let servers = db::mcps::list_servers(conn)?;
                            let server = servers
                                .iter()
                                .find(|s| s.id == old_config.server_id)
                                .ok_or_else(|| {
                                    plugin_error(
                                        ApiErrorCode::PluginServerMissing,
                                        "Server not found",
                                    )
                                })?;
                            Some(db::mcps::compute_config_hash(
                                server,
                                env,
                                args_override.as_ref().or(old_config.args_override.as_ref()),
                                &secret,
                            ))
                        }
                        None => None,
                    };

                    if let Some(pinned) = req.pinned {
                        db::mcps::set_config_pinned(conn, &config_id, pinned)?;
                    }
                    db::mcps::update_config(
                        conn,
                        &config_id,
                        req.label.as_deref(),
                        env_encrypted.as_deref(),
                        env_keys.as_deref(),
                        args_override.as_ref(),
                        req.is_global,
                        new_hash.as_deref(),
                        req.include_general,
                        req.host_sync.clone(),
                        req.preferred_interface,
                    )?;
                    if let Some(project_ids) = &req.project_ids {
                        db::mcps::set_config_projects(conn, &config_id, project_ids)?;
                    }
                    let mut affected = old_config.project_ids.clone();
                    for id in updated.project_ids.iter() {
                        if !affected.contains(id) {
                            affected.push(id.clone());
                        }
                    }
                    // A proven save approves the launch it wrote; a move in or out
                    // of the CLI files keeps the approval it had (KT-2355).
                    if approves || carried {
                        db::mcps::approve_current_launch(conn, &config_id, &secret)?;
                    }

                    // Sync .mcp.json to disk — always sync all when secrets change
                    let secrets_changed = req.env.is_some();
                    let global_changed = req
                        .is_global
                        .map(|g| g != old_config.is_global)
                        .unwrap_or(false);
                    let new_global = req.is_global.unwrap_or(old_config.is_global);
                    if secrets_changed || global_changed || new_global {
                        // Secrets changed, global flag changed, or is global → sync all projects
                        mcp_scanner::sync_all_projects(conn, &secret);
                    } else {
                        mcp_scanner::sync_affected_projects(conn, &affected, &secret);
                    }

                    config_display_with_review(conn, &config_id, Some(&secret))?
                        .ok_or_else(|| anyhow::anyhow!("Config not found after update"))
                        .map(|display| Judged::Saved((display, affected)))
                })
                .await
        }
    };
    let result = match save(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            save(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Judged::Saved((display, affected))) => {
            if req.project_ids.is_some() {
                trigger_mcp_drift(&state, affected);
            }
            Ok(Json(ApiResponse::ok(display)))
        }
        Ok(Judged::NeedsProof) => Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Ok(Json(plugin_failure(&e, ApiErrorCode::PluginSaveFailed))),
    }
}

/// Body of `POST /api/mcps/configs/{id}/approve-launch`: the launch the owner
/// was shown, by its digest (KT-2355).
#[derive(Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ApproveLaunchRequest {
    pub digest: String,
}

/// POST /api/mcps/configs/{id}/approve-launch — a human approves the launch
/// they were shown (KT-2355). It asks for the strong confirmation once one is
/// enrolled; a launch changed since it was shown is refused, nothing approved.
/// The approved launch then reaches the files it belongs in.
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn approve_config_launch(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<ApproveLaunchRequest>,
) -> Result<Json<ApiResponse<McpConfigDisplay>>, Response> {
    refuse_bridge(&bridge)?;
    let Some(secret) = state.config.read().await.encryption_secret.clone() else {
        return Ok(Json(missing_plugin_key()));
    };
    let approve = |proven: bool| {
        let (database, config_id, secret, shown) = (
            state.db.clone(),
            config_id.clone(),
            secret.clone(),
            req.digest.clone(),
        );
        async move {
            database
                .with_conn(move |conn| {
                    // No approval names an env the judge never accepts.
                    if let Some(invalid) = db::mcps::stored_env_invalid(conn, &config_id, &secret)?
                    {
                        return Err(anyhow::Error::new(invalid));
                    }
                    if let Some(digest) = db::mcps::launch_to_approve(conn, &config_id, &secret)? {
                        if digest != shown {
                            return Err(plugin_error(
                                ApiErrorCode::PluginLaunchChanged,
                                "This launch changed since it was shown: review it again",
                            ));
                        }
                        if db::mcps::launch_marks(conn)?.get(&config_id) != Some(&digest) {
                            if !proven {
                                return Ok(Judged::NeedsProof);
                            }
                            db::mcps::approve_launch(conn, &config_id, &digest)?;
                            mcp_scanner::sync_all_projects(conn, &secret);
                        }
                    }
                    config_display_with_review(conn, &config_id, Some(&secret))?
                        .ok_or_else(|| {
                            plugin_error(ApiErrorCode::PluginConfigMissing, "Config not found")
                        })
                        .map(Judged::Saved)
                })
                .await
        }
    };
    let result = match approve(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            approve(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Judged::Saved(display)) => Ok(Json(ApiResponse::ok(display))),
        Ok(Judged::NeedsProof) => Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Ok(Json(plugin_failure(&e, ApiErrorCode::PluginSaveFailed))),
    }
}

/// KT-2355 — whether a save gives the config a launch only a human may approve
/// that differs from the one it holds: other arguments, or an env whose keys
/// or undeclared values differ, or, once in the CLI files, whose credentials
/// do. Both launches are judged where the save leaves the config. An env that
/// cannot be read and is replaced counts as a change, and so does a sent value
/// the launch reads or a full argument list holding a secret, even unchanged.
fn launch_change(
    conn: &Connection,
    stored: &McpConfig,
    req: &UpdateMcpConfigRequest,
    args_override: Option<&Vec<String>>,
    secret: &str,
) -> anyhow::Result<bool> {
    let Some(server) = db::mcps::list_servers(conn)?
        .into_iter()
        .find(|server| server.id == stored.server_id)
    else {
        return Ok(false);
    };
    let args = args_override.or(stored.args_override.as_ref());
    let keys: Vec<String> = match &req.env {
        Some(env) => env.keys().cloned().collect(),
        None => stored.env_keys.clone(),
    };
    let synced = plugin_launch::host_synced(req.host_sync.as_ref().unwrap_or(&stored.host_sync));
    let before = db::mcps::decrypt_env(&stored.env_encrypted, secret).ok();
    let after = req.env.as_ref().or(before.as_ref());
    if !plugin_launch::needs_approval_of(&server, args, &keys, after, synced) {
        return Ok(false);
    }
    // A masked replay already became None. Treat a full list containing a
    // secret as a replacement even on an exact match, so neither the proof
    // request nor the resulting review reveals whether it matched (KT-2343).
    if let (Some(sent), McpTransport::Stdio { command, .. }) = (args_override, &server.transport) {
        if secret_args(Some(command), sent).contains(&true) {
            return Ok(true);
        }
    }
    // Likewise an env value the launch reads (a creation merges no env either,
    // `shows_everything`): sent, it is a change even when it equals the stored
    // one, so a right guess and a wrong one get the same answer.
    if req.env.as_ref().is_some_and(|env| {
        env.keys()
            .any(|key| synced || !plugin_launch::is_declared(&server.id, key))
    }) {
        return Ok(true);
    }
    Ok(match (&before, &req.env) {
        (Some(old), new) => {
            let new = new.as_ref().unwrap_or(old);
            plugin_launch::launch_identity(&server, stored.args_override.as_ref(), old, synced)
                != plugin_launch::launch_identity(&server, args, new, synced)
        }
        (None, Some(_)) => true,
        (None, None) => args != stored.args_override.as_ref(),
    })
}

/// Whether a save that moves the config in or out of the CLI files, its launch
/// otherwise the same, finds that launch approved where it was (KT-2355).
fn approval_carried(
    conn: &Connection,
    stored: &McpConfig,
    req: &UpdateMcpConfigRequest,
    secret: &str,
) -> anyhow::Result<bool> {
    let Some(mode) = &req.host_sync else {
        return Ok(false);
    };
    if plugin_launch::host_synced(mode) == plugin_launch::host_synced(&stored.host_sync) {
        return Ok(false);
    }
    stored_launch_approved(conn, stored, secret)
}

/// Whether the launch `stored` holds is approved, or is the catalogue's own.
fn stored_launch_approved(
    conn: &Connection,
    stored: &McpConfig,
    secret: &str,
) -> anyhow::Result<bool> {
    let Some(server) = db::mcps::list_servers(conn)?
        .into_iter()
        .find(|server| server.id == stored.server_id)
    else {
        return Ok(false);
    };
    let env = db::mcps::decrypt_env(&stored.env_encrypted, secret).ok();
    launch_approved(conn, &server, stored, env.as_ref(), secret)
}

/// The pin of a request that changes nothing else.
fn pin_only(req: &UpdateMcpConfigRequest) -> Option<bool> {
    let UpdateMcpConfigRequest {
        label,
        env,
        args_override,
        is_global,
        include_general,
        host_sync,
        preferred_interface,
        pinned,
        project_ids,
    } = req;
    let nothing_else = label.is_none()
        && env.is_none()
        && args_override.is_none()
        && is_global.is_none()
        && include_general.is_none()
        && host_sync.is_none()
        && preferred_interface.is_none()
        && project_ids.is_none();
    pinned.filter(|_| nothing_else)
}

/// DELETE /api/mcps/configs/:id
pub async fn delete_config(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
) -> Json<ApiResponse<()>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(missing_plugin_key()),
    };
    drop(config_read);

    match state
        .db
        .with_conn(move |conn| {
            // A row Kronn cannot read is deleted all the same: a delete never
            // widens. Its reach is unknown, so every project is synced again.
            let config = match db::mcps::get_config(conn, &config_id) {
                Ok(config) => Some(config),
                Err(error) => {
                    tracing::warn!("{error}: deleted by id");
                    None
                }
            };
            let affected = match &config {
                Some(Some(cfg)) if !cfg.is_global => cfg.project_ids.clone(),
                Some(None) => Vec::new(),
                _ => crate::db::projects::list_projects(conn)
                    .map(|ps| ps.into_iter().map(|p| p.id).collect())
                    .unwrap_or_default(),
            };
            let result = db::mcps::delete_config(conn, &config_id)?;
            match &config {
                Some(Some(cfg)) if !cfg.is_global => {
                    mcp_scanner::sync_affected_projects(conn, &cfg.project_ids, &secret)
                }
                Some(None) => {}
                _ => mcp_scanner::sync_all_projects(conn, &secret),
            }
            Ok((result, affected))
        })
        .await
    {
        Ok((true, affected_pids)) => {
            trigger_mcp_drift(&state, affected_pids);
            Json(ApiResponse::ok(()))
        }
        Ok((false, _)) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginConfigMissing,
            "Config not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginDeleteFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// PATCH /api/mcps/configs/:id/projects — set project linkages. A project the
/// stored links lack, or the last one removed while the host sync is on, asks
/// for the strong confirmation once one is enrolled (KT-2342).
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn set_config_projects(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<LinkMcpConfigRequest>,
) -> Result<(StatusCode, Json<ApiResponse<()>>), Response> {
    refuse_bridge(&bridge)?;
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Ok((StatusCode::OK, Json(missing_plugin_key()))),
    };
    drop(config_read);

    let requested = req.project_ids.clone();
    let unknown = state
        .db
        .with_conn(move |conn| {
            let known: std::collections::HashSet<String> = db::projects::list_projects(conn)?
                .into_iter()
                .map(|project| project.id)
                .collect();
            Ok(requested
                .into_iter()
                .filter(|id| !known.contains(id))
                .collect::<Vec<_>>())
        })
        .await;
    match unknown {
        // Worded as `require_projects` words it on the config's own save (KT-2342).
        Ok(unknown) if !unknown.is_empty() => {
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(ApiResponse::err_coded(
                    ApiErrorCode::PluginProjectMissing,
                    projects_not_found(&unknown),
                )),
            ))
        }
        Ok(_) => {}
        Err(e) => {
            return Ok((
                StatusCode::OK,
                Json(ApiResponse::err_coded(
                    ApiErrorCode::PluginReadFailed,
                    e.to_string(),
                )),
            ))
        }
    }

    let link = |proven: bool| {
        let (database, config_id, secret, project_ids) = (
            state.db.clone(),
            config_id.clone(),
            secret.clone(),
            req.project_ids.clone(),
        );
        async move {
            database
                .with_conn(move |conn| {
                    // A config that cannot be read is never linked unjudged.
                    let old = db::mcps::get_config(conn, &config_id)?.ok_or_else(|| {
                        plugin_error(ApiErrorCode::PluginConfigMissing, "Config not found")
                    })?;
                    require_projects(conn, &project_ids)?;
                    let linked = McpConfig {
                        project_ids: project_ids.clone(),
                        ..old.clone()
                    };
                    refuse_namesake(conn, &added_reach(&old, &linked))?;
                    if !proven && crate::core::plugin_reach::links_widen(&old, &project_ids) {
                        return Ok(Judged::NeedsProof);
                    }
                    let old_pids = old.project_ids;

                    db::mcps::set_config_projects(conn, &config_id, &project_ids)?;

                    let mut all_pids: Vec<String> = old_pids;
                    for pid in &project_ids {
                        if !all_pids.contains(pid) {
                            all_pids.push(pid.clone());
                        }
                    }
                    mcp_scanner::sync_affected_projects(conn, &all_pids, &secret);

                    Ok(Judged::Saved(all_pids))
                })
                .await
        }
    };
    let result = match link(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            link(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Judged::Saved(all_pids)) => {
            trigger_mcp_drift(&state, all_pids);
            Ok((StatusCode::OK, Json(ApiResponse::ok(()))))
        }
        Ok(Judged::NeedsProof) => Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Ok((
            StatusCode::OK,
            Json(plugin_failure(&e, ApiErrorCode::PluginSaveFailed)),
        )),
    }
}

/// POST /api/mcps/configs/:id/reveal — decrypt and reveal env secrets
pub async fn reveal_secrets(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
) -> Json<ApiResponse<Vec<McpEnvEntry>>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(missing_plugin_key()),
    };
    drop(config_read);

    let result = state
        .db
        .with_conn(move |conn| {
            let config = db::mcps::get_config(conn, &config_id)?.ok_or_else(|| {
                plugin_error(ApiErrorCode::PluginConfigMissing, "Config not found")
            })?;

            let env = db::mcps::decrypt_env(&config.env_encrypted, &secret)
                .map_err(|e| anyhow::anyhow!("Decryption error: {}", e))?;

            let entries: Vec<McpEnvEntry> = env
                .into_iter()
                .map(|(k, v)| McpEnvEntry {
                    key: k,
                    masked_value: v,
                })
                .collect();
            Ok(entries)
        })
        .await;

    match result {
        Ok(entries) => Json(ApiResponse::ok(entries)),
        Err(e) => Json(plugin_failure(&e, ApiErrorCode::PluginReadFailed)),
    }
}

/// POST /api/mcps/refresh — scan all projects for MCP configs, upsert to new system
pub async fn refresh(
    State(state): State<AppState>,
    Query(query): Query<RescanQuery>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<McpRescanReport>> {
    let for_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(missing_plugin_key()),
    };
    drop(config_read);

    let reg = registry::builtin_registry();
    let dry_run = query.dry_run;
    let scan_secret = secret.clone();

    let result = state
        .db
        .with_conn(move |conn| {
            // KT-829 — the whole scan runs inside one transaction so a
            // `dry_run` can compute every count below for real, then roll
            // back instead of committing. `unchecked_transaction` because
            // this closure is the sole owner of `conn` for its duration.
            let tx = conn.unchecked_transaction()?;
            // KT-2355: the scan asks no code, so with an authenticator enrolled
            // a launch it adopts waits for a human's approval. Read in the
            // write, as a start reads it: an unreadable enrolment counts.
            let enrolled = crate::core::trust_proof::treat_as_enrolled(
                crate::core::config::config_dir().ok().as_deref(),
            );

            // The registry rows first, approvals carried (KT-2355): the
            // migration below then never moves a registry row's launch.
            db::mcps::sync_registry_servers_to_db(&tx, &reg, Some(&secret), enrolled)?;

            // Migrate old detected:* servers to registry IDs where possible
            migrate_detected_to_registry(&tx, &reg, &secret, enrolled)?;

            // Rehash existing configs to match updated server transports
            // (prevents duplicates when registry transport changes slightly)
            db::mcps::rehash_configs(&tx, &secret)?;

            let projects = db::projects::list_projects(&tx)?;

            // KT-829 — counts for the typed report. `configs_created`: a
            // brand-new row for a `.mcp.json` entry that matched nothing.
            // `configs_merged`: an existing config found by hash below and
            // linked to the newly-scanned project instead of being
            // duplicated. `configs_deleted` (further down) is dedup's own
            // count of literal duplicate rows it removed — a distinct event
            // from a merge, which never removes a row.
            let mut configs_created = 0usize;
            let mut configs_merged = 0usize;
            let mut env_invalid = Vec::new();
            let mut projects_affected: std::collections::HashSet<String> =
                std::collections::HashSet::new();

            for project in &projects {
                let parsed = match mcp_scanner::read_mcp_json(&project.path) {
                    Some(p) => p,
                    None => continue,
                };
                // What Kronn wrote there, by its digest: never read back (KT-2333).
                let owned =
                    match mcp_scanner::owned_mcp_entries(&project.path, ".mcp.json", &secret) {
                        Ok(owned) => owned,
                        Err(e) => {
                            tracing::warn!("MCP rescan left out '{}': {e}", project.name);
                            continue;
                        }
                    };

                for (name, entry) in &parsed.mcp_servers {
                    if name == "kronn-internal" {
                        continue;
                    }
                    // Defence in depth: `${KRONN_MCP_…}` references are Kronn's own.
                    if entry
                        .env
                        .values()
                        .any(|value| crate::core::mcp_secret_refs::is_reference(value))
                    {
                        continue;
                    }
                    let owned_entry = owned.get(name).copied();
                    if owned_entry == Some(mcp_scanner::OwnedEntry::AsWritten) {
                        continue;
                    }
                    // KT-2355: an env no launch may carry is skipped and reported.
                    if let Err(invalid) = plugin_launch::check_env(&entry.env) {
                        tracing::warn!(
                            "MCP '{name}' in project '{}' skipped: {invalid}",
                            project.name
                        );
                        env_invalid.push(format!("{}/{name}", project.name));
                        continue;
                    }
                    // Determine transport
                    let transport = if let Some(cmd) = &entry.command {
                        // SECURITY: a `.mcp.json` from an imported repo can declare ANY
                        // command (e.g. `bash -c '…'`). Kronn syncs this verbatim into
                        // every agent's MCP config and the agent will execute it. We
                        // can't safely block here without breaking custom in-house
                        // MCP servers, but we MUST surface untrusted commands so the
                        // user notices supply-chain risk in their logs.
                        if !is_well_known_mcp_command(cmd) {
                            tracing::warn!(
                                "MCP '{}' in project '{}' uses non-standard command '{}' — \
                             ensure this binary is trusted; .mcp.json from imported repos \
                             can introduce arbitrary code execution.",
                                name,
                                project.name,
                                shown_command(cmd)
                            );
                        }
                        McpTransport::Stdio {
                            command: cmd.clone(),
                            args: entry.args.clone().unwrap_or_default(),
                        }
                    } else if let Some(url) = &entry.url {
                        McpTransport::Sse { url: url.clone() }
                    } else {
                        continue;
                    };
                    // A sidecar older than its digests: compare with what reaches the project.
                    if owned_entry == Some(mcp_scanner::OwnedEntry::NameOnly)
                        && written_by_kronn(
                            &tx,
                            &project.id,
                            name,
                            &transport,
                            &entry.env,
                            &secret,
                        )?
                    {
                        continue;
                    }
                    // Kept for a config the sync cannot decrypt: after a change of
                    // key, or edited by the user, it stays as it is.
                    if owned_entry.is_some()
                        && kept_for_unreadable(&tx, &project.id, name, &secret)?
                    {
                        continue;
                    }
                    // `.mcp.json` names no transport: a url entry of a Streamable plugin
                    // reaching the project under that name, or replacing an owned one, is Streamable.
                    let transport = match transport {
                        McpTransport::Sse { url }
                            if streamable_of(
                                &tx,
                                &project.id,
                                name,
                                &url,
                                owned_entry.is_some(),
                            )? =>
                        {
                            McpTransport::Streamable { url }
                        }
                        transport => transport,
                    };

                    // The catalogue only on the exact launch, as an adopt: other
                    // args or another command keep their own server (KT-2333).
                    let registry_match = match_registry_by_transport(&transport, &reg);

                    let (server_id, server_name, description, source, server_transport, api_spec) =
                        if let Some(def) = registry_match {
                            (
                                def.id.clone(),
                                def.name.clone(),
                                def.description.clone(),
                                McpSource::Registry,
                                def.transport.clone(),
                                def.api_spec.clone(),
                            )
                        } else {
                            // Stored as every reader is shown it (KT-2343).
                            let mut shown = transport.clone();
                            mask_transport(&mut shown);
                            let desc = launch_description(&shown, name);
                            let base = format!("detected:{}", name);
                            let Some(id) = server_id_for(&tx, &base, &transport, &secret)? else {
                                tracing::warn!(
                                    "MCP '{}' in project '{}' skipped: every id of `{}` is taken",
                                    name,
                                    project.name,
                                    base
                                );
                                continue;
                            };
                            (
                                id,
                                name.clone(),
                                desc,
                                McpSource::Detected,
                                transport.clone(),
                                None,
                            )
                        };

                    // A registry match keeps its spec: a hybrid plugin (GitHub,
                    // Atlassian) is in `.mcp.json` AND has a REST API. Only a
                    // `detected:*` server has none.
                    let server = McpServer {
                        id: server_id.clone(),
                        name: server_name,
                        description,
                        transport: server_transport,
                        source,
                        api_spec,
                    };
                    db::mcps::upsert_server(&tx, &server)?;

                    // Compute config hash
                    let hash = db::mcps::compute_config_hash(&server, &entry.env, None, &secret);

                    // A launch with a secret matches only a config Kronn writes into
                    // this project's files, or any other match would confirm a guess
                    // (KT-2343). A rotated launch or env is unlinked first, so its
                    // name is free again (KT-2333).
                    let shown = shows_everything(&server, None, &entry.env);
                    let existing = db::mcps::identical_configs(
                        &tx, &hash, &server.id, None, &entry.env, &secret,
                    )?
                    .into_iter()
                    .find(|config| {
                        shown || config.is_global || config.project_ids.contains(&project.id)
                    });
                    let keep_id = existing
                        .as_ref()
                        .map_or_else(|| Uuid::new_v4().to_string(), |config| config.id.clone());
                    let declared = Declaration {
                        name,
                        launch: db::mcps::effective_launch(&server, None),
                        env: &entry.env,
                        owned: owned_entry.is_some(),
                    };
                    if unlink_rotated(&tx, &project.id, &declared, &keep_id, &secret)? > 0 {
                        projects_affected.insert(project.id.clone());
                    }
                    if let Some(existing) = existing {
                        // Just link project if not already linked
                        if !existing.project_ids.contains(&project.id) {
                            db::mcps::link_config_project(&tx, &existing.id, &project.id)?;
                            configs_merged += 1;
                            projects_affected.insert(project.id.clone());
                        }
                    } else {
                        // The declared name: a namesake is a clash, left out and reported.
                        let env_encrypted = db::mcps::encrypt_env(&entry.env, &secret)
                            .map_err(|e| anyhow::anyhow!("Encrypt error: {}", e))?;
                        let env_keys: Vec<String> = entry.env.keys().cloned().collect();

                        let config = McpConfig {
                            id: keep_id,
                            server_id: server_id.clone(),
                            label: name.clone(),
                            env_keys,
                            env_encrypted,
                            args_override: None,
                            is_global: false,
                            // Found in this project's file: discussions
                            // without a project would be a wider scope.
                            include_general: false,
                            config_hash: hash,
                            project_ids: vec![project.id.clone()],
                            // Detected from this project's own `.mcp.json` —
                            // it is already scoped there. Writing it back out
                            // to a host CLI's global config file would be an
                            // exposure escalation the operator never asked
                            // for, so rescan never opts a config into sync.
                            host_sync: HostSyncMode::None,
                        };
                        db::mcps::insert_config(&tx, &config)?;
                        if !enrolled {
                            db::mcps::approve_current_launch(&tx, &config.id, &secret)?;
                        }
                        configs_created += 1;
                        projects_affected.insert(project.id.clone());
                    }
                }
            }

            // Deduplicate configs with the same hash (merge project linkages, keep oldest)
            let dedup = dedup_configs(&tx, &secret)?;

            // Clean up orphan servers (no configs pointing to them)
            tx.execute_batch(
            "DELETE FROM mcp_servers WHERE id NOT IN (SELECT DISTINCT server_id FROM mcp_configs)"
        )?;

            // A dry run never touches the filesystem: writing `.mcp.json`
            // (or a host CLI's config file) is exactly the side effect the
            // preview exists to let the operator confirm before it happens.
            let projects_rewritten = if dry_run {
                None
            } else {
                mcp_scanner::sync_all_projects(&tx, &secret);
                let rewritten = db::projects::list_projects(&tx)?
                    .into_iter()
                    .filter(|project| {
                        matches!(
                            project
                                .mcp_sync_report
                                .as_ref()
                                .map(|report| &report.status),
                            Some(ProjectMcpSyncStatus::Written)
                        )
                    })
                    .count();
                Some(rewritten)
            };

            // Return updated overview
            let servers = db::mcps::list_servers(&tx)?;
            let mut configs = db::mcps::list_configs_display(&tx, None)?;
            attach_launch_reviews(&tx, &mut configs, &secret)?;
            let projects = db::projects::list_projects(&tx)?;
            let customized_contexts = build_customized_contexts(&configs, &projects);
            let incompatibilities = mcp_scanner::get_incompatibilities(&servers);

            let raw_configs = db::mcps::list_configs(&tx)?;
            let server_map: std::collections::HashMap<String, &crate::models::McpServer> =
                servers.iter().map(|s| (s.id.clone(), s)).collect();
            let incomplete_configs =
                mcp_scanner::find_incomplete_configs(&raw_configs, &server_map, &secret);
            let name_clashes = mcp_scanner::name_clashes(&raw_configs, &server_map, &projects);

            let access_policies = db::api_access_policies::list(&tx)?;
            // The scan itself runs once the transaction is closed (below).
            let stored_tools = db::mcp_tools_pins::list(&tx)?;
            let overview = McpOverview {
                servers,
                configs,
                customized_contexts,
                incompatibilities,
                incomplete_configs,
                access_policies,
                security: Vec::new(),
                name_clashes,
                internal_bridge_missing: mcp_scanner::internal_bridge_missing(),
                withheld_descriptions: Vec::new(),
            };

            if dry_run {
                // Explicit rollback rather than relying on drop: makes the
                // "nothing was written" guarantee visible at the call site.
                tx.rollback()?;
            } else {
                tx.commit()?;
            }

            Ok((
                McpRescanReport {
                    dry_run,
                    configs_created,
                    configs_merged,
                    configs_deleted: dedup.deleted,
                    label_clashes: dedup.label_clashes,
                    projects_affected: projects_affected.len(),
                    projects_rewritten,
                    env_invalid,
                    overview,
                },
                stored_tools,
                raw_configs,
            ))
        })
        .await;

    let (mut data, stored_tools, raw_configs) = match result {
        Ok(parts) => parts,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PluginScanFailed,
                format!("{}", e),
            ))
        }
    };
    // Decrypting and scanning launch settings is slow: never under the write connection.
    let scanned = tokio::task::spawn_blocking(move || {
        let security = super::security_scan::statuses_from(
            &stored_tools,
            &data.overview.servers,
            &raw_configs,
            Some(&scan_secret),
        );
        // KT-2343: the answer reads launch arguments masked, as the overview does.
        let (reader, own) = if for_agent {
            let own = own_env_values(&data.overview.servers, &raw_configs, Some(&scan_secret));
            (ScanReader::Agent, own)
        } else {
            (ScanReader::Person, std::collections::HashMap::new())
        };
        mask_overview_args(&mut data.overview, reader, &own);
        (data, security)
    })
    .await;
    let (mut data, mut security) = match scanned {
        Ok(parts) => parts,
        Err(_) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PluginCheckFailed,
                "the security scan did not finish",
            ))
        }
    };
    if for_agent {
        for status in &mut security {
            super::security_scan::withhold_for_agent(status);
        }
    }
    data.overview.security = security;
    Json(ApiResponse::ok(data))
}

/// KT-829 — bounded concurrency for `POST /api/mcps/test-all`. Each probe
/// itself already spawns processes / makes an HTTP call with its own
/// timeout; this just caps how many run at once so testing a large plugin
/// list doesn't fork dozens of CLIs simultaneously.
const TEST_ALL_CONCURRENCY: usize = 4;

/// POST /api/mcps/configs/{id}/check-token — probe one connection's token now
/// (KT-1692), unless it was probed a moment ago (`rate_limited`).
pub async fn check_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<McpTokenCheckResult>> {
    match crate::core::token_checks::check_connection(&state, &id).await {
        Ok(result) => Json(ApiResponse::ok(result)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginCheckFailed,
            error.to_string(),
        )),
    }
}

/// POST /api/mcps/check-tokens — "Check all" (KT-1692): probe every connection
/// that has a test endpoint.
pub async fn check_all_tokens(
    State(state): State<AppState>,
) -> Json<ApiResponse<McpTokenCheckAllResponse>> {
    match crate::core::token_checks::check_all(&state).await {
        Ok(results) => Json(ApiResponse::ok(McpTokenCheckAllResponse { results })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginCheckFailed,
            error.to_string(),
        )),
    }
}

/// POST /api/mcps/test-all — probe every visible config, per access, with a
/// bounded concurrency. Persists the same way a single `probe_config` call
/// does, so the list view reflects this run immediately afterwards.
pub async fn test_all_configs(
    State(state): State<AppState>,
) -> Json<ApiResponse<McpTestAllResponse>> {
    let secret = match state.config.read().await.encryption_secret.clone() {
        Some(secret) => secret,
        None => return Json(missing_plugin_key()),
    };

    let targets = state
        .db
        .with_conn(move |conn| {
            let configs = db::mcps::list_configs(conn)?;
            let servers = db::mcps::list_servers(conn)?;
            let server_map: std::collections::HashMap<String, McpServer> =
                servers.into_iter().map(|s| (s.id.clone(), s)).collect();
            let roots = cli_probe_roots(conn)?;

            let mut targets = Vec::with_capacity(configs.len());
            for config in configs {
                let Some(server) = server_map.get(&config.server_id).cloned() else {
                    continue; // orphaned config — no server row to probe against
                };
                let readable = db::mcps::decrypt_env(&config.env_encrypted, &secret).ok();
                let approved = launch_approved(conn, &server, &config, readable.as_ref(), &secret)?;
                // An unreadable env still has readable names: one no launch may
                // carry is named, as for a readable env, before any approval.
                let invalid = match &readable {
                    None if !matches!(server.transport, McpTransport::ApiOnly) => {
                        plugin_launch::invalid_entry(None, &config.env_keys)
                    }
                    _ => None,
                };
                let env = readable.unwrap_or_default();
                let preference = db::mcps::get_config_preference(conn, &config.id)?;
                targets.push((server, config, env, preference, approved, invalid));
            }
            Ok::<_, anyhow::Error>((targets, roots))
        })
        .await;

    let (targets, roots) = match targets {
        Ok(t) => t,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PluginCheckFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    let semaphore = Arc::new(Semaphore::new(TEST_ALL_CONCURRENCY));
    let mut handles = Vec::with_capacity(targets.len());
    for (server, config, env, preference, approved, invalid) in targets {
        let state = state.clone();
        let roots = roots.clone();
        let semaphore = semaphore.clone();
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let probe = match invalid {
                Some(invalid) => {
                    let detail = env_invalid_detail(&invalid);
                    let code = ProbeDiagnosticCode::EnvInvalid;
                    let check = failed_probe("mcp", "MCP handshake", true, code, &detail);
                    build_probe_response(&server.id, vec![check])
                }
                None => {
                    probe_plugin(&state, &server, &config, &env, preference, &roots, approved).await
                }
            };
            persist_probe_checks(&state, &config.id, &probe.checks).await;
            McpConfigProbeResult {
                config_id: config.id,
                probe,
            }
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(result) = handle.await {
            results.push(result);
        }
    }
    Json(ApiResponse::ok(McpTestAllResponse { results }))
}

// ─── MCP Context Files ──────────────────────────────────────────────────────

/// GET /api/mcps/context/:project_id — list MCP context files for a project
pub async fn list_contexts(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Json<ApiResponse<Vec<McpContextEntry>>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?.ok_or_else(|| {
                plugin_error(ApiErrorCode::PluginProjectMissing, "Project not found")
            })?;
            let files = mcp_scanner::list_mcp_context_files(&project.path);
            let entries: Vec<McpContextEntry> = files
                .into_iter()
                .map(|(slug, label)| {
                    let content =
                        mcp_scanner::read_mcp_context(&project.path, &slug).unwrap_or_default();
                    McpContextEntry {
                        slug,
                        label,
                        content,
                    }
                })
                .collect();
            Ok(entries)
        })
        .await;

    match result {
        Ok(entries) => Json(ApiResponse::ok(entries)),
        Err(e) => Json(plugin_failure(&e, ApiErrorCode::PluginReadFailed)),
    }
}

/// GET /api/mcps/context/:project_id/:slug — read a single MCP context file
pub async fn get_context(
    State(state): State<AppState>,
    Path((project_id, slug)): Path<(String, String)>,
) -> Json<ApiResponse<McpContextEntry>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?.ok_or_else(|| {
                plugin_error(ApiErrorCode::PluginProjectMissing, "Project not found")
            })?;
            let content = mcp_scanner::read_mcp_context(&project.path, &slug).map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    plugin_error(ApiErrorCode::PluginContextMissing, "Context file not found")
                } else {
                    plugin_error(
                        ApiErrorCode::PluginContextRead,
                        format!("Could not read the plugin context: {error}"),
                    )
                }
            })?;
            Ok(McpContextEntry {
                slug: slug.clone(),
                label: slug.replace('-', " "),
                content,
            })
        })
        .await;

    match result {
        Ok(entry) => Json(ApiResponse::ok(entry)),
        Err(e) => Json(plugin_failure(&e, ApiErrorCode::PluginReadFailed)),
    }
}

/// GET /api/mcps/host-discovery — scan host config files for MCPs declared
/// outside Kronn. Read-only: no DB writes, no file mutations.
///
/// Returns entries from `~/.claude.json`, `~/.gemini/settings.json`,
/// `~/.codex/config.toml`, `~/.copilot/mcp-config.json` with ownership
/// classification (`NotManaged` / `ManagedByMarker` / `ManagedByHash`).
pub async fn host_discovery(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<crate::core::host_mcp_discovery::DiscoveredHostMcp>>> {
    let secret = state.config.read().await.encryption_secret.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            Ok(crate::core::host_mcp_discovery::scan_all_host_mcps(
                conn,
                secret.as_deref(),
            ))
        })
        .await;

    match result {
        Ok(entries) => {
            match tokio::task::spawn_blocking(move || masked_host_entries(entries)).await {
                Ok(entries) => Json(ApiResponse::ok(entries)),
                Err(e) => Json(ApiResponse::err_coded(
                    ApiErrorCode::PluginScanFailed,
                    format!("Host discovery failed: {}", e),
                )),
            }
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginScanFailed,
            format!("Host discovery failed: {}", e),
        )),
    }
}

/// Host CLI entries with their launch masked: an entry Kronn synced carries
/// the stored launch (KT-2343).
fn masked_host_entries(
    mut entries: Vec<crate::core::host_mcp_discovery::DiscoveredHostMcp>,
) -> Vec<crate::core::host_mcp_discovery::DiscoveredHostMcp> {
    for entry in &mut entries {
        mask_transport(&mut entry.transport);
        for name in &mut entry.env_keys {
            *name = plugin_launch::listed_env_name(name);
        }
    }
    entries
}

#[derive(Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct AdoptHostMcpRequest {
    /// Source file as reported by host_discovery (e.g. "/home/user/.claude.json").
    pub source_file: String,
    /// Scope from host_discovery so we can disambiguate the same MCP name
    /// living in multiple Claude scopes (user vs local-per-project).
    pub scope: crate::core::host_mcp_discovery::HostScope,
    /// Entry name as it appears in the host file.
    pub name: String,
}

/// POST /api/mcps/host-discovery/adopt — register a host-declared MCP into
/// the Kronn registry. Read+write on DB, **never touches the host file**.
///
/// Behaviour:
/// - Re-scans the host file to find the entry (avoids stale-cache issues
///   if the user edited their file between `GET host-discovery` and clicking
///   "Adopt").
/// - Matches against the builtin registry by command+args; falls back to
///   `McpSource::HostImported` with a `host_imported:<name>` id of its own
///   launch ([`server_id_for`]).
/// - Creates an `McpConfig` written into no CLI file, not global, never
///   « Général », linked only to the one Kronn project a project-local Claude
///   entry names ([`adopted_projects`], KT-2333).
/// - Idempotent: an identical config (same server, args and env) is returned
///   instead of duplicated.
/// - A launch other than the catalogue's own asks for the strong confirmation
///   once one is enrolled; the proven adoption approves it (KT-2355).
#[allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it
pub async fn adopt_host_mcp(
    State(state): State<AppState>,
    strong: crate::api::strong_confirm::Strong,
    Json(req): Json<AdoptHostMcpRequest>,
) -> Result<Json<ApiResponse<McpConfigDisplay>>, Response> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Ok(Json(missing_plugin_key())),
    };
    drop(config_read);

    let req = Arc::new(req);
    let adopt = |proven: bool| {
        let (database, req, secret) = (state.db.clone(), Arc::clone(&req), secret.clone());
        async move {
            database
                .with_conn(move |conn| {
                    // Re-scan host to find the entry — never trust the request's
                    // payload to declare the env, hash, etc. (defence in depth: a
                    // malicious request could otherwise inject arbitrary env values).
                    let discovered =
                        crate::core::host_mcp_discovery::scan_all_host_mcps(conn, Some(&secret));
                    let entry = discovered
                        .iter()
                        .find(|d| {
                            d.source_file == req.source_file
                                && d.scope == req.scope
                                && d.name == req.name
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "Entry '{}' not found in {} — re-scan and retry",
                                req.name,
                                req.source_file
                            )
                        })?;

                    // Re-read the env values from the host file. The discovery struct
                    // intentionally does not expose env values, so we re-parse here.
                    let env_values = read_host_entry_env(&req.source_file, &req.scope, &req.name)?;
                    plugin_launch::check_env(&env_values)?;
                    adopt_entry(conn, entry, &env_values, &secret, proven)
                })
                .await
        }
    };
    let result = match adopt(false).await {
        Ok(Judged::NeedsProof) => {
            strong.require(&state).await?;
            adopt(true).await
        }
        judged => judged,
    };

    Ok(match result {
        Ok(Judged::Saved(display)) => Json(ApiResponse::ok(display)),
        Ok(Judged::NeedsProof) => return Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Json(write_failure(&e, "Adopt failed: ")),
    })
}

/// Registers one discovered host entry. Kept apart from the route so the
/// scope it gets can be tested without a real home directory.
fn adopt_entry(
    conn: &Connection,
    entry: &crate::core::host_mcp_discovery::DiscoveredHostMcp,
    env_values: &std::collections::HashMap<String, String>,
    secret: &str,
    proven: bool,
) -> anyhow::Result<Judged<McpConfigDisplay>> {
    // Match against builtin registry. The matching rule is the same as
    // the existing `.mcp.json` detection path (`refresh` endpoint):
    // command+args identity for stdio, url for SSE/Streamable.
    let reg = registry::builtin_registry();
    let registry_match = match_registry_by_transport(&entry.transport, &reg);

    // Build the McpServer (registry hit reuses existing id; miss gets a
    // "host_imported:<name>" id of its own launch).
    let server = match registry_match {
        Some(def) => McpServer {
            id: def.id.clone(),
            name: def.name.clone(),
            description: def.description.clone(),
            transport: def.transport.clone(),
            source: McpSource::Registry,
            api_spec: def.api_spec.clone(),
        },
        None => McpServer {
            id: server_id_for(
                conn,
                &format!("host_imported:{}", entry.name),
                &entry.transport,
                secret,
            )?
            .ok_or_else(|| anyhow::anyhow!("Every server id of '{}' is taken", entry.name))?,
            name: entry.name.clone(),
            description: format!("Adopted from {}", entry.source_file),
            transport: entry.transport.clone(),
            source: McpSource::HostImported,
            api_spec: None,
        },
    };

    // Already adopted: return the identical config before any row is written,
    // flagged so the notice names its own scope (KT-2333). Only for a launch
    // every reader sees whole (KT-2343).
    let hash = db::mcps::compute_config_hash(&server, env_values, None, secret);
    let keys: Vec<String> = env_values.keys().cloned().collect();
    // An adopted config is written to no CLI file.
    let needs_approval =
        plugin_launch::needs_approval_of(&server, None, &keys, Some(env_values), false);
    let identical = if shows_everything(&server, None, env_values) {
        db::mcps::find_identical_config(conn, &hash, &server.id, None, env_values, secret)?
    } else {
        None
    };
    if let Some(existing) = identical {
        if !launch_approved(conn, &server, &existing, Some(env_values), secret)? {
            if !proven {
                return Ok(Judged::NeedsProof);
            }
            db::mcps::approve_current_launch(conn, &existing.id, secret)?;
            mcp_scanner::sync_all_projects(conn, secret);
        }
        let mut display = config_display(conn, &existing.id)?
            .ok_or_else(|| anyhow::anyhow!("Existing config disappeared"))?;
        display.merged_into_existing = Some(existing.id);
        return Ok(Judged::Saved(display));
    }
    if needs_approval && !proven {
        return Ok(Judged::NeedsProof);
    }
    db::mcps::upsert_server(conn, &server)?;

    let project_ids = adopted_projects(&entry.scope, &db::projects::list_projects(conn)?);

    // Encrypt env + insert
    let env_encrypted =
        db::mcps::encrypt_env(env_values, secret).map_err(|e| anyhow::anyhow!("Encrypt: {}", e))?;
    let env_keys: Vec<String> = env_values.keys().cloned().collect();

    let mut new_config = McpConfig {
        id: Uuid::new_v4().to_string(),
        server_id: server.id.clone(),
        label: entry.name.clone(),
        env_keys,
        env_encrypted,
        args_override: None,
        is_global: false,
        include_general: false,
        config_hash: hash,
        project_ids,
        // Written into no CLI file: one CLI's entry would reach all four.
        host_sync: HostSyncMode::None,
    };
    new_config.label = free_label(conn, &new_config)?;
    db::mcps::insert_config(conn, &new_config)?;
    if needs_approval {
        db::mcps::approve_current_launch(conn, &new_config.id, secret)?;
    }

    config_display(conn, &new_config.id)?
        .map(Judged::Saved)
        .ok_or_else(|| anyhow::anyhow!("Inserted config not found in display list"))
}

/// The Kronn project an adopted entry goes to: for a Claude entry local to one
/// project, the single Kronn project at that path; none when the path is empty
/// or names several projects, and none for a user-level entry (KT-2333).
fn adopted_projects(
    scope: &crate::core::host_mcp_discovery::HostScope,
    projects: &[crate::models::Project],
) -> Vec<String> {
    use crate::core::host_mcp_discovery::HostScope;
    let HostScope::ClaudeLocal { project_path } = scope else {
        return Vec::new();
    };
    let wanted = project_path.trim_end_matches(['/', '\\']);
    if wanted.is_empty() {
        return Vec::new();
    }
    let linked: Vec<String> = projects
        .iter()
        .filter(|project| project.path.trim_end_matches(['/', '\\']) == wanted)
        .map(|project| project.id.clone())
        .collect();
    if linked.len() == 1 {
        linked
    } else {
        Vec::new()
    }
}

/// The id of a non-catalogue server, so a namesake never rewrites a config's
/// command, args or URL: the server of this launch under `base` or one of its
/// forks, else the first free of `base`, `base@<digest>`, `base@<full digest>`
/// and numbered forks. The digest is keyed: an id never fingerprints the args.
/// `None` when every candidate is taken (KT-2333).
fn server_id_for(
    conn: &Connection,
    base: &str,
    transport: &McpTransport,
    secret: &str,
) -> anyhow::Result<Option<String>> {
    let wanted = db::mcps::launch_identity(transport, None, base);
    let servers = db::mcps::list_servers(conn)?;
    // Any fork of `base`, its digest keyed by an older secret included.
    let same_launch = servers.iter().find(|server| {
        is_fork_of(&server.id, base)
            && db::mcps::launch_identity(&server.transport, None, &server.id) == wanted
    });
    if let Some(server) = same_launch {
        return Ok(Some(server.id.clone()));
    }
    let digest = crate::core::crypto::secret_keyed_digest(
        secret,
        b"kronn-server-fork",
        wanted.to_string().as_bytes(),
    );
    if digest.len() < 16 {
        anyhow::bail!("No new server of `{base}` can be named: the instance key does not parse");
    }
    let candidates: Vec<String> = [
        base.to_string(),
        format!("{base}@{}", &digest[..16]),
        format!("{base}@{digest}"),
    ]
    .into_iter()
    .chain((2..=9).map(|n| format!("{base}@{digest}-{n}")))
    .collect();
    Ok(candidates
        .into_iter()
        .find(|id| servers.iter().all(|server| server.id != *id)))
}

/// True when two configs reach one file: a project, the general one or the
/// local CLIs' own.
fn reach_overlaps(a: &McpConfig, b: &McpConfig) -> bool {
    let projects = |c: &McpConfig| c.is_global || !c.project_ids.is_empty();
    (a.is_global && projects(b))
        || (b.is_global && projects(a))
        || a.project_ids.iter().any(|id| b.project_ids.contains(id))
        || (a.include_general && b.include_general)
        || (mcp_scanner::should_host_sync(a) && mcp_scanner::should_host_sync(b))
}

/// The reach `new` gains over `old`, as a config to check for namesakes: all
/// of it when the name changes, even to one of the same slug.
fn added_reach(old: &McpConfig, new: &McpConfig) -> McpConfig {
    let mut added = new.clone();
    if old.label != new.label {
        return added;
    }
    added.is_global = new.is_global && !old.is_global;
    added.include_general = new.include_general && !old.include_general;
    if mcp_scanner::should_host_sync(old) {
        added.host_sync = HostSyncMode::None;
    }
    added
        .project_ids
        .retain(|id| !old.is_global && !old.project_ids.contains(id));
    added
}

/// The plugin `candidate` would share a name with in a file both reach, or
/// `anywhere`, where neither would then be written (KT-2333). Names compare as
/// Codex keys them.
fn namesake_of(
    conn: &Connection,
    candidate: &McpConfig,
    anywhere: bool,
) -> anyhow::Result<Option<McpConfig>> {
    let servers: std::collections::HashMap<String, McpServer> = db::mcps::list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let written = |config: &McpConfig| {
        servers
            .get(&config.server_id)
            .is_some_and(|server| !matches!(server.transport, McpTransport::ApiOnly))
    };
    if !written(candidate) {
        return Ok(None);
    }
    let name = mcp_scanner::slugify_label(&candidate.label);
    Ok(db::mcps::list_configs(conn)?.into_iter().find(|other| {
        other.id != candidate.id
            && written(other)
            && mcp_scanner::slugify_label(&other.label) == name
            && (anywhere || reach_overlaps(candidate, other))
    }))
}

/// Refuses a plugin whose name another one already holds where both reach.
fn refuse_namesake(conn: &Connection, candidate: &McpConfig) -> anyhow::Result<()> {
    if let Some(other) = namesake_of(conn, candidate, false)? {
        if other.label == candidate.label {
            anyhow::bail!(
                "A plugin named « {} » already reaches these projects: both would reach the \
                 same files, where neither could then be written. Rename one of them.",
                other.label
            );
        }
        anyhow::bail!(
            "The name « {} » is too close to the plugin « {} »: both would reach the same \
             files, where neither could then be written. Rename one of them.",
            candidate.label,
            other.label
        );
    }
    Ok(())
}

/// The first of `label`, `label (2)`, `label (3)`… no plugin holds where
/// `candidate` reaches.
fn free_label(conn: &Connection, candidate: &McpConfig) -> anyhow::Result<String> {
    first_free_label(conn, candidate, false)
}

/// The first such name no written plugin holds, whatever its scope: an import
/// has none yet, and its first scope must never clash.
pub(crate) fn free_label_anywhere(
    conn: &Connection,
    candidate: &McpConfig,
) -> anyhow::Result<String> {
    first_free_label(conn, candidate, true)
}

fn first_free_label(
    conn: &Connection,
    candidate: &McpConfig,
    anywhere: bool,
) -> anyhow::Result<String> {
    let mut probe = candidate.clone();
    for n in 1..=99 {
        if n > 1 {
            probe.label = format!("{} ({n})", candidate.label);
        }
        if namesake_of(conn, &probe, anywhere)?.is_none() {
            return Ok(probe.label);
        }
    }
    Ok(format!(
        "{} ({})",
        candidate.label,
        &probe.id[..8.min(probe.id.len())]
    ))
}

/// A fork suffix as `server_id_for` writes it: 16 or 64 hex digits, the
/// latter with an optional `-2` to `-9`.
fn is_fork_suffix(suffix: &str) -> bool {
    let hex = |digest: &str| digest.bytes().all(|b| b.is_ascii_hexdigit());
    match suffix.split_once('-') {
        None => matches!(suffix.len(), 16 | 64) && hex(suffix),
        Some((digest, n)) => {
            digest.len() == 64
                && hex(digest)
                && matches!(n, "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        }
    }
}

/// True when `id` is `base` or one of its forks.
fn is_fork_of(id: &str, base: &str) -> bool {
    id == base
        || id
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('@'))
            .is_some_and(is_fork_suffix)
}

/// The base of a fork `server_id_for` made, under the prefixes it forks;
/// every other stored id is its own base.
fn fork_base(id: &str) -> &str {
    if !(id.starts_with("detected:") || id.starts_with("host_imported:")) {
        return id;
    }
    match id.rsplit_once('@') {
        Some((base, suffix)) if is_fork_suffix(suffix) => base,
        _ => id,
    }
}

/// A `.mcp.json` entry as its file declares it (KT-2333).
struct Declaration<'a> {
    name: &'a str,
    launch: serde_json::Value,
    env: &'a std::collections::HashMap<String, String>,
    /// Kronn wrote that name there: the user changed Kronn's own entry.
    owned: bool,
}

/// Launches equal as a `.mcp.json` entry shows them: a url entry is an Sse or
/// a Streamable plugin of that url alike.
fn same_written_launch(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    let url = |launch: &serde_json::Value| match launch[0].as_str() {
        Some("sse" | "streamable") => Some(launch[1].clone()),
        _ => None,
    };
    a == b || url(a).is_some_and(|url_a| url(b) == Some(url_a))
}

/// The configs labelled `name` reaching the project with this launch: the
/// ones Kronn writes under that name there. A config whose launch hides
/// anything from its readers (a masked argument, command or address) is left
/// out: a names-only sidecar can be planted, and its answer would confirm a
/// guess at it (KT-2343).
fn namesakes_writing(
    conn: &Connection,
    project_id: &str,
    name: &str,
    transport: &McpTransport,
) -> anyhow::Result<Vec<McpConfig>> {
    let servers: std::collections::HashMap<String, McpServer> = db::mcps::list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let launch = db::mcps::launch_identity(transport, None, "");
    Ok(db::mcps::list_configs(conn)?
        .into_iter()
        .filter(|config| {
            config.label == name
                && (config.is_global || config.project_ids.iter().any(|id| id == project_id))
                && servers.get(&config.server_id).is_some_and(|server| {
                    shows_everything(
                        server,
                        config.args_override.as_ref(),
                        &std::collections::HashMap::new(),
                    ) && same_written_launch(
                        &db::mcps::effective_launch(server, config.args_override.as_ref()),
                        &launch,
                    )
                })
        })
        .collect())
}

/// For a sidecar older than its digests: true when the entry `name` is what
/// Kronn writes there, with this env, or for a config whose env cannot be
/// read (no decision on it).
fn written_by_kronn(
    conn: &Connection,
    project_id: &str,
    name: &str,
    transport: &McpTransport,
    env: &std::collections::HashMap<String, String>,
    secret: &str,
) -> anyhow::Result<bool> {
    Ok(namesakes_writing(conn, project_id, name, transport)?
        .iter()
        .any(|config| {
            db::mcps::decrypt_env(&config.env_encrypted, secret)
                .map_or(true, |stored| stored == *env)
        }))
}

/// True when the sync keeps the entry `name` for a config it cannot decrypt,
/// whatever its launch: a rescan takes it neither as a new plugin nor as a rotation (KT-2333).
fn kept_for_unreadable(
    conn: &Connection,
    project_id: &str,
    name: &str,
    secret: &str,
) -> anyhow::Result<bool> {
    let servers = db::mcps::list_servers(conn)?;
    let servers: std::collections::HashMap<String, &McpServer> = servers
        .iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let configs = db::mcps::configs_for_project(conn, project_id)?;
    Ok(mcp_scanner::unreadable_labels(&configs, &servers, secret).contains(name))
}

/// True when a config labelled `name` reaching the project runs a Streamable
/// server of this `url`, or of any url when `any_url`. An address every reader
/// sees masked is compared as shown, or the answer would confirm a guess at it,
/// and then a detected config never vouches: it was made from that file, so it
/// would keep a guess Streamable once its namesake is gone (KT-2343).
fn streamable_of(
    conn: &Connection,
    project_id: &str,
    name: &str,
    url: &str,
    any_url: bool,
) -> anyhow::Result<bool> {
    let streamable: std::collections::HashMap<String, (String, bool)> =
        db::mcps::list_servers(conn)?
            .into_iter()
            .filter_map(|server| match server.transport {
                McpTransport::Streamable { url } => Some((
                    server.id,
                    (url, matches!(server.source, McpSource::Detected)),
                )),
                _ => None,
            })
            .collect();
    Ok(db::mcps::list_configs(conn)?.iter().any(|config| {
        config.label == name
            && (config.is_global || config.project_ids.iter().any(|id| id == project_id))
            && streamable
                .get(&config.server_id)
                .is_some_and(|(served, detected)| {
                    any_url
                        || if masked_url(served) {
                            !detected && shown_url(served) == shown_url(url)
                        } else {
                            served == url
                        }
                })
    }))
}

/// Unlinks from the project each config its file's entry supersedes, a
/// Detected one of that declared name, or the one Kronn wrote under it, whose
/// launch or env the file no longer declares: a rotated credential is never
/// written back (KT-2333). An env it cannot read decides nothing. Returns how
/// many it unlinked.
fn unlink_rotated(
    conn: &Connection,
    project_id: &str,
    declared: &Declaration,
    keep_id: &str,
    secret: &str,
) -> anyhow::Result<usize> {
    let servers: std::collections::HashMap<String, McpServer> = db::mcps::list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let base = format!("detected:{}", declared.name);
    let mut unlinked = 0;
    for config in db::mcps::list_configs(conn)? {
        if config.id == keep_id || !config.project_ids.iter().any(|id| id == project_id) {
            continue;
        }
        let Some(server) = servers.get(&config.server_id) else {
            continue;
        };
        let same_name = (matches!(server.source, McpSource::Detected)
            && is_fork_of(&server.id, &base))
            || (declared.owned && config.label == declared.name);
        // An override, even one equal to the file's args, is not the file's launch,
        // and a masked launch is never taken as the file's: keeping it linked
        // would confirm a guess at what every reader sees masked (KT-2343).
        let same = config.args_override.is_none()
            && shows_everything(server, None, &std::collections::HashMap::new())
            && same_written_launch(
                &db::mcps::effective_launch(server, config.args_override.as_ref()),
                &declared.launch,
            )
            && db::mcps::decrypt_env(&config.env_encrypted, secret)
                .map_or(true, |env| env == *declared.env);
        if same_name && !same {
            db::mcps::unlink_config_project(conn, &config.id, project_id)?;
            unlinked += 1;
        }
    }
    Ok(unlinked)
}

/// Read env values for a single entry from the host file. Phase 2 only —
/// once Phase 3's outbound sync ships, we'll factor this through the trait.
fn read_host_entry_env(
    source_file: &str,
    scope: &crate::core::host_mcp_discovery::HostScope,
    name: &str,
) -> anyhow::Result<std::collections::HashMap<String, String>> {
    use crate::core::host_mcp_discovery::HostScope;
    let raw = std::fs::read_to_string(source_file)
        .map_err(|e| anyhow::anyhow!("Read {}: {}", source_file, e))?;

    match scope {
        HostScope::ClaudeUser | HostScope::Gemini | HostScope::Copilot => {
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            let entry = v
                .get("mcpServers")
                .and_then(|o| o.get(name))
                .ok_or_else(|| anyhow::anyhow!("Entry '{}' not found", name))?;
            extract_env_from_json(entry)
        }
        HostScope::ClaudeLocal { project_path } => {
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            let entry = v
                .get("projects")
                .and_then(|p| p.get(project_path))
                .and_then(|o| o.get("mcpServers"))
                .and_then(|o| o.get(name))
                .ok_or_else(|| {
                    anyhow::anyhow!("Entry '{}' not found in projects[{}]", name, project_path)
                })?;
            extract_env_from_json(entry)
        }
        HostScope::Codex => {
            // toml 1.x: parse Document into Table directly.
            // Not `?`: a toml error's Display prints the offending source line
            // (an env token), and this error reaches the API response.
            let v: toml::Table = raw.parse().map_err(|e: toml::de::Error| {
                anyhow::anyhow!(
                    "Cannot parse {}: {}",
                    source_file,
                    crate::core::redact::toml_error_summary(&raw, &e)
                )
            })?;
            let entry = v
                .get("mcp_servers")
                .and_then(|o| o.get(name))
                .and_then(|v| v.as_table())
                .ok_or_else(|| anyhow::anyhow!("Entry '{}' not found", name))?;
            let mut env = std::collections::HashMap::new();
            if let Some(t) = entry.get("env").and_then(|v| v.as_table()) {
                for (k, v) in t {
                    if let Some(s) = v.as_str() {
                        env.insert(k.clone(), s.to_string());
                    }
                }
            }
            Ok(env)
        }
    }
}

fn extract_env_from_json(
    entry: &serde_json::Value,
) -> anyhow::Result<std::collections::HashMap<String, String>> {
    let mut env = std::collections::HashMap::new();
    if let Some(obj) = entry.get("env").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                env.insert(k.clone(), s.to_string());
            }
        }
    }
    Ok(env)
}

/// Match a discovered transport against the builtin registry by structural
/// equality (command+args for stdio, url for remote). Pulled out so both
/// the existing `refresh` flow and the new `adopt` flow share a single
/// matching policy.
fn match_registry_by_transport<'a>(
    transport: &McpTransport,
    reg: &'a [McpDefinition],
) -> Option<&'a McpDefinition> {
    reg.iter().find(|def| match (&def.transport, transport) {
        (
            McpTransport::Stdio {
                command: c1,
                args: a1,
            },
            McpTransport::Stdio {
                command: c2,
                args: a2,
            },
        ) => c1 == c2 && a1 == a2,
        (McpTransport::Sse { url: u1 }, McpTransport::Sse { url: u2 }) => u1 == u2,
        (McpTransport::Streamable { url: u1 }, McpTransport::Streamable { url: u2 }) => u1 == u2,
        _ => false,
    })
}

/// PUT /api/mcps/context/:project_id/:slug — update a MCP context file
pub async fn update_context(
    State(state): State<AppState>,
    Path((project_id, slug)): Path<(String, String)>,
    Json(req): Json<UpdateMcpContextRequest>,
) -> Json<ApiResponse<()>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?.ok_or_else(|| {
                plugin_error(ApiErrorCode::PluginProjectMissing, "Project not found")
            })?;
            mcp_scanner::write_mcp_context(&project.path, &slug, &req.content)
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(())
        })
        .await;

    match result {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => Json(plugin_failure(&e, ApiErrorCode::PluginContextSave)),
    }
}

/// Build the `customized_contexts` list: "slug:projectId" pairs where the context
/// file has been customized (not the default template).
fn build_customized_contexts(
    configs: &[McpConfigDisplay],
    projects: &[crate::models::Project],
) -> Vec<String> {
    let mut result = Vec::new();
    for cfg in configs {
        let slug = mcp_scanner::slugify_label(&cfg.label);
        let project_ids: Vec<&str> = if cfg.is_global {
            projects.iter().map(|p| p.id.as_str()).collect()
        } else {
            cfg.project_ids.iter().map(|s| s.as_str()).collect()
        };
        for pid in project_ids {
            if let Some(project) = projects.iter().find(|p| p.id == pid) {
                if let Ok(content) = mcp_scanner::read_mcp_context(&project.path, &slug) {
                    if !mcp_scanner::is_default_mcp_context(&content) {
                        result.push(format!("{}:{}", slug, pid));
                    }
                }
            }
        }
    }
    result
}

/// What a dedup pass did: the rows it removed, and the labels it left on
/// several configs because their credentials differ (KT-2333).
struct DedupOutcome {
    deleted: usize,
    label_clashes: Vec<String>,
}

/// Merge duplicate configs: by config_hash, by label+server_id, and a
/// `detected:*` config into the catalogue config of the same label. Every merge
/// needs a launch every reader sees whole with no env (KT-2343), the same launch
/// as stored (command, override or none, and effective args; or URL) and the
/// same decrypted env: a hash or a label only proposes a candidate, and an env
/// that cannot be decrypted never merges (KT-2333). Keeps
/// the first (or the catalogue one), merges project linkages, deletes the rest.
/// Returns the rescan report's `configs_deleted` count and its `label_clashes`.
fn dedup_configs(conn: &Connection, secret: &str) -> anyhow::Result<DedupOutcome> {
    use std::collections::{BTreeSet, HashMap, HashSet};
    let configs = db::mcps::list_configs(conn)?;
    let servers: HashMap<String, McpServer> = db::mcps::list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let envs: HashMap<&str, Option<HashMap<String, String>>> = configs
        .iter()
        .map(|config| {
            let env = db::mcps::decrypt_env(&config.env_encrypted, secret).ok();
            (config.id.as_str(), env)
        })
        .collect();
    // The launch as stored: an override equal to the server's args is not `None`,
    // or a merge would confirm a guess at args every reader is shown masked (KT-2343).
    let launch = |config: &McpConfig| {
        servers.get(&config.server_id).map(|server| {
            (
                db::mcps::effective_launch(server, config.args_override.as_ref()),
                config.args_override.is_some(),
            )
        })
    };
    // Only a launch every reader sees whole merges, on both sides: a URL's launch
    // leaves its override out (KT-2343).
    let shown: HashSet<&str> = configs
        .iter()
        .filter(
            |config| match (servers.get(&config.server_id), envs.get(config.id.as_str())) {
                (Some(server), Some(Some(env))) => {
                    shows_everything(server, config.args_override.as_ref(), env)
                }
                _ => false,
            },
        )
        .map(|config| config.id.as_str())
        .collect();
    let same_launch = |left: &McpConfig, right: &McpConfig| {
        shown.contains(left.id.as_str())
            && shown.contains(right.id.as_str())
            && matches!((launch(left), launch(right)), (Some(a), Some(b)) if a == b)
            && matches!(
                (envs.get(left.id.as_str()), envs.get(right.id.as_str())),
                (Some(Some(a)), Some(Some(b))) if a == b
            )
    };
    let mut to_delete: Vec<(String, String)> = vec![]; // (dup_id, keeper_id)
    let mut label_clashes: BTreeSet<String> = Default::default();

    // Pass 1: same config_hash and server → exact duplicates.
    {
        let mut seen: HashMap<&str, Vec<&McpConfig>> = HashMap::new();
        for config in &configs {
            let keepers = seen.entry(config.config_hash.as_str()).or_default();
            match keepers
                .iter()
                .find(|keeper| keeper.server_id == config.server_id && same_launch(keeper, config))
            {
                Some(keeper) => to_delete.push((config.id.clone(), keeper.id.clone())),
                None => keepers.push(config),
            }
        }
    }

    // Pass 2: same label (case-insensitive) + same base server id → duplicates.
    // Covers: both detected (keep first) and both catalogue with the same
    // server_id (keep first — happens after migration).
    {
        let mut seen: HashMap<(String, String), Vec<&McpConfig>> = HashMap::new();
        let already_deleted: HashSet<String> = to_delete.iter().map(|(d, _)| d.clone()).collect();

        for config in &configs {
            if already_deleted.contains(&config.id) {
                continue;
            }
            // A fork shares its base: a rotated launch is a clash, not a stranger.
            let key = (
                config.label.to_lowercase(),
                fork_base(&config.server_id).to_string(),
            );
            let keepers = seen.entry(key).or_default();
            if let Some(keeper) = keepers.iter().find(|keeper| same_launch(keeper, config)) {
                to_delete.push((config.id.clone(), keeper.id.clone()));
            } else {
                if !keepers.is_empty() {
                    label_clashes.insert(config.label.clone());
                }
                keepers.push(config);
            }
        }

        // A detected:X merges only into a catalogue config labelled X, the name
        // its file declares, whatever its own label.
        let declared = |config: &McpConfig| {
            fork_base(&config.server_id)
                .strip_prefix("detected:")
                .unwrap_or(&config.label)
                .to_lowercase()
        };
        let already_deleted: HashSet<String> = to_delete.iter().map(|(d, _)| d.clone()).collect();
        let mut label_to_registry: HashMap<String, Vec<&McpConfig>> = HashMap::new();
        for config in &configs {
            let catalogue = servers
                .get(&config.server_id)
                .is_some_and(|server| matches!(server.source, McpSource::Registry));
            if !already_deleted.contains(&config.id) && catalogue {
                label_to_registry
                    .entry(config.label.to_lowercase())
                    .or_default()
                    .push(config);
            }
        }
        for config in &configs {
            if already_deleted.contains(&config.id) || !config.server_id.starts_with("detected:") {
                continue;
            }
            let Some(keepers) = label_to_registry.get(&declared(config)) else {
                continue;
            };
            match keepers.iter().find(|keeper| same_launch(keeper, config)) {
                Some(keeper) => to_delete.push((config.id.clone(), keeper.id.clone())),
                None => {
                    label_clashes.insert(config.label.clone());
                }
            }
        }
    }
    for label in &label_clashes {
        tracing::warn!(
            "MCP configs labelled '{}' launch differently: kept apart",
            label
        );
    }

    for (dup_id, keeper_id) in &to_delete {
        // Read back: an earlier merge in this loop may have linked projects to it.
        let Some(dup) = db::mcps::get_config(conn, dup_id)? else {
            continue;
        };
        for pid in &dup.project_ids {
            db::mcps::link_config_project(conn, keeper_id, pid)?;
        }
        if dup.is_global {
            conn.execute(
                "UPDATE mcp_configs SET is_global = 1 WHERE id = ?1",
                params![keeper_id],
            )?;
        }
        if dup.include_general {
            conn.execute(
                "UPDATE mcp_configs SET include_general = 1 WHERE id = ?1",
                params![keeper_id],
            )?;
        }
        // An approval of this very launch follows it to the keeper (KT-2355).
        if let Some(mark) = db::mcps::launch_marks(conn)?.remove(dup_id) {
            if db::mcps::launch_to_approve(conn, keeper_id, secret)?.as_deref() == Some(&*mark) {
                db::mcps::approve_launch(conn, keeper_id, &mark)?;
            }
        }
        db::mcps::delete_config(conn, dup_id)?;
        tracing::info!("Deduped MCP config {} (merged into {})", dup_id, keeper_id);
    }

    Ok(DedupOutcome {
        deleted: to_delete.len(),
        label_clashes: label_clashes.into_iter().collect(),
    })
}

/// Returns true if `command` is a well-known MCP launcher (npx, uvx, python, …).
/// Anything else is allowed but logged as a supply-chain warning so the user
/// notices when an imported `.mcp.json` declares an unusual binary.
///
/// Strips a directory path so absolute commands like `/usr/bin/python3` still
/// match `python3`. Handles both Unix (`/`) and Windows (`\`) separators
/// because the .mcp.json may have been authored on the other platform.
fn is_well_known_mcp_command(cmd: &str) -> bool {
    // Manually find the last path separator — `Path::file_name` only knows
    // about the host OS separator, so on Linux it can't extract the basename
    // from "C:\\Program Files\\nodejs\\node.exe".
    let basename_start = cmd.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
    let basename = &cmd[basename_start..];
    let basename = basename
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat")
        .trim_end_matches(".ps1");

    matches!(
        basename,
        "npx"
            | "node"
            | "uvx"
            | "uv"
            | "python"
            | "python3"
            | "python3.10"
            | "python3.11"
            | "python3.12"
            | "python3.13"
            | "pipx"
            | "deno"
            | "bun"
            | "bunx"
            | "docker"
            | "podman"
    )
}

#[cfg(all(test, feature = "full-tests"))]
mod adopt_tests {
    use super::*;
    use crate::core::host_mcp_discovery::HostScope;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn read_env_from_claude_user_scope() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(
            &claude,
            r#"{
            "mcpServers": {
                "linear": {
                    "command": "npx",
                    "env": { "LINEAR_API_KEY": "secret-value", "LINEAR_TEAM": "kronn" }
                }
            }
        }"#,
        )
        .unwrap();

        let env = read_host_entry_env(claude.to_str().unwrap(), &HostScope::ClaudeUser, "linear")
            .unwrap();
        assert_eq!(env.get("LINEAR_API_KEY"), Some(&"secret-value".to_string()));
        assert_eq!(env.get("LINEAR_TEAM"), Some(&"kronn".to_string()));
    }

    #[test]
    fn read_env_from_claude_local_scope() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(
            &claude,
            r#"{
            "projects": {
                "/my/repo": {
                    "mcpServers": {
                        "github": {
                            "command": "uvx",
                            "env": { "GITHUB_TOKEN": "ghp_xxx" }
                        }
                    }
                }
            }
        }"#,
        )
        .unwrap();

        let env = read_host_entry_env(
            claude.to_str().unwrap(),
            &HostScope::ClaudeLocal {
                project_path: "/my/repo".into(),
            },
            "github",
        )
        .unwrap();
        assert_eq!(env.get("GITHUB_TOKEN"), Some(&"ghp_xxx".to_string()));
    }

    #[test]
    fn read_env_from_codex_toml() {
        let tmp = TempDir::new().unwrap();
        let codex = tmp.path().join("config.toml");
        fs::write(
            &codex,
            r#"
[mcp_servers.atlassian]
command = "uvx"
[mcp_servers.atlassian.env]
ATL_TOKEN = "tok-1"
ATL_USER = "alice"
"#,
        )
        .unwrap();

        let env =
            read_host_entry_env(codex.to_str().unwrap(), &HostScope::Codex, "atlassian").unwrap();
        assert_eq!(env.get("ATL_TOKEN"), Some(&"tok-1".to_string()));
        assert_eq!(env.get("ATL_USER"), Some(&"alice".to_string()));
    }

    /// KT-1528 — a half-written ~/.codex/config.toml: the adopt error reaches the
    /// API response, so it must say where the file is broken, not print the
    /// offending line (an env token).
    #[test]
    fn an_unreadable_codex_toml_error_never_echoes_its_env_tokens() {
        let tmp = TempDir::new().unwrap();
        let codex = tmp.path().join("config.toml");
        for broken in [
            "[mcp_servers.gh.env]\nGITHUB_TOKEN = \"ghp_secret\n",
            "[mcp_servers.gh.env]\nGITHUB_TOKEN = \"ghp_secret\" x\n",
        ] {
            fs::write(&codex, broken).unwrap();
            let error =
                read_host_entry_env(codex.to_str().unwrap(), &HostScope::Codex, "gh").unwrap_err();
            let shown = format!("Adopt failed: {error}");
            let chain = format!("{error:?}");
            for text in [&shown, &chain] {
                assert!(text.contains("line 2"), "{text}");
                assert!(!text.contains("ghp_secret"), "{text}");
                assert!(!text.contains("GITHUB_TOKEN"), "{text}");
            }
        }
    }

    #[test]
    fn read_env_missing_entry_returns_error() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(&claude, r#"{"mcpServers":{}}"#).unwrap();

        let result = read_host_entry_env(claude.to_str().unwrap(), &HostScope::ClaudeUser, "ghost");
        assert!(result.is_err());
    }

    #[test]
    fn registry_match_by_transport() {
        let reg = vec![McpDefinition {
            id: "linear".into(),
            name: "Linear".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@linear/mcp".into()],
            },
            env_keys: vec![],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: "Test".into(),
            official: false,
            alt_packages: vec![],
            default_context: None,
            api_spec: None,
        }];

        let probe = McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "@linear/mcp".into()],
        };
        assert!(match_registry_by_transport(&probe, &reg).is_some());

        let no_match = McpTransport::Stdio {
            command: "node".into(),
            args: vec!["other.js".into()],
        };
        assert!(match_registry_by_transport(&no_match, &reg).is_none());
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod command_safety_tests {
    use super::is_well_known_mcp_command;

    #[test]
    fn well_known_launchers_are_accepted() {
        for cmd in ["npx", "uvx", "python3", "node", "deno", "bun"] {
            assert!(
                is_well_known_mcp_command(cmd),
                "{} should be well-known",
                cmd
            );
        }
    }

    #[test]
    fn absolute_paths_match_basename() {
        assert!(is_well_known_mcp_command("/usr/local/bin/uvx"));
        assert!(is_well_known_mcp_command("/opt/homebrew/bin/python3"));
    }

    #[test]
    fn windows_extensions_are_stripped() {
        assert!(is_well_known_mcp_command("npx.cmd"));
        assert!(is_well_known_mcp_command(
            "C:\\Program Files\\nodejs\\node.exe"
        ));
    }

    #[test]
    fn arbitrary_commands_are_flagged() {
        assert!(!is_well_known_mcp_command("bash"));
        assert!(!is_well_known_mcp_command("sh"));
        assert!(!is_well_known_mcp_command("curl"));
        assert!(!is_well_known_mcp_command("/tmp/evil-binary"));
    }
}

/// Migrate old `detected:*` servers to registry IDs.
/// Re-points mcp_configs.server_id from the old ID to the registry ID. Kronn
/// moves the launch, not a caller: each approval follows it (KT-2355).
fn migrate_detected_to_registry(
    conn: &Connection,
    reg: &[McpDefinition],
    secret: &str,
    enrolled: bool,
) -> anyhow::Result<()> {
    let servers = db::mcps::list_servers(conn)?;

    for server in &servers {
        if !server.id.starts_with("detected:") {
            continue;
        }

        // Only the exact launch: a package-name match would rewrite the
        // command or drop the args of every config of this server (KT-2333).
        let matched = match_registry_by_transport(&server.transport, reg);

        if let Some(def) = matched {
            if def.id == server.id {
                continue; // already correct
            }

            tracing::info!("Migrating MCP server {} -> {}", server.id, def.id);

            // Upsert the registry server
            let new_server = McpServer {
                id: def.id.clone(),
                name: def.name.clone(),
                description: def.description.clone(),
                transport: def.transport.clone(),
                source: McpSource::Registry,
                api_spec: def.api_spec.clone(),
            };
            // A detected row was no catalogue entry: no launch of it was Kronn's own.
            let approved = db::mcps::carried_launch_ids(conn, server, None, secret, enrolled)?;
            db::mcps::upsert_server(conn, &new_server)?;

            // Re-point configs from old server_id to new
            conn.execute(
                "UPDATE mcp_configs SET server_id = ?1 WHERE server_id = ?2",
                params![def.id, server.id],
            )?;
            for id in &approved {
                db::mcps::approve_current_launch(conn, id, secret)?;
            }

            // Delete the old detected server
            conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![server.id])?;
        }
    }

    Ok(())
}

// ── MCP change → auto-reaudit ──────────────────────────────────────────────

/// When an MCP config changes on an audited project, invalidate the .mcp.json
/// checksum so drift detection triggers a step 8 reaudit.
/// Fire-and-forget: spawns a background task, does not block the caller.
fn trigger_mcp_drift(state: &AppState, project_ids: Vec<String>) {
    if project_ids.is_empty() {
        return;
    }
    let db = state.db.clone();
    tokio::spawn(async move {
        let audited = match db
            .with_conn({
                let pids = project_ids;
                move |conn| {
                    let mut result = Vec::new();
                    for pid in &pids {
                        if let Ok(Some(p)) = crate::db::projects::get_project(conn, pid) {
                            if p.audit_status == crate::models::AiAuditStatus::Audited
                                || p.audit_status == crate::models::AiAuditStatus::Validated
                            {
                                result.push(p);
                            }
                        }
                    }
                    Ok(result)
                }
            })
            .await
        {
            Ok(ps) => ps,
            Err(e) => {
                tracing::warn!("MCP drift: failed to query projects: {}", e);
                return;
            }
        };

        for project in audited {
            let project_path = crate::core::scanner::resolve_host_path(&project.path);
            // Path-agnostic — picks docs/ (post-pivot) or ai/ (legacy).
            let checksums_path =
                crate::core::scanner::detect_docs_dir(&project_path).join("checksums.json");
            if !checksums_path.exists() {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(&checksums_path) {
                if let Ok(mut checksums) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(obj) = checksums.as_object_mut() {
                        obj.insert(
                            ".mcp.json".to_string(),
                            serde_json::Value::String("invalidated-by-mcp-change".to_string()),
                        );
                        if let Ok(updated) = serde_json::to_string_pretty(&checksums) {
                            let _ = std::fs::write(&checksums_path, updated);
                            tracing::info!(
                                "MCP change → drift flagged for '{}' (step 8 will re-run on next check)",
                                project.name
                            );
                        }
                    }
                }
            }
        }
    });
}

// ── 0.8.6 (#63) Path B — file-based Custom plugin import/export ──────

/// Shape of the JSON file written by `export_custom_plugin_file` and
/// accepted by `import_custom_plugin_file`. Strict superset of
/// `CustomApiPayload` so the import path can reuse `materialize_custom_server`
/// — we keep the file format flat (no nesting under a `payload` key) so a
/// human eyeballing the .json sees plain plugin shape. Secrets are NEVER
/// written here (the export strips `fields[].value` to ""); the import
/// path defensively re-strips in case someone hand-crafted a file with
/// values inside.
pub(crate) fn build_custom_plugin_export(server: &McpServer) -> Option<CustomApiPayload> {
    let spec = server.api_spec.as_ref()?;
    Some(CustomApiPayload {
        name: server.name.clone(),
        base_url: spec.base_url.clone(),
        description: server.description.clone(),
        docs_url: spec.docs_url.clone(),
        // CRITICAL : `value: ""`. The export NEVER carries credentials,
        // even if the user's currently-stored env has them.
        fields: spec
            .config_keys
            .iter()
            .map(|k| CustomApiField {
                label: k.label.clone(),
                value: String::new(),
            })
            .collect(),
        endpoints: spec.endpoints.clone(),
        auth: spec.auth.clone(),
        // Safe to export: validation forces credential-like headers to
        // reference a field instead of carrying a literal value.
        default_headers: spec.default_headers.clone(),
        test_endpoint: spec.test_endpoint.clone(),
    })
}

/// A file from a configuration-only export may hold placeholders (KT-1040):
/// the file route has no review to ask for them, so its answer names them.
pub(crate) fn unfilled_placeholder_notice(server: &McpServer) -> Option<String> {
    let unfilled = crate::api::plugin_portability::placeholders_in(server);
    (!unfilled.is_empty()).then(|| {
        format!(
            "Imported with values still to fill in the plugin settings: {}",
            unfilled.into_iter().collect::<Vec<_>>().join(", ")
        )
    })
}

/// Normalise any payload (from JSON body or multipart upload) into a
/// safe-to-create `CustomApiPayload`: strips `fields[].value` defensively,
/// validates required fields. Returns Err message on invalid input.
pub(crate) fn sanitize_imported_payload(
    mut payload: CustomApiPayload,
) -> Result<CustomApiPayload, String> {
    if payload.name.trim().is_empty() {
        return Err("Imported plugin: `name` is required".into());
    }
    if payload.base_url.trim().is_empty() {
        return Err("Imported plugin: `base_url` is required".into());
    }
    validate_custom_payload(&payload)?;
    // Defensive: an imported file MIGHT carry credentials if someone
    // hand-crafted it. Always strip — the user fills env via the
    // "Edit secrets" drawer afterwards.
    for f in &mut payload.fields {
        f.value.clear();
    }
    Ok(payload)
}

/// `GET /api/mcps/custom/:server_id/export-file`
///
/// Streams a `<plugin-slug>.kronn-plugin.json` download with
/// `Content-Disposition: attachment`. Spec-only — no credentials.
pub async fn export_custom_plugin_file(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
) -> Response {
    if !server_id.starts_with("custom-") {
        return (
            StatusCode::BAD_REQUEST,
            format!("Server `{}` is not a Custom API plugin.", server_id),
        )
            .into_response();
    }
    let result = state
        .db
        .with_conn(
            move |conn| -> anyhow::Result<(McpServer, CustomApiPayload)> {
                let servers = db::mcps::list_servers(conn)?;
                let server = servers
                    .into_iter()
                    .find(|s| s.id == server_id)
                    .ok_or_else(|| anyhow::anyhow!("Custom plugin `{}` not found", server_id))?;
                // Same masking as the configuration-only bundle (KT-1040).
                let (redacted, _) =
                    crate::api::plugin_portability::redact_server_for_clear_export(&server);
                let payload = build_custom_plugin_export(&redacted)
                    .ok_or_else(|| anyhow::anyhow!("Plugin has no exportable spec"))?;
                Ok((server, payload))
            },
        )
        .await;
    let (server, payload) = match result {
        Ok(v) => v,
        Err(e) => return (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    };
    let json = match serde_json::to_string_pretty(&payload) {
        Ok(s) => s,
        Err(e) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("serialize: {e}")).into_response()
        }
    };
    let filename = format!("{}.kronn-plugin.json", sanitize_filename(&server.name));
    let mut response = (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                crate::api::attachment::attachment(&filename),
            ),
        ],
        json,
    )
        .into_response();
    response
        .headers_mut()
        .insert("X-Kronn-Export-Kind", "custom-plugin".parse().unwrap());
    response
}

/// Strip any character that would break a `Content-Disposition` filename
/// or the host filesystem. Keep ASCII letters / digits / `-` / `_`.
fn sanitize_filename(input: &str) -> String {
    let mut out: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `POST /api/mcps/custom/import-file`
///
/// Accepts an `application/json` body with the same shape as the
/// export file (`CustomApiPayload`). Frontend reads the user's `.json`
/// file via `FileReader`, then POSTs the text as JSON — keeps the
/// server side dependency-light (no multipart parser needed). Strips
/// secrets defensively even if the file was hand-crafted with values.
pub async fn import_custom_plugin_file(
    State(state): State<AppState>,
    Json(payload): Json<CustomApiPayload>,
) -> Json<ApiResponse<McpConfigDisplay>> {
    let payload = match sanitize_imported_payload(payload) {
        Ok(p) => p,
        Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::PluginImportFailed, e)),
    };

    // Create the config via the standard path so referential integrity
    // matches the existing /api/mcps/configs creation flow.
    let label = payload.name.clone();
    let server = materialize_custom_server(&payload);
    let notice = unfilled_placeholder_notice(&server);
    let server_id = server.id.clone();
    let server_id_for_log = server_id.clone();
    // No secret yet: the hash stays empty, matching nothing, until the
    // startup rehash keys it.
    let secret = state
        .config
        .read()
        .await
        .encryption_secret
        .clone()
        .unwrap_or_default();
    let result = state
        .db
        .with_conn(move |conn| -> anyhow::Result<McpConfigDisplay> {
            db::mcps::upsert_server(conn, &server)?;
            let config_id = Uuid::new_v4().to_string();
            let env_keys: Vec<String> = server
                .api_spec
                .as_ref()
                .map(|s| s.config_keys.iter().map(|k| k.env_key.clone()).collect())
                .unwrap_or_default();
            let config_hash = db::mcps::compute_config_hash(
                &server,
                &std::collections::HashMap::new(),
                None,
                &secret,
            );
            let config = McpConfig {
                id: config_id.clone(),
                server_id: server_id.clone(),
                label: label.clone(),
                env_encrypted: String::new(),
                env_keys,
                args_override: None,
                is_global: false,
                config_hash,
                include_general: false,
                // Documented default, not an omission: `materialize_custom_server`
                // always produces an API-only server (no MCP transport), and
                // `CustomApiPayload` carries no host_sync override — CLI
                // sync has nothing to opt into here.
                host_sync: HostSyncMode::None,
                project_ids: vec![],
            };
            db::mcps::insert_config(conn, &config)?;
            config_display(conn, &config_id)?
                .ok_or_else(|| anyhow::anyhow!("Config not found after import"))
        })
        .await;

    match result {
        Ok(cfg) => {
            tracing::info!(
                "Imported custom plugin via file: server={}, config={}",
                server_id_for_log,
                cfg.id
            );
            Json(ApiResponse::ok(cfg).with_notice(notice))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PluginImportFailed,
            e.to_string(),
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::mcp_scanner_test::SHELL;

    /// A creation as the owner's proven call makes it (KT-2355).
    async fn create_proven(
        State(state): State<AppState>,
        Json(request): Json<CreateMcpConfigRequest>,
    ) -> Json<ApiResponse<McpConfigDisplay>> {
        match create_config(State(state), proven().await, Json(request)).await {
            Ok(answer) => answer,
            Err(_) => panic!("a proven creation was refused"),
        }
    }

    /// An adoption as the owner's proven call makes it (KT-2355).
    fn adopt_proven(
        conn: &Connection,
        entry: &crate::core::host_mcp_discovery::DiscoveredHostMcp,
        env: &std::collections::HashMap<String, String>,
        secret: &str,
    ) -> anyhow::Result<McpConfigDisplay> {
        match adopt_entry(conn, entry, env, secret, true)? {
            Judged::Saved(display) => Ok(display),
            Judged::NeedsProof => anyhow::bail!("a proven adoption asked for the proof"),
        }
    }

    /// A proof the gate already spent: `Strong::require` asks nothing and reads
    /// no enrolment record.
    async fn proven() -> crate::api::strong_confirm::Strong {
        use axum::extract::FromRequestParts;
        let (mut parts, ()) = axum::http::Request::builder()
            .body(())
            .unwrap()
            .into_parts();
        parts
            .extensions
            .insert(crate::api::strong_confirm::StrongProven);
        crate::api::strong_confirm::Strong::from_request_parts(&mut parts, &())
            .await
            .unwrap()
    }

    /// A config save by the owner, its proof already spent.
    async fn update_as_owner(
        state: &AppState,
        id: &str,
        request: UpdateMcpConfigRequest,
    ) -> ApiResponse<McpConfigDisplay> {
        update_config(
            State(state.clone()),
            Path(id.to_owned()),
            None,
            proven().await,
            Json(request),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0
    }

    fn kt2333_state() -> AppState {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let mut app_config = crate::core::config::default_config();
        app_config.encryption_secret = Some(crate::core::crypto::generate_secret());
        AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(app_config)),
            database,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    fn create_request(server_id: &str, include_general: Option<bool>) -> CreateMcpConfigRequest {
        let mut body = serde_json::json!({
            "server_id": server_id, "label": server_id, "env": {},
            "args_override": null, "is_global": false, "project_ids": [],
        });
        if let Some(include_general) = include_general {
            body["include_general"] = include_general.into();
        }
        serde_json::from_value(body).expect("create request")
    }

    #[tokio::test]
    async fn create_keeps_exactly_the_scope_the_request_ticked() {
        let state = kt2333_state();
        for (server_id, ticked) in [("mcp-git", false), ("mcp-sqlite", true)] {
            let created = create_proven(
                State(state.clone()),
                Json(create_request(server_id, Some(ticked))),
            )
            .await
            .0;
            assert!(created.success, "{:?}", created.error);
            assert_eq!(
                created.data.expect("config").include_general,
                ticked,
                "{server_id}"
            );
        }
        // An older client that omits the field never gets the wider scope.
        assert!(!create_request("mcp-git", None).include_general);
    }

    fn insert_projects(conn: &Connection, projects: &[(&str, &str)]) -> anyhow::Result<()> {
        for (id, path) in projects {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at) \
                 VALUES (?1, ?1, ?2, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                params![id, path],
            )?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn adopting_a_host_entry_keeps_the_scope_it_had_on_the_host() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (local, elsewhere, others) = state
            .db
            .with_conn(move |conn| {
                insert_projects(
                    conn,
                    &[
                        ("p-repo", "/my/repo"),
                        ("p-other", "/my/other"),
                        ("p-twin", "/my/twin"),
                        ("p-twin-slash", "/my/twin/"),
                        ("p-root", "/"),
                    ],
                )?;
                let entry = |name: &str, scope: HostScope| DiscoveredHostMcp {
                    source_file: "/home/me/.claude.json".into(),
                    scope,
                    name: name.into(),
                    transport: McpTransport::Stdio {
                        command: "kronn-kt2333-tool".into(),
                        args: vec![name.into()],
                    },
                    env_keys: vec!["TOKEN".into()],
                    managed_by_kronn: KronnOwnership::NotManaged,
                };
                let env = |token: &str| {
                    std::collections::HashMap::from([("TOKEN".to_string(), token.to_string())])
                };
                let local_scope = HostScope::ClaudeLocal {
                    project_path: "/my/repo/".into(),
                };
                let elsewhere_scope = HostScope::ClaudeLocal {
                    project_path: "/not/in/kronn".into(),
                };
                let local_at = |path: &str| HostScope::ClaudeLocal {
                    project_path: path.into(),
                };
                let mut adopted = vec![
                    adopt_proven(conn, &entry("local", local_scope), &env("a"), &secret)?,
                    adopt_proven(conn, &entry("away", elsewhere_scope), &env("b"), &secret)?,
                    adopt_proven(
                        conn,
                        &entry("user", HostScope::ClaudeUser),
                        &env("c"),
                        &secret,
                    )?,
                ];
                // Two projects at one path, and the root: no project is guessed.
                adopted.push(adopt_proven(
                    conn,
                    &entry("twin", local_at("/my/twin")),
                    &env("d"),
                    &secret,
                )?);
                adopted.push(adopt_proven(
                    conn,
                    &entry("root", local_at("/")),
                    &env("e"),
                    &secret,
                )?);
                for (name, scope) in [("gemini", HostScope::Gemini), ("codex", HostScope::Codex)] {
                    adopted.push(adopt_proven(conn, &entry(name, scope), &env("f"), &secret)?);
                }
                Ok((adopted.remove(0), adopted.remove(0), adopted))
            })
            .await
            .expect("adopt");
        assert_eq!(local.project_ids, ["p-repo"]);
        assert!(elsewhere.project_ids.is_empty());
        for adopted in others.iter().chain([&local, &elsewhere]) {
            assert!(!adopted.include_general, "{}", adopted.label);
            assert!(!adopted.is_global, "{}", adopted.label);
            // One CLI's entry would reach all four CLIs' files: none is written.
            assert_eq!(adopted.host_sync, HostSyncMode::None, "{}", adopted.label);
            if adopted.label != "local" {
                assert!(adopted.project_ids.is_empty(), "{}", adopted.label);
            }
        }
    }

    /// Round 14 (R14-1d) — an agent's save is judged against what it read
    /// before the write: a plugin whose description or spec changed since,
    /// or that it never read, is refused and left as it is; one unchanged
    /// is saved. Round 15 (R15-5): so is one renamed, or whose configs (the
    /// values its answer masks) changed since.
    #[tokio::test]
    async fn an_agents_save_refuses_a_plugin_changed_since_it_was_read() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let named = |name: &str, description: &str, version: &str| McpServer {
            id: "custom-r14-race".into(),
            name: name.into(),
            description: description.into(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: ApiAuthKind::None,
                endpoints: vec![],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![ApiDefaultHeader {
                    name: "X-Version".into(),
                    value: version.into(),
                }],
                test_endpoint: None,
            }),
        };
        let server = |description: &str, version: &str| named("Race", description, version);
        let key = crate::core::crypto::generate_secret();
        let config = |value: &str| McpConfig {
            env_encrypted: db::mcps::encrypt_env(
                &std::collections::HashMap::from([("TOKEN".to_string(), value.to_string())]),
                &key,
            )
            .expect("encrypted"),
            ..bare_config("cfg-r15-race", "custom-r14-race", "Race", &[])
        };
        let (first, second) = (config("r15firstvalue0123"), config("r15secondvalue0123"));
        let payload = CustomApiPayload {
            name: "Race".into(),
            base_url: "https://api.example.com/v1".into(),
            description: "Agent words end".into(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![],
            default_headers: vec![ApiDefaultHeader {
                name: "X-Version".into(),
                value: "***".into(),
            }],
            test_endpoint: None,
        };
        for (label, now, read, configs_read, configs_now) in [
            (
                "description",
                server("Changed words end", "2"),
                true,
                vec![],
                vec![],
            ),
            (
                "spec",
                server("Stored words end", "3"),
                true,
                vec![],
                vec![],
            ),
            (
                "never read",
                server("Stored words end", "2"),
                false,
                vec![],
                vec![],
            ),
            (
                "name",
                named("Renamed", "Stored words end", "2"),
                true,
                vec![],
                vec![],
            ),
            (
                "config added",
                server("Stored words end", "2"),
                true,
                vec![],
                vec![first.clone()],
            ),
            (
                "config changed",
                server("Stored words end", "2"),
                true,
                vec![first.clone()],
                vec![second.clone()],
            ),
            (
                "unchanged",
                server("Stored words end", "2"),
                true,
                vec![second.clone()],
                vec![second.clone()],
            ),
        ] {
            let view = read
                .then(|| agent_view(server("Stored words end", "2"), &configs_read, Some(&key)));
            let (written, sent) = (now.clone(), payload.clone());
            let answer = db
                .with_conn(move |conn| {
                    db::mcps::upsert_server(conn, &written)?;
                    db::mcps::delete_config(conn, "cfg-r15-race")?;
                    for config in &configs_now {
                        db::mcps::insert_config(conn, config)?;
                    }
                    write_custom_spec(conn, "custom-r14-race", sent, true, view.as_ref(), true)
                })
                .await;
            let stored = db
                .with_conn(db::mcps::list_servers)
                .await
                .unwrap()
                .into_iter()
                .find(|server| server.id == "custom-r14-race")
                .expect("stored");
            let headers = |server: &McpServer| {
                server.api_spec.as_ref().map(|spec| {
                    spec.default_headers
                        .iter()
                        .map(|header| header.value.clone())
                        .collect::<Vec<_>>()
                })
            };
            if label == "unchanged" {
                let Ok(Judged::Saved(Written { configs, .. })) = answer else {
                    panic!("{label}: not saved");
                };
                assert_eq!(stored.description, "Agent words end", "{label}");
                assert_eq!(headers(&stored), Some(vec!["2".to_string()]), "{label}");
                assert_eq!(
                    config_blobs(&configs, "custom-r14-race"),
                    [("cfg-r15-race".to_string(), second.env_encrypted.clone())],
                    "{label}"
                );
            } else {
                assert_eq!(
                    answer.err().map(|error| error.to_string()).as_deref(),
                    Some(CHANGED_MEANWHILE_REFUSAL),
                    "{label}"
                );
                assert_eq!(stored.name, now.name, "{label}");
                assert_eq!(stored.description, now.description, "{label}");
                assert_eq!(headers(&stored), headers(&now), "{label}");
            }
        }
    }

    /// KT-2342 — adopting a project-local Claude entry never widens it: the
    /// next Claude sync leaves it out of `~/.claude.json`, top level included.
    #[tokio::test]
    #[serial_test::serial]
    async fn an_adopted_local_entry_never_reaches_the_claude_top_level() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        use crate::core::mcp_scanner::HostMcpSync;
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".claude.json"), "{}").unwrap();
        let previous = crate::core::child_env::var_os("KRONN_HOST_HOME");
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.path());
        let synced = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-repo", "/my/repo")])?;
                for (name, path) in [("here", "/my/repo"), ("away", "/not/in/kronn")] {
                    let entry = DiscoveredHostMcp {
                        source_file: "/home/me/.claude.json".into(),
                        scope: HostScope::ClaudeLocal {
                            project_path: path.into(),
                        },
                        name: name.into(),
                        transport: McpTransport::Stdio {
                            command: "kronn-kt2342-tool".into(),
                            args: vec![name.into()],
                        },
                        env_keys: vec!["TOKEN".into()],
                        managed_by_kronn: KronnOwnership::NotManaged,
                    };
                    let env =
                        std::collections::HashMap::from([("TOKEN".to_string(), name.to_string())]);
                    adopt_proven(conn, &entry, &env, &secret)?;
                }
                Ok(mcp_scanner::ClaudeSync
                    .prepare(conn, &secret)
                    .map(|plan| plan.content))
            })
            .await;
        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        let content = synced.expect("adopt").unwrap_or_default();
        assert!(!content.contains("kronn-kt2342-tool"), "{content}");
    }

    /// KT-2333 — two host entries of one name with different launches keep
    /// their own: adopting the second never rewrites the first one's args.
    #[tokio::test]
    async fn adopting_a_namesake_never_rewrites_the_first_launch() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let launches = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-repo", "/repo")])?;
                let entry = |key: &str, scope: HostScope| DiscoveredHostMcp {
                    source_file: "/home/me/.claude.json".into(),
                    scope,
                    name: "x".into(),
                    transport: McpTransport::Stdio {
                        command: "kronn-kt2333-tool".into(),
                        args: vec!["--api-key".into(), key.into()],
                    },
                    env_keys: vec![],
                    managed_by_kronn: KronnOwnership::NotManaged,
                };
                let none = std::collections::HashMap::new();
                let user = adopt_proven(conn, &entry("A", HostScope::ClaudeUser), &none, &secret)?;
                let local_scope = HostScope::ClaudeLocal {
                    project_path: "/repo".into(),
                };
                let local = adopt_proven(conn, &entry("B", local_scope), &none, &secret)?;
                let servers = db::mcps::list_servers(conn)?;
                let launch = |server_id: &str| {
                    servers
                        .iter()
                        .find(|server| server.id == server_id)
                        .map(|server| server.transport.clone())
                };
                Ok((
                    user.server_id.clone(),
                    launch(&user.server_id),
                    local.server_id.clone(),
                    launch(&local.server_id),
                ))
            })
            .await
            .expect("adopt");
        let args = |transport: Option<McpTransport>| match transport {
            Some(McpTransport::Stdio { args, .. }) => args,
            other => panic!("{other:?}"),
        };
        assert_ne!(launches.0, launches.2, "one server per launch");
        assert_eq!(args(launches.1), ["--api-key", "A"]);
        assert_eq!(args(launches.3), ["--api-key", "B"]);
    }

    /// KT-2333 — two projects declaring one name with different launches each
    /// keep their own after a rescan. A plain argument tells them apart: the
    /// answer masks a secret's (KT-2343).
    #[tokio::test]
    async fn a_rescan_keeps_each_project_its_own_launch() {
        let state = kt2333_state();
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for (dir, key) in dirs.iter().zip(["A", "B"]) {
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::json!({ "mcpServers": { "x": {
                    "command": "kronn-kt2333-tool", "args": ["--profile", key]
                } } })
                .to_string(),
            )
            .unwrap();
        }
        let paths: Vec<String> = dirs
            .iter()
            .map(|dir| dir.path().display().to_string())
            .collect();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(
                    conn,
                    &[("pa", paths[0].as_str()), ("pb", paths[1].as_str())],
                )
            })
            .await
            .expect("projects");
        let report = refresh(
            State(state.clone()),
            Query(RescanQuery { dry_run: true }),
            None,
            None,
        )
        .await
        .0
        .data
        .expect("report");
        let overview = report.overview;
        let launched = |project: &str| {
            let config = overview
                .configs
                .iter()
                .find(|config| config.project_ids == [project])
                .unwrap_or_else(|| panic!("{project}: {:?}", overview.configs));
            match &overview
                .servers
                .iter()
                .find(|server| server.id == config.server_id)
                .expect("server")
                .transport
            {
                McpTransport::Stdio { args, .. } => args.clone(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(overview.configs.len(), 2, "{:?}", overview.configs);
        assert_eq!(launched("pa"), ["--profile", "A"]);
        assert_eq!(launched("pb"), ["--profile", "B"]);
    }

    fn detected_server(id: &str, args: &[&str]) -> McpServer {
        McpServer {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "kronn-kt2333-tool".into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
            },
            source: McpSource::Detected,
            api_spec: None,
        }
    }

    fn bare_config(id: &str, server_id: &str, label: &str, projects: &[&str]) -> McpConfig {
        McpConfig {
            id: id.into(),
            server_id: server_id.into(),
            label: label.into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: projects.iter().map(|p| p.to_string()).collect(),
            host_sync: HostSyncMode::None,
        }
    }

    fn effective_args(overview: &McpOverview, config: &McpConfigDisplay) -> Vec<String> {
        let server = overview
            .servers
            .iter()
            .find(|server| server.id == config.server_id)
            .expect("server");
        match &server.transport {
            McpTransport::Stdio { args, .. } => {
                config.args_override.clone().unwrap_or_else(|| args.clone())
            }
            other => panic!("{other:?}"),
        }
    }

    async fn dry_rescan(state: &AppState) -> McpRescanReport {
        refresh(
            State(state.clone()),
            Query(RescanQuery { dry_run: true }),
            None,
            None,
        )
        .await
        .0
        .data
        .expect("report")
    }

    /// KT-2333 — the catalogue's own command with other args (a connection
    /// string, a root) keeps those args: two projects never merge into one
    /// config, and an older detected server is never moved onto the catalogue.
    #[tokio::test]
    async fn a_rescan_keeps_the_args_a_catalogue_launch_was_given() {
        let state = kt2333_state();
        let (command, mut base_args) = registry::builtin_registry()
            .into_iter()
            .find_map(|def| match def.transport {
                McpTransport::Stdio { command, args } if !args.is_empty() => Some((command, args)),
                _ => None,
            })
            .expect("a catalogue stdio launch");
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for (dir, extra) in dirs.iter().zip(["postgres://a", "postgres://b"]) {
            let mut args = base_args.clone();
            args.push(extra.into());
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::json!({ "mcpServers": { "db": { "command": command, "args": args } } })
                    .to_string(),
            )
            .unwrap();
        }
        let paths: Vec<String> = dirs
            .iter()
            .map(|d| d.path().display().to_string())
            .collect();
        base_args.push("--legacy".into());
        let legacy = McpServer {
            id: "detected:legacy".into(),
            name: "legacy".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: command.clone(),
                args: base_args.clone(),
            },
            source: McpSource::Detected,
            api_spec: None,
        };
        state
            .db
            .with_conn(move |conn| {
                insert_projects(
                    conn,
                    &[("pa", paths[0].as_str()), ("pb", paths[1].as_str())],
                )?;
                db::mcps::upsert_server(conn, &legacy)?;
                db::mcps::insert_config(
                    conn,
                    &bare_config("cfg-legacy", "detected:legacy", "legacy", &[]),
                )
            })
            .await
            .expect("seed");
        let overview = dry_rescan(&state).await.overview;
        for (project, extra) in [("pa", "postgres://a"), ("pb", "postgres://b")] {
            let config = overview
                .configs
                .iter()
                .find(|config| config.project_ids == [project])
                .unwrap_or_else(|| panic!("{project}: {:?}", overview.configs));
            assert_eq!(effective_args(&overview, config).last().unwrap(), extra);
        }
        let legacy = overview
            .configs
            .iter()
            .find(|config| config.id == "cfg-legacy")
            .expect("legacy config");
        assert_eq!(legacy.server_id, "detected:legacy");
        assert_eq!(effective_args(&overview, legacy), base_args);
    }

    /// KT-2333 — scenario A: once the orphan cleanup removed the base, a fork
    /// is found again by its launch, never re-created under the base.
    #[tokio::test]
    async fn a_fork_id_is_found_again_after_its_base_is_cleaned_up() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (forked, again) = state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["one"]))?;
                let two = detected_server("detected:x", &["two"]).transport;
                let forked = server_id_for(conn, "detected:x", &two, &secret)?.unwrap();
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: forked.clone(),
                        ..detected_server("", &["two"])
                    },
                )?;
                conn.execute("DELETE FROM mcp_servers WHERE id = 'detected:x'", [])?;
                let again = server_id_for(conn, "detected:x", &two, &secret)?;
                Ok((forked, again))
            })
            .await
            .unwrap();
        assert!(forked.starts_with("detected:x@"), "{forked}");
        assert_eq!(again.as_deref(), Some(forked.as_str()));
    }

    /// KT-2333 — scenario B: a server literally named after a fork id never
    /// fails the rescan; the launch takes the next free id.
    #[tokio::test]
    async fn a_squatted_fork_id_falls_back_instead_of_failing() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (squatted, chosen) = state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["one"]))?;
                let two = detected_server("detected:x", &["two"]).transport;
                let squatted = server_id_for(conn, "detected:x", &two, &secret)?.unwrap();
                db::mcps::upsert_server(conn, &detected_server(&squatted, &["three"]))?;
                let chosen = server_id_for(conn, "detected:x", &two, &secret)?;
                Ok((squatted, chosen))
            })
            .await
            .unwrap();
        let chosen = chosen.expect("a free id");
        assert_ne!(chosen, squatted);
        assert!(chosen.starts_with("detected:x@"), "{chosen}");
        assert_eq!(fork_base(&chosen), "detected:x");
        assert_eq!(fork_base("detected:db@prod"), "detected:db@prod");
    }

    /// KT-2333 — an update that only changes the args re-keys the hash, so
    /// host discovery recognises the launch Kronn now writes, not the old one.
    #[tokio::test]
    async fn an_args_only_update_rekeys_the_hash_host_discovery_reads() {
        use crate::core::host_mcp_discovery::{scan_all, KronnOwnership, OwnershipIndex};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        state
            .db
            .with_conn(|conn| {
                db::mcps::upsert_server(conn, &detected_server("kt2333-args", &["a"]))
            })
            .await
            .unwrap();
        let request: CreateMcpConfigRequest = serde_json::from_value(serde_json::json!({
            "server_id": "kt2333-args", "label": "argsy", "env": { "TOKEN": "t" },
            "args_override": null, "is_global": false, "project_ids": [],
            "include_general": false,
        }))
        .unwrap();
        let created = create_proven(State(state.clone()), Json(request)).await.0;
        let id = created.data.expect("created").id;
        let update: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "args_override": ["b"] })).unwrap();
        let updated = update_config(
            State(state.clone()),
            Path(id.clone()),
            None,
            proven().await,
            Json(update),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(updated.success, "{:?}", updated.error);
        let home = tempfile::tempdir().unwrap();
        let entry = |arg: &str| {
            serde_json::json!({
                "command": "kronn-kt2333-tool", "args": [arg], "env": { "TOKEN": "t" }
            })
        };
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({ "mcpServers": { "old": entry("a"), "new": entry("b") } })
                .to_string(),
        )
        .unwrap();
        let index = state
            .db
            .with_conn(move |conn| OwnershipIndex::from_db(conn, Some(&secret)))
            .await
            .unwrap();
        let found = scan_all(|_| Some(home.path().to_path_buf()), &index);
        let owner = |name: &str| {
            found
                .iter()
                .find(|entry| entry.name == name)
                .map(|entry| entry.managed_by_kronn.clone())
        };
        assert_eq!(owner("new"), Some(KronnOwnership::ManagedByHash(id)));
        assert_eq!(owner("old"), Some(KronnOwnership::NotManaged));
    }

    /// KT-2333 — a credential rotated in the args: the rescan unlinks the old
    /// Detected config from the project and reports the label as a clash.
    #[tokio::test]
    async fn a_rotated_launch_unlinks_the_old_config_from_its_project() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "x": {
                "command": "kronn-kt2333-tool", "args": ["--key", "NEW", "--rev", "2"]
            } } })
            .to_string(),
        )
        .unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-rot", path.as_str())])?;
                db::mcps::upsert_server(
                    conn,
                    &detected_server("detected:x", &["--key", "OLD", "--rev", "1"]),
                )?;
                db::mcps::insert_config(
                    conn,
                    &bare_config("cfg-old", "detected:x", "x", &["p-rot"]),
                )
            })
            .await
            .expect("seed");
        let report = dry_rescan(&state).await;
        let overview = &report.overview;
        let linked: Vec<_> = overview
            .configs
            .iter()
            .filter(|config| config.project_ids.iter().any(|p| p == "p-rot"))
            .collect();
        assert_eq!(linked.len(), 1, "{:?}", overview.configs);
        // The answer masks the key (KT-2343); the plain revision tells the launches apart.
        assert_eq!(
            effective_args(overview, linked[0]),
            ["--key", MASKED_VALUE, "--rev", "2"]
        );
        assert!(overview
            .configs
            .iter()
            .any(|c| c.id == "cfg-old" && c.project_ids.is_empty()));
        assert_eq!(report.label_clashes, ["x"]);
    }

    /// KT-2343 — an override that guesses the file's args is unlinked like a
    /// wrong guess: the rescan never confirms args every reader sees masked.
    #[tokio::test]
    async fn a_guessed_override_is_unlinked_whether_it_guesses_right_or_not() {
        let mut outcomes = Vec::new();
        for guess in ["SECRET", "WRONG"] {
            let state = kt2333_state();
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::json!({ "mcpServers": { "x": {
                    "command": "kronn-kt2333-tool", "args": ["--key", "SECRET"]
                } } })
                .to_string(),
            )
            .unwrap();
            let path = dir.path().display().to_string();
            state
                .db
                .with_conn(move |conn| {
                    insert_projects(conn, &[("p-guess", path.as_str())])?;
                    db::mcps::upsert_server(
                        conn,
                        &detected_server("detected:x", &["--key", "SECRET"]),
                    )?;
                    let mut config = bare_config("cfg-guess", "detected:x", "x", &["p-guess"]);
                    config.args_override = Some(vec!["--key".into(), guess.into()]);
                    db::mcps::insert_config(conn, &config)
                })
                .await
                .expect("seed");
            let report = dry_rescan(&state).await;
            let guessed = report
                .overview
                .configs
                .iter()
                .find(|config| config.id == "cfg-guess")
                .expect("cfg-guess");
            outcomes.push((
                guessed.project_ids.clone(),
                report.configs_deleted,
                report.label_clashes.clone(),
            ));
        }
        assert_eq!(outcomes[0], outcomes[1]);
        assert!(outcomes[0].0.is_empty(), "{outcomes:?}");
    }

    const OWN_SECRET: &str = "SECRET-kt2343-own";
    const OWN_TOKEN: &str = "TOK-kt2343-own";

    /// Seeds `cfg-own` « db » on a HostImported stdio server (`sh db-own-mcp`)
    /// with this override and an env, linked to `p-own`, and lets Kronn write
    /// it. `names_only` drops the sidecar's digests, as a 0.15.3 sidecar reads.
    async fn seed_owned_override(
        state: &AppState,
        dir: &std::path::Path,
        args_override: &[&str],
        names_only: bool,
    ) -> std::path::PathBuf {
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let path = dir.display().to_string();
        let args_override: Vec<String> = args_override.iter().map(|arg| arg.to_string()).collect();
        let written = args_override.clone();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-own", path.as_str())])?;
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: "host_imported:db".into(),
                        name: "db".into(),
                        description: String::new(),
                        transport: McpTransport::Stdio {
                            command: SHELL.into(),
                            args: vec!["db-own-mcp".into()],
                        },
                        source: McpSource::HostImported,
                        api_spec: None,
                    },
                )?;
                let env =
                    std::collections::HashMap::from([("TOKEN".to_string(), OWN_TOKEN.to_string())]);
                let mut config = bare_config("cfg-own", "host_imported:db", "db", &["p-own"]);
                config.env_keys = vec!["TOKEN".into()];
                config.env_encrypted = db::mcps::encrypt_env(&env, &secret).unwrap();
                config.args_override = Some(args_override);
                db::mcps::insert_config(conn, &config)?;
                db::mcps::approve_current_launch(conn, "cfg-own", &secret)?;
                mcp_scanner::sync_project_with_report(conn, "p-own", &secret);
                Ok(())
            })
            .await
            .unwrap();
        let file = dir.join(".mcp.json");
        let on_disk = std::fs::read_to_string(&file).unwrap();
        assert!(
            written.iter().all(|arg| on_disk.contains(arg.as_str())) && on_disk.contains(OWN_TOKEN),
            "{on_disk}"
        );
        if names_only {
            let sidecar = dir.join(".kronn/mcp-managed.json");
            let mut value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&sidecar).unwrap()).unwrap();
            assert!(value.as_object_mut().unwrap().remove("digests").is_some());
            std::fs::write(&sidecar, value.to_string()).unwrap();
        }
        file
    }

    /// Rewrites the `db` entry with these args and env; `marker` adds a key
    /// Kronn never writes, so the entry reads Edited whatever the guess.
    fn declare_own(file: &std::path::Path, args: &[&str], token: &str, marker: bool) {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        value["mcpServers"]["db"]["args"] = serde_json::json!(args);
        value["mcpServers"]["db"]["env"] = serde_json::json!({ "TOKEN": token });
        if marker {
            value["mcpServers"]["db"]["x-kt2343"] = serde_json::json!(true);
        }
        std::fs::write(file, value.to_string()).unwrap();
    }

    /// `cfg-own`'s links, then created, merged and deleted configs, label
    /// clashes, the number of configs and each detected server's transport.
    type OwnOutcome = (
        Vec<String>,
        usize,
        usize,
        usize,
        Vec<String>,
        usize,
        Vec<serde_json::Value>,
    );

    fn own_outcome(report: &McpRescanReport) -> OwnOutcome {
        let own = report
            .overview
            .configs
            .iter()
            .find(|config| config.id == "cfg-own")
            .expect("cfg-own");
        (
            own.project_ids.clone(),
            report.configs_created,
            report.configs_merged,
            report.configs_deleted,
            report.label_clashes.clone(),
            report.overview.configs.len(),
            report
                .overview
                .servers
                .iter()
                .filter(|server| matches!(server.source, McpSource::Detected))
                .map(|server| db::mcps::launch_identity(&server.transport, None, "")[0].clone())
                .collect(),
        )
    }

    /// The masked override, and the guesses at it or at the env: the right
    /// launch, a wrong argument, a wrong env value.
    const MASKED_OVERRIDE: [&str; 3] = ["db-own-mcp", "--key", OWN_SECRET];
    const GUESSES: [(&str, &str); 3] = [
        (OWN_SECRET, OWN_TOKEN),
        ("WRONG-kt2343-own", OWN_TOKEN),
        (OWN_SECRET, "WRONG-kt2343-own"),
    ];

    fn assert_alike(outcomes: &[OwnOutcome]) {
        assert!(
            secret_args(Some("sh"), &MASKED_OVERRIDE.map(String::from)).contains(&true),
            "every reader sees the override masked"
        );
        assert_eq!(outcomes[0], outcomes[1], "args guess: {outcomes:?}");
        assert_eq!(outcomes[0], outcomes[2], "env guess: {outcomes:?}");
    }

    /// KT-2343 — Kronn's own entry of a config with a secret override, edited
    /// to a guess at the override or at the env: a dry rescan answers alike.
    #[tokio::test]
    async fn an_owned_override_edited_to_a_guess_answers_alike_right_or_wrong() {
        let mut outcomes = Vec::new();
        for (key, token) in GUESSES {
            let state = kt2333_state();
            let dir = tempfile::tempdir().unwrap();
            let file = seed_owned_override(&state, dir.path(), &MASKED_OVERRIDE, false).await;
            declare_own(&file, &["db-own-mcp", "--key", key], token, true);
            let owned = mcp_scanner::owned_mcp_entries(
                &dir.path().display().to_string(),
                ".mcp.json",
                &state.config.read().await.encryption_secret.clone().unwrap(),
            )
            .unwrap();
            assert_eq!(owned.get("db"), Some(&mcp_scanner::OwnedEntry::Edited));
            outcomes.push(own_outcome(&dry_rescan(&state).await));
        }
        assert_alike(&outcomes);
    }

    /// KT-2343, the KT-2333 side — the same edit with the args and env Kronn
    /// wrote, through a real rescan: the entry stays on disk, the old config
    /// keeps its secret, nothing widens, and a second rescan adds nothing.
    #[tokio::test]
    async fn an_edited_owned_override_keeps_the_entry_and_the_secret() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = seed_owned_override(&state, dir.path(), &MASKED_OVERRIDE, false).await;
        declare_own(&file, &MASKED_OVERRIDE, OWN_TOKEN, true);
        let first = rescan(&state).await;
        let second = rescan(&state).await;
        let on_disk = std::fs::read_to_string(&file).unwrap();
        assert!(
            on_disk.contains(OWN_SECRET) && on_disk.contains(OWN_TOKEN),
            "{on_disk}"
        );
        assert!(first.label_clashes.is_empty(), "{:?}", first.label_clashes);
        assert_eq!(second.configs_created, 0, "{:?}", own_outcome(&second));
        let ((own, env), others) = state
            .db
            .with_conn(move |conn| {
                let configs = db::mcps::list_configs(conn)?;
                let own = configs
                    .iter()
                    .find(|config| config.id == "cfg-own")
                    .cloned()
                    .expect("cfg-own kept");
                let env = db::mcps::decrypt_env(&own.env_encrypted, &secret)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let others: Vec<McpConfig> = configs
                    .into_iter()
                    .filter(|config| config.id != "cfg-own")
                    .collect();
                Ok(((own, env), others))
            })
            .await
            .unwrap();
        assert_eq!(env["TOKEN"], OWN_TOKEN);
        assert_eq!(
            own.args_override.as_deref(),
            Some(&MASKED_OVERRIDE.map(String::from)[..]),
            "the old config keeps its override"
        );
        for other in &others {
            assert!(!other.is_global && !other.include_general, "{other:?}");
            assert_eq!(other.host_sync, HostSyncMode::None, "{other:?}");
            assert_eq!(other.project_ids, ["p-own"], "{other:?}");
        }
    }

    /// KT-2343 — a names-only sidecar, which a repo can carry: the entry Kronn
    /// wrote for a masked override, then a guess at it or at the env, get the
    /// same answer from a dry rescan.
    #[tokio::test]
    async fn a_names_only_sidecar_never_confirms_a_masked_override() {
        let mut outcomes = Vec::new();
        for (key, token) in GUESSES {
            let state = kt2333_state();
            let dir = tempfile::tempdir().unwrap();
            let file = seed_owned_override(&state, dir.path(), &MASKED_OVERRIDE, true).await;
            declare_own(&file, &["db-own-mcp", "--key", key], token, false);
            outcomes.push(own_outcome(&dry_rescan(&state).await));
        }
        assert_alike(&outcomes);
    }

    /// KT-2343 — the same with a config Kronn never wrote into the file: the
    /// file and its names-only sidecar are whoever writes the repo's.
    #[tokio::test]
    async fn a_planted_names_only_sidecar_never_confirms_a_masked_override() {
        let mut outcomes = Vec::new();
        for (key, token) in GUESSES {
            let state = kt2333_state();
            let secret = state.config.read().await.encryption_secret.clone().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().display().to_string();
            state
                .db
                .with_conn(move |conn| {
                    insert_projects(conn, &[("p-own", path.as_str())])?;
                    db::mcps::upsert_server(
                        conn,
                        &McpServer {
                            id: "host_imported:db".into(),
                            name: "db".into(),
                            description: String::new(),
                            transport: McpTransport::Stdio {
                                command: SHELL.into(),
                                args: vec!["db-own-mcp".into()],
                            },
                            source: McpSource::HostImported,
                            api_spec: None,
                        },
                    )?;
                    let env = std::collections::HashMap::from([(
                        "TOKEN".to_string(),
                        OWN_TOKEN.to_string(),
                    )]);
                    let mut config = bare_config("cfg-own", "host_imported:db", "db", &["p-own"]);
                    config.env_keys = vec!["TOKEN".into()];
                    config.env_encrypted = db::mcps::encrypt_env(&env, &secret).unwrap();
                    config.args_override = Some(MASKED_OVERRIDE.map(String::from).to_vec());
                    db::mcps::insert_config(conn, &config)
                })
                .await
                .unwrap();
            std::fs::create_dir_all(dir.path().join(".kronn")).unwrap();
            std::fs::write(
                dir.path().join(".kronn/mcp-managed.json"),
                serde_json::json!({ "version": 1, "files": { ".mcp.json": ["db"] } }).to_string(),
            )
            .unwrap();
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::json!({ "mcpServers": { "db": {
                    "command": SHELL, "args": ["db-own-mcp", "--key", key],
                    "env": { "TOKEN": token }
                } } })
                .to_string(),
            )
            .unwrap();
            outcomes.push(own_outcome(&dry_rescan(&state).await));
        }
        assert_alike(&outcomes);
    }

    /// KT-2343 — a 0.15.3 sidecar (names only) and an override every reader
    /// sees whole (a path, a flag): the entry still reads as Kronn's, so the
    /// rescan unlinks nothing and adds nothing, and a real one writes digests.
    #[tokio::test]
    async fn a_names_only_sidecar_still_recognises_a_plain_override() {
        let plain = ["db-own-mcp", "--root", "/srv/kronn-db", "--read-only"];
        assert!(!secret_args(Some("sh"), &plain.map(String::from)).contains(&true));
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        let file = seed_owned_override(&state, dir.path(), &plain, true).await;
        let before = std::fs::read_to_string(&file).unwrap();
        let dry = own_outcome(&dry_rescan(&state).await);
        assert_eq!(dry, (vec!["p-own".to_string()], 0, 0, 0, vec![], 1, vec![]));
        let real = rescan(&state).await;
        assert_eq!(own_outcome(&real), dry);
        let on_disk: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let before: serde_json::Value = serde_json::from_str(&before).unwrap();
        assert_eq!(on_disk["mcpServers"]["db"], before["mcpServers"]["db"]);
        let sidecar: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(".kronn/mcp-managed.json")).unwrap(),
        )
        .unwrap();
        assert!(
            sidecar["digests"][".mcp.json"]["db"].is_string(),
            "{sidecar}"
        );
    }

    /// One dry rescan: `cfg-own` « db » on `server`, with no override and no env,
    /// linked to `p-own`; the project's file holds `entry` under « db », beside
    /// `sidecar` when there is one.
    async fn dry_on_server(
        server: McpServer,
        entry: serde_json::Value,
        sidecar: Option<serde_json::Value>,
    ) -> OwnOutcome {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-own", path.as_str())])?;
                db::mcps::upsert_server(conn, &server)?;
                db::mcps::insert_config(conn, &bare_config("cfg-own", &server.id, "db", &["p-own"]))
            })
            .await
            .unwrap();
        if let Some(sidecar) = sidecar {
            std::fs::create_dir_all(dir.path().join(".kronn")).unwrap();
            std::fs::write(
                dir.path().join(".kronn/mcp-managed.json"),
                sidecar.to_string(),
            )
            .unwrap();
        }
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "db": entry } }).to_string(),
        )
        .unwrap();
        own_outcome(&dry_rescan(&state).await)
    }

    /// A server whose own launch every reader sees masked (its args, its
    /// command, an SSE or a Streamable address), with a right and a wrong
    /// guess at it as a project file declares it.
    fn masked_server_launches() -> Vec<(
        &'static str,
        McpServer,
        serde_json::Value,
        serde_json::Value,
    )> {
        let server = |transport: McpTransport| McpServer {
            id: "custom-db".into(),
            name: "db".into(),
            description: String::new(),
            transport,
            source: McpSource::Manual,
            api_spec: None,
        };
        let stdio = |command: &str, args: &[&str]| McpTransport::Stdio {
            command: command.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        };
        vec![
            (
                "server args",
                server(stdio("sh", &["db-own-mcp", "--key", "SECRET-kt2343-srv"])),
                serde_json::json!({ "command": "sh", "args": ["db-own-mcp", "--key", "SECRET-kt2343-srv"] }),
                serde_json::json!({ "command": "sh", "args": ["db-own-mcp", "--key", "WRONG-kt2343-srv"] }),
            ),
            (
                "command",
                server(stdio("server --api-key kt2343supersecretkey", &[])),
                serde_json::json!({ "command": "server --api-key kt2343supersecretkey", "args": [] }),
                serde_json::json!({ "command": "server --api-key kt2343wrongsecretkey", "args": [] }),
            ),
            (
                "SSE address",
                server(McpTransport::Sse {
                    url: "https://mcp.example.com/sse?key=kt2343abc123".into(),
                }),
                serde_json::json!({ "url": "https://mcp.example.com/sse?key=kt2343abc123" }),
                serde_json::json!({ "url": "https://mcp.example.com/sse?key=kt2343zzz999" }),
            ),
            (
                "Streamable address",
                server(McpTransport::Streamable {
                    url: "https://user:kt2343pw@mcp.example.com/mcp".into(),
                }),
                serde_json::json!({ "url": "https://user:kt2343pw@mcp.example.com/mcp" }),
                serde_json::json!({ "url": "https://user:kt2343xx@mcp.example.com/mcp" }),
            ),
        ]
    }

    async fn assert_masked_server_launches_alike(sidecar: serde_json::Value) {
        for (shape, server, right, wrong) in masked_server_launches() {
            assert!(
                !shows_everything(&server, None, &std::collections::HashMap::new()),
                "{shape}: every reader sees it masked"
            );
            let right = dry_on_server(server.clone(), right, Some(sidecar.clone())).await;
            let wrong = dry_on_server(server, wrong, Some(sidecar.clone())).await;
            assert_eq!(right, wrong, "{shape}: {sidecar}");
        }
    }

    /// KT-2343 — a planted names-only sidecar, and a config with no override
    /// whose server's launch is masked: a right and a wrong guess at that
    /// launch get the same answer.
    #[tokio::test]
    async fn a_names_only_sidecar_never_confirms_a_masked_server_launch() {
        assert_masked_server_launches_alike(
            serde_json::json!({ "version": 1, "files": { ".mcp.json": ["db"] } }),
        )
        .await;
    }

    /// KT-2343 — the same through a planted sidecar whose digest is not Kronn's:
    /// the entry reads Edited, and `unlink_rotated` decides.
    #[tokio::test]
    async fn an_edited_sidecar_never_confirms_a_masked_server_launch() {
        assert_masked_server_launches_alike(serde_json::json!({
            "version": 1,
            "files": { ".mcp.json": ["db"] },
            "digests": { ".mcp.json": { "db": "not-kronns-digest" } }
        }))
        .await;
    }

    /// KT-2343 — with no sidecar, a url entry under the name of a Streamable
    /// plugin reads Streamable for that plugin's own address. A masked one is
    /// compared as shown: a right and a wrong guess both read Streamable, as
    /// Kronn's own entry of it still does.
    #[tokio::test]
    async fn without_a_sidecar_a_guess_at_a_masked_launch_reads_one_transport() {
        for (shape, server, right, wrong) in masked_server_launches() {
            let streamable = matches!(server.transport, McpTransport::Streamable { .. });
            let right = dry_on_server(server.clone(), right, None).await;
            let wrong = dry_on_server(server, wrong, None).await;
            assert_eq!(right, wrong, "{shape}");
            if streamable {
                assert_eq!(right.6, [serde_json::json!("streamable")], "{shape}");
            }
        }
    }

    /// KT-2343 — a Streamable address every reader sees whole is compared as
    /// written: its own url entry reads Streamable, another address Sse.
    #[tokio::test]
    async fn without_a_sidecar_a_plain_streamable_address_is_recognised_as_written() {
        let url = "https://mcp.example.com/mcp";
        let server = McpServer {
            id: "custom-db".into(),
            name: "db".into(),
            description: String::new(),
            transport: McpTransport::Streamable { url: url.into() },
            source: McpSource::Manual,
            api_spec: None,
        };
        assert!(shows_everything(
            &server,
            None,
            &std::collections::HashMap::new()
        ));
        let own = dry_on_server(server.clone(), serde_json::json!({ "url": url }), None).await;
        let other = dry_on_server(
            server,
            serde_json::json!({ "url": "https://mcp.example.com/other" }),
            None,
        )
        .await;
        assert_eq!(own.6, [serde_json::json!("streamable")]);
        assert_eq!(other.6, [serde_json::json!("sse")]);
    }

    /// One project `p-own` whose `.mcp.json` holds `entry` under « db », with
    /// these servers and configs seeded first.
    async fn project_declaring(
        entry: serde_json::Value,
        seed: Vec<(McpServer, McpConfig)>,
    ) -> (AppState, tempfile::TempDir) {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-own", path.as_str())])?;
                for (server, config) in seed {
                    db::mcps::upsert_server(conn, &server)?;
                    db::mcps::insert_config(conn, &config)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "db": entry } }).to_string(),
        )
        .unwrap();
        (state, dir)
    }

    /// KT-2343 — a detected server's description is built from its launch:
    /// every reader reads it from the masked launch, whether the scan stored it
    /// now or an older Kronn stored it raw.
    #[tokio::test]
    async fn a_detected_servers_description_never_shows_what_its_launch_hides() {
        for (shape, entry, secret) in [
            (
                "SSE token in query",
                serde_json::json!({ "url": "https://mcp.example.com/sse?api_key=kt2343descsecret123" }),
                "kt2343descsecret123",
            ),
            (
                "Streamable userinfo",
                serde_json::json!({ "url": "https://user:kt2343descpw@mcp.example.com/mcp" }),
                "kt2343descpw",
            ),
            (
                "masked command",
                serde_json::json!({ "command": "server --api-key kt2343desccmdsecret", "args": [] }),
                "kt2343desccmdsecret",
            ),
            (
                "key-shaped first word",
                serde_json::json!({ "command": "npx", "args": ["sk-live-kt2343descabcdef0123456789"] }),
                "sk-live-kt2343descabcdef0123456789",
            ),
        ] {
            let (state, _dir) = project_declaring(entry.clone(), Vec::new()).await;
            let report = rescan(&state).await;
            let leaks = |value: String| value.contains(secret);
            assert!(
                !leaks(serde_json::to_string(&report).unwrap()),
                "{shape}: the report"
            );
            let stored = state.db.with_conn(db::mcps::list_servers).await.unwrap();
            let detected: Vec<&McpServer> = stored
                .iter()
                .filter(|server| matches!(server.source, McpSource::Detected))
                .collect();
            assert_eq!(detected.len(), 1, "{shape}");
            assert!(
                !leaks(detected[0].description.clone()),
                "{shape}: the stored row"
            );
            // As an older Kronn stored it: the address, or the command and first word.
            let raw = match (&entry["url"], &entry["command"]) {
                (serde_json::Value::String(url), _) => url.clone(),
                (_, serde_json::Value::String(command)) => {
                    format!("{command} {}", entry["args"][0].as_str().unwrap_or(""))
                        .trim()
                        .to_string()
                }
                _ => unreachable!(),
            };
            assert!(leaks(raw.clone()), "{shape}");
            let id = detected[0].id.clone();
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "UPDATE mcp_servers SET description = ?1 WHERE id = ?2",
                        params![raw, id],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            for (reader, overview) in [
                (
                    "person",
                    overview_for(&state, None, ScanReader::Person)
                        .await
                        .unwrap(),
                ),
                (
                    "bound agent",
                    overview_for(&state, Some(Some("p-own".into())), ScanReader::Agent)
                        .await
                        .unwrap(),
                ),
                (
                    "lists only",
                    overview_for(&state, None, ScanReader::Nobody)
                        .await
                        .unwrap(),
                ),
            ] {
                assert!(
                    overview
                        .servers
                        .iter()
                        .any(|server| server.id.starts_with("detected:")),
                    "{shape}: {reader} reads the server"
                );
                assert!(
                    !leaks(serde_json::to_string(&overview).unwrap()),
                    "{shape}: {reader}"
                );
            }
            assert!(
                !leaks(serde_json::to_string(&dry_rescan(&state).await).unwrap()),
                "{shape}: a dry rescan"
            );
        }
    }

    /// What the project's CLI files write for « db » as Streamable: a Gemini
    /// `httpUrl` or a Vibe `streamable-http` transport.
    fn written_streamable(dir: &std::path::Path) -> Vec<&'static str> {
        let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap_or_default();
        let gemini: serde_json::Value =
            serde_json::from_str(&read(".gemini/settings.json")).unwrap_or_default();
        let mut marks = Vec::new();
        if !gemini["mcpServers"]["db"]["httpUrl"].is_null() {
            marks.push("gemini httpUrl");
        }
        if read(".vibe/config.toml").contains("streamable-http") {
            marks.push("vibe streamable-http");
        }
        marks
    }

    /// KT-2343 — the user's own masked SSE entry « db » under the name of a
    /// masked Streamable plugin reads Streamable while that plugin is there.
    /// Once it is deleted, the detected config made from the entry never vouches
    /// for it: the next rescan reads it SSE and writes it so, and stays.
    #[tokio::test]
    async fn a_guess_read_streamable_for_a_namesake_reads_sse_once_it_is_gone() {
        let kronns = McpServer {
            id: "custom-db".into(),
            name: "db".into(),
            description: String::new(),
            transport: McpTransport::Streamable {
                url: "https://st.example.com/mcp?key=kt2343st222".into(),
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        let users = "https://user-sse.example.org/sse?token=kt2343usersse";
        assert!(masked_url(users));
        let (state, dir) = project_declaring(
            serde_json::json!({ "url": users }),
            vec![(
                kronns,
                bare_config("cfg-own", "custom-db", "db", &["p-own"]),
            )],
        )
        .await;
        let detected_kinds = |report: &McpRescanReport| -> Vec<serde_json::Value> {
            let servers: std::collections::HashMap<&str, &McpServer> = report
                .overview
                .servers
                .iter()
                .map(|server| (server.id.as_str(), server))
                .collect();
            report
                .overview
                .configs
                .iter()
                .filter(|config| config.project_ids.iter().any(|id| id == "p-own"))
                .filter_map(|config| servers.get(config.server_id.as_str()))
                .filter(|server| matches!(server.source, McpSource::Detected))
                .map(|server| db::mcps::launch_identity(&server.transport, None, "")[0].clone())
                .collect()
        };
        let first = rescan(&state).await;
        assert_eq!(detected_kinds(&first), [serde_json::json!("streamable")]);
        state
            .db
            .with_conn(|conn| db::mcps::delete_config(conn, "cfg-own"))
            .await
            .unwrap();
        let healed = rescan(&state).await;
        assert_eq!(detected_kinds(&healed), [serde_json::json!("sse")]);
        let gemini = std::fs::read_to_string(dir.path().join(".gemini/settings.json")).unwrap();
        assert!(gemini.contains("user-sse.example.org"), "{gemini}");
        assert!(
            written_streamable(dir.path()).is_empty(),
            "{:?}",
            written_streamable(dir.path())
        );
        let again = rescan(&state).await;
        assert_eq!(again.configs_created, 0);
        assert_eq!(detected_kinds(&again), [serde_json::json!("sse")]);
    }

    /// KT-2343 — a manual or host-imported description holds words a person
    /// wrote: the person reads it whole, as the edit form saves it back; an
    /// agent and a lists-only reader read it masked as stored text.
    #[tokio::test]
    async fn a_person_reads_a_written_description_whole_and_an_agent_masked() {
        let state = kt2333_state();
        let words = "Use token=kt2343ownwords0123456789 on staging";
        assert_ne!(read_stored(words), words);
        let ids = ["custom-own", "host-own"];
        let seed: Vec<(McpServer, McpConfig)> = [McpSource::Manual, McpSource::HostImported]
            .into_iter()
            .zip(ids)
            .map(|(source, id)| {
                let server = McpServer {
                    id: id.into(),
                    name: id.into(),
                    description: words.into(),
                    transport: McpTransport::ApiOnly,
                    source,
                    api_spec: None,
                };
                (server, bare_config(&format!("cfg-{id}"), id, id, &[]))
            })
            .collect();
        state
            .db
            .with_conn(move |conn| {
                for (server, config) in &seed {
                    db::mcps::upsert_server(conn, server)?;
                    db::mcps::insert_config(conn, config)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        for (reader, expected) in [
            (ScanReader::Person, words.to_string()),
            (ScanReader::Agent, read_stored(words)),
            (ScanReader::Nobody, read_stored(words)),
        ] {
            let overview = overview_for(&state, None, reader).await.unwrap();
            for id in ids {
                let shown = overview
                    .servers
                    .iter()
                    .find(|server| server.id == id)
                    .map(|server| server.description.as_str());
                assert_eq!(shown, Some(expected.as_str()), "{reader:?} reads {id}");
            }
        }
    }

    /// KT-2343 — the plugin's own env values a written description repeats,
    /// a plain one or one the stored-text reading only shortens, read masked
    /// whole by an agent and a lists-only reader; the person reads them whole.
    /// Without the key, the values cannot be read: such a reader is not shown
    /// the description, and the overview says so.
    #[tokio::test]
    async fn an_agent_reads_the_plugins_own_values_masked_in_its_description() {
        let state = kt2333_state();
        let key = state.config.read().await.encryption_secret.clone().unwrap();
        let plain = "kt2343ownplain0123456789";
        let hook = "https://hooks.example.com/t/kt2343ownhook0123456789?mode=live";
        let words = format!("PLAIN: {plain} end\nHOOK: {hook} end");
        let env = std::collections::HashMap::from([
            ("PLAIN".to_string(), plain.to_string()),
            ("HOOK".to_string(), hook.to_string()),
        ]);
        let mut config = bare_config("cfg-own", "custom-own", "own", &[]);
        config.env_keys = vec!["PLAIN".into(), "HOOK".into()];
        config.env_encrypted = db::mcps::encrypt_env(&env, &key).unwrap();
        let server = McpServer {
            id: "custom-own".into(),
            name: "own".into(),
            description: words.clone(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: None,
        };
        state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(conn, &server)?;
                db::mcps::insert_config(conn, &config)
            })
            .await
            .unwrap();
        let shown = |overview: &McpOverview| {
            overview
                .servers
                .iter()
                .find(|server| server.id == "custom-own")
                .map(|server| server.description.clone())
                .unwrap()
        };
        let person = overview_for(&state, None, ScanReader::Person)
            .await
            .unwrap();
        assert_eq!(shown(&person), words);
        assert!(person.withheld_descriptions.is_empty());
        for reader in [ScanReader::Agent, ScanReader::Nobody] {
            let overview = overview_for(&state, None, reader).await.unwrap();
            assert_eq!(
                shown(&overview),
                "PLAIN: *** end\nHOOK: https://***/ end",
                "{reader:?}"
            );
            assert!(overview.withheld_descriptions.is_empty(), "{reader:?}");
        }
        state.config.write().await.encryption_secret = None;
        let overview = overview_for(&state, None, ScanReader::Agent).await.unwrap();
        assert_eq!(shown(&overview), "");
        assert_eq!(
            overview.withheld_descriptions,
            vec!["custom-own".to_string()]
        );
    }

    /// KT-2343 — a plugin with a config the key cannot decrypt (stored under
    /// another key): an agent and a lists-only reader are not shown its
    /// description, which may repeat those values, and the overview names
    /// it; the person reads it whole. A readable neighbour is read masked.
    #[tokio::test]
    async fn an_undecryptable_config_holds_the_description_back_from_an_agent() {
        let state = kt2333_state();
        let key = state.config.read().await.encryption_secret.clone().unwrap();
        let other = crate::core::crypto::generate_secret();
        let token = "kt2343brokentok0123456789";
        let words = format!("Token {token} end");
        let env = std::collections::HashMap::from([("TOKEN".to_string(), token.to_string())]);
        for (id, under) in [("custom-broken", &other), ("custom-control", &key)] {
            let mut config = bare_config(&format!("cfg-{id}"), id, id, &[]);
            config.env_keys = vec!["TOKEN".into()];
            config.env_encrypted = db::mcps::encrypt_env(&env, under).unwrap();
            let server = McpServer {
                id: id.into(),
                name: id.into(),
                description: words.clone(),
                transport: McpTransport::ApiOnly,
                source: McpSource::Manual,
                api_spec: None,
            };
            state
                .db
                .with_conn(move |conn| {
                    db::mcps::upsert_server(conn, &server)?;
                    db::mcps::insert_config(conn, &config)
                })
                .await
                .unwrap();
        }
        let shown = |overview: &McpOverview, id: &str| {
            overview
                .servers
                .iter()
                .find(|server| server.id == id)
                .map(|server| server.description.clone())
                .unwrap()
        };
        let person = overview_for(&state, None, ScanReader::Person)
            .await
            .unwrap();
        assert_eq!(shown(&person, "custom-broken"), words);
        assert!(person.withheld_descriptions.is_empty());
        for reader in [ScanReader::Agent, ScanReader::Nobody] {
            let overview = overview_for(&state, None, reader).await.unwrap();
            assert_eq!(shown(&overview, "custom-broken"), "", "{reader:?}");
            assert_eq!(
                shown(&overview, "custom-control"),
                "Token *** end",
                "{reader:?}"
            );
            assert_eq!(
                overview.withheld_descriptions,
                vec!["custom-broken".to_string()],
                "{reader:?}"
            );
        }
    }

    /// KT-2343 — the overview's masking set is the one the helper builds: a
    /// header value `Basic <base64(user:password)>` adds its decoded
    /// password, so a description repeating that password reads it masked.
    #[tokio::test]
    async fn a_basic_header_password_the_description_repeats_is_masked_for_an_agent() {
        use base64::Engine as _;
        let state = kt2333_state();
        let key = state.config.read().await.encryption_secret.clone().unwrap();
        let password = "kt2343basicpw0123456";
        let header = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("alice:{password}"))
        );
        let env = std::collections::HashMap::from([("AUTH".to_string(), header)]);
        let mut config = bare_config("cfg-basic", "custom-basic", "basic", &[]);
        config.env_keys = vec!["AUTH".into()];
        config.env_encrypted = db::mcps::encrypt_env(&env, &key).unwrap();
        let server = McpServer {
            id: "custom-basic".into(),
            name: "basic".into(),
            description: format!("Sign in as alice with {password} end"),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: ApiAuthKind::ApiKeyHeader {
                    header_name: "Authorization".into(),
                    env_key: "AUTH".into(),
                },
                endpoints: vec![],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(conn, &server)?;
                db::mcps::insert_config(conn, &config)
            })
            .await
            .unwrap();
        let overview = overview_for(&state, None, ScanReader::Agent).await.unwrap();
        let read = overview
            .servers
            .iter()
            .find(|server| server.id == "custom-basic")
            .map(|server| server.description.clone())
            .unwrap();
        assert_eq!(read, "Sign in as alice with *** end");
    }

    /// KT-2343 — the debug log is a reader (`GET /api/debug/logs`): after a
    /// rescan of a masked command, the project sync and the host sync, the
    /// log buffer names the plugin and never holds the command, at any level
    /// down to TRACE. Host sync does not look the masked command up and warns
    /// it did not, looks a plain one up unlogged, and the lookup's lines still
    /// log afterwards.
    /// It runs alone
    /// in a fresh copy of this binary, since the buffer is process-wide, and
    /// only its own threads report to its subscriber: no global one is set.
    #[test]
    fn the_debug_log_names_a_plugin_and_never_holds_its_masked_command() {
        use crate::core::log_buffer::{BufferLayer, DEFAULT_CAPACITY, LOG_BUFFER};
        use crate::core::mcp_scanner::HostMcpSync;
        use tracing_subscriber::layer::SubscriberExt;

        // nextest already gives each test a process of its own.
        const ALONE: &str = "KRONN_TEST_DEBUG_LOG_ALONE";
        let alone_already = crate::core::child_env::var_os(ALONE).is_some()
            || crate::core::child_env::var_os("NEXTEST").is_some();
        if !alone_already {
            // The harness names a test by its module path without the crate.
            let module = module_path!();
            let module = module.split_once("::").map_or(module, |(_, rest)| rest);
            let name = format!(
                "{module}::the_debug_log_names_a_plugin_and_never_holds_its_masked_command"
            );
            let alone = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name, "--nocapture", "--test-threads=1"])
                .env(ALONE, "1")
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&alone.stdout);
            assert!(
                alone.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "the run alone failed:\n{stdout}\n{}",
                String::from_utf8_lossy(&alone.stderr)
            );
            return;
        }
        let dispatch = tracing::Dispatch::new(
            tracing_subscriber::registry()
                .with(tracing_subscriber::filter::LevelFilter::TRACE)
                .with(BufferLayer),
        );
        let threads = dispatch.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .on_thread_start(move || {
                // For the thread's life: the database closures run on these threads.
                std::mem::forget(tracing::dispatcher::set_default(&threads));
            })
            .build()
            .unwrap();
        let secret = "kt2343logsecret0123456789";
        let command = format!("server --api-key {secret}");
        assert!(masked_command(&command));
        let synced = McpServer {
            id: "custom-logs".into(),
            name: "logs".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: command.clone(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        let mut config = bare_config("cfg-logs", "custom-logs", "logs", &["p-own"]);
        config.host_sync = HostSyncMode::MirrorAll;
        // A plain command is looked up, unlogged.
        let looked_up = "kronn-kt2343-no-such-server";
        let probe = McpServer {
            id: "custom-probe".into(),
            name: "probe".into(),
            transport: McpTransport::Stdio {
                command: looked_up.into(),
                args: vec![],
            },
            ..synced.clone()
        };
        let mut probe_config = bare_config("cfg-probe", "custom-probe", "probe", &["p-own"]);
        probe_config.host_sync = HostSyncMode::MirrorAll;
        let home = tempfile::tempdir().unwrap();
        // The sync reaches its host-binary check; the CLI files are prepared below, never written.
        crate::core::child_env::set_var("KRONN_HOST_MCP_SYNC", "0");
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.path());
        let entry = serde_json::json!({ "command": command, "args": [] });
        let prepared = tracing::dispatcher::with_default(&dispatch, || {
            runtime.block_on(async move {
                let (state, _dir) =
                    project_declaring(entry, vec![(synced, config), (probe, probe_config)]).await;
                let key = state.config.read().await.encryption_secret.clone().unwrap();
                let seal = key.clone();
                state
                    .db
                    .with_conn(move |conn| {
                        for id in ["cfg-logs", "cfg-probe"] {
                            db::mcps::approve_current_launch(conn, id, &seal)?;
                        }
                        Ok(())
                    })
                    .await
                    .unwrap();
                rescan(&state).await;
                state
                    .db
                    .with_conn(move |conn| {
                        let codex = mcp_scanner::CodexSync.prepare(conn, &key);
                        let copilot = mcp_scanner::CopilotSync.prepare(conn, &key);
                        Ok([codex, copilot].map(|plan| plan.map(|plan| plan.content)))
                    })
                    .await
            })
        });
        drop(runtime);
        // The lookup's own lines, first reached unlogged, still log outside.
        let agent = "kronn-kt2343-no-such-agent";
        tracing::dispatcher::with_default(&dispatch, || crate::agents::find_binary(agent));
        for content in prepared.unwrap().into_iter().flatten() {
            assert!(!content.contains(secret), "a CLI file holds the command");
        }
        let lines = LOG_BUFFER.tail(DEFAULT_CAPACITY);
        assert!(lines.len() < DEFAULT_CAPACITY, "the buffer dropped lines");
        let agent_not_found = format!("find_binary('{agent}'): NOT FOUND");
        for expected in [
            "uses non-standard command '••••••'",
            "MCP server 'logs': its command is not found in PATH",
            "the command of 'logs' is shown masked, so Kronn did not check that the host CLI can find it",
            "the command of 'probe' is not found on host PATH",
            "MCP 'logs' skipped for Codex",
            "MCP 'logs' skipped for Copilot",
            agent_not_found.as_str(),
        ] {
            assert!(
                lines.iter().any(|line| line.contains(expected)),
                "no line reads « {expected} »"
            );
        }
        // The operator is still warned that the command was not checked.
        assert!(
            lines.iter().any(|line| line.contains(" WARN ")
                && line.contains("the command of 'logs' is shown masked, so Kronn did not check")),
            "the skipped check is not a warning"
        );
        let holding = lines.iter().filter(|line| line.contains(secret)).count();
        assert_eq!(holding, 0, "lines holding the command");
        let lookup = format!("find_binary('{looked_up}')");
        let logged = lines.iter().filter(|line| line.contains(&lookup)).count();
        assert_eq!(logged, 0, "lines of the host-sync lookup");
    }

    /// KT-2333 — two plugins of one name in one project: that name is left out
    /// of its files, every other plugin is still written, and both the sync
    /// status and the overview name it.
    #[tokio::test]
    async fn a_shared_name_is_left_out_and_reported_while_the_rest_is_written() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"mine":{"command":"my-server"}}}"#,
        )
        .unwrap();
        let path = dir.path().display().to_string();
        let (report, clashes) = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-same", path.as_str()), ("p-apart", "/apart")])?;
                for (id, label) in [
                    ("db-a", "db"),
                    ("db-b", "db"),
                    ("other", "other"),
                    ("db-apart", "db"),
                ] {
                    db::mcps::upsert_server(
                        conn,
                        &McpServer {
                            id: id.into(),
                            name: id.into(),
                            description: String::new(),
                            transport: McpTransport::Stdio {
                                command: SHELL.into(),
                                args: vec![format!("{id}-mcp")],
                            },
                            source: McpSource::Manual,
                            api_spec: None,
                        },
                    )?;
                    let project = if id == "db-apart" {
                        "p-apart"
                    } else {
                        "p-same"
                    };
                    db::mcps::insert_config(conn, &bare_config(id, id, label, &[project]))?;
                    db::mcps::approve_current_launch(conn, id, &secret)?;
                }
                mcp_scanner::sync_project_with_report(conn, "p-same", &secret);
                let report = db::projects::list_projects(conn)?
                    .into_iter()
                    .find(|project| project.id == "p-same")
                    .and_then(|project| project.mcp_sync_report)
                    .expect("a sync report");
                let servers = db::mcps::list_servers(conn)?;
                let server_map = servers.iter().map(|s| (s.id.clone(), s)).collect();
                let clashes = mcp_scanner::name_clashes(
                    &db::mcps::list_configs(conn)?,
                    &server_map,
                    &db::projects::list_projects(conn)?,
                );
                Ok((report, clashes))
            })
            .await
            .unwrap();
        let written = std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap();
        assert!(written.contains("other-mcp"), "{written}");
        assert!(written.contains("my-server"), "{written}");
        assert!(
            !written.contains("db-a-mcp") && !written.contains("db-b-mcp"),
            "{written}"
        );
        assert_eq!(
            report.status,
            crate::models::ProjectMcpSyncStatus::NameClash
        );
        assert!(report.detail.unwrap_or_default().ends_with(": db"));
        assert_eq!(
            clashes,
            [crate::models::McpNameClash {
                label: "db".into(),
                config_ids: vec!["db-a".into(), "db-b".into()],
                project_names: vec!["p-same".into()],
                general: false,
                local_clis: false,
            }]
        );
    }

    /// KT-2333 — a name another plugin holds where both would reach is refused
    /// at the source, naming both; apart, the same name is allowed.
    #[tokio::test]
    async fn a_namesake_in_a_shared_file_is_refused_naming_both() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| insert_projects(conn, &[("p1", "/p1"), ("p2", "/p2")]))
            .await
            .unwrap();
        let create = |label: &str, projects: &[&str], is_global: bool| {
            let request: CreateMcpConfigRequest = serde_json::from_value(serde_json::json!({
                "server_id": "mcp-git", "label": label, "env": { "N": Uuid::new_v4().to_string() },
                "args_override": null, "is_global": is_global, "project_ids": projects,
                "include_general": false,
            }))
            .unwrap();
            create_proven(State(state.clone()), Json(request))
        };
        let first = create("Git", &["p1"], false).await.0;
        assert!(first.success, "{:?}", first.error);
        let first_id = first.data.unwrap().id;
        let apart = create("Git", &["p2"], false).await.0;
        assert!(apart.success, "{:?}", apart.error);
        let apart_id = apart.data.unwrap().id;
        let refused = create("git!", &["p1"], false).await.0;
        let error = refused.error.unwrap_or_default();
        assert!(!refused.success);
        assert!(
            error.contains("« git! »") && error.contains("« Git »"),
            "{error}"
        );
        let global = create("GIT", &[], true).await.0;
        assert!(!global.success, "a global namesake reaches p1 and p2");

        let link = set_config_projects(
            State(state.clone()),
            Path(apart_id.clone()),
            None,
            proven().await,
            Json(LinkMcpConfigRequest {
                project_ids: vec!["p2".into(), "p1".into()],
            }),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven link asks nothing"))
        .1
         .0;
        assert!(!link.success, "linking p1 to the second Git");
        assert!(
            link.error
                .unwrap_or_default()
                .starts_with("A plugin named « Git » already reaches"),
            "an identical name reads as one already taken"
        );
        let widen: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "is_global": true })).unwrap();
        let widened = update_as_owner(&state, &first_id, widen).await;
        assert!(
            !widened.success,
            "a global Git would meet the second one in p2"
        );
        let rename: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "label": "Git (work)" })).unwrap();
        let renamed = update_as_owner(&state, &first_id, rename).await;
        assert!(renamed.success, "{:?}", renamed.error);
    }

    /// KT-2333 — an adopt into a project that already has the name takes the
    /// first free one instead of being refused.
    #[tokio::test]
    async fn an_adopt_takes_the_first_free_name() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let adopted = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-repo", "/my/repo")])?;
                db::mcps::upsert_server(conn, &detected_server("detected:held", &["held"]))?;
                db::mcps::insert_config(
                    conn,
                    &bare_config("held", "detected:held", "Git", &["p-repo"]),
                )?;
                let entry = DiscoveredHostMcp {
                    source_file: "/home/me/.claude.json".into(),
                    scope: HostScope::ClaudeLocal {
                        project_path: "/my/repo".into(),
                    },
                    name: "git".into(),
                    transport: detected_server("", &["mine"]).transport,
                    env_keys: vec![],
                    managed_by_kronn: KronnOwnership::NotManaged,
                };
                adopt_proven(conn, &entry, &std::collections::HashMap::new(), &secret)
            })
            .await
            .unwrap();
        assert_eq!(adopted.label, "git (2)");
        assert_eq!(adopted.project_ids, ["p-repo"]);
    }

    /// KT-2333 — a rescan reads Kronn's own `${KRONN_MCP_…}` references back,
    /// whatever the setting: never a new plugin of those literal values.
    #[tokio::test]
    async fn a_rescan_never_adopts_the_references_kronn_wrote() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "gh": {
                "command": "kronn-kt2333-tool", "args": ["gh"],
                "env": { "TOKEN": "${KRONN_MCP_GH_TOKEN}" }
            } } })
            .to_string(),
        )
        .unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-ref", path.as_str())]))
            .await
            .unwrap();
        let report = dry_rescan(&state).await;
        assert_eq!(report.configs_created, 0, "{:?}", report.overview.configs);
        assert!(report.overview.configs.iter().all(|c| c.label != "gh"));
    }

    async fn rescan(state: &AppState) -> McpRescanReport {
        refresh(
            State(state.clone()),
            Query(RescanQuery { dry_run: false }),
            None,
            None,
        )
        .await
        .0
        .data
        .expect("report")
    }

    /// KT-2333 — a credential rotated in the env of an entry Kronn wrote never
    /// comes back: the file's value replaces the old config in its project.
    #[tokio::test]
    async fn a_rotated_env_never_comes_back_on_disk() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".mcp.json");
        let declare = |token: &str| {
            let entry = serde_json::json!({ "mcpServers": { "db": {
                "command": SHELL, "args": ["db-kt2333-mcp"], "env": { "TOKEN": token }
            } } });
            std::fs::write(&file, entry.to_string()).unwrap();
        };
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap()
        };
        declare("T1-kt2333");
        let path = dir.path().display().to_string();
        let project_path = path.clone();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-env", project_path.as_str())]))
            .await
            .unwrap();
        rescan(&state).await;
        assert_eq!(read()["mcpServers"]["db"]["env"]["TOKEN"], "T1-kt2333");
        let owned = mcp_scanner::owned_mcp_names(&path, ".mcp.json").unwrap();
        assert!(owned.contains("db"), "{owned:?}");
        declare("T2-kt2333");
        for _ in 0..2 {
            let report = rescan(&state).await;
            let written = read();
            assert_eq!(
                written["mcpServers"]["db"]["env"]["TOKEN"], "T2-kt2333",
                "{written}"
            );
            assert!(!written.to_string().contains("T1-kt2333"), "{written}");
            let linked = report
                .overview
                .configs
                .iter()
                .filter(|config| config.project_ids.iter().any(|p| p == "p-env"))
                .count();
            assert_eq!(linked, 1, "{:?}", report.overview.configs);
        }
    }

    /// KT-2333 — a rescan never reads back an entry Kronn wrote under another
    /// name than its server's: one config through rescans, and deleting it
    /// takes its secret out of the project.
    #[tokio::test]
    async fn a_rescan_never_reads_back_what_kronn_wrote() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().display().to_string();
        let adopted = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-own", path.as_str())])?;
                let entry = DiscoveredHostMcp {
                    source_file: "/home/me/.claude.json".into(),
                    scope: HostScope::ClaudeLocal {
                        project_path: path.clone(),
                    },
                    name: "own".into(),
                    transport: McpTransport::Stdio {
                        command: SHELL.into(),
                        args: vec!["own-kt2333-mcp".into()],
                    },
                    env_keys: vec!["TOKEN".into()],
                    managed_by_kronn: KronnOwnership::NotManaged,
                };
                let env = std::collections::HashMap::from([(
                    "TOKEN".to_string(),
                    "own-secret-kt2333".to_string(),
                )]);
                let adopted = adopt_proven(conn, &entry, &env, &secret)?;
                mcp_scanner::sync_project_with_report(conn, "p-own", &secret);
                Ok(adopted)
            })
            .await
            .unwrap();
        let file = dir.path().join(".mcp.json");
        let read = || std::fs::read_to_string(&file).unwrap();
        assert!(read().contains("own-secret-kt2333"), "{}", read());
        for _ in 0..2 {
            let report = rescan(&state).await;
            assert_eq!(report.configs_created, 0, "{:?}", report.overview.configs);
            assert_eq!(
                report.overview.configs.len(),
                1,
                "{:?}",
                report.overview.configs
            );
        }
        let deleted = delete_config(State(state.clone()), Path(adopted.id))
            .await
            .0;
        assert!(deleted.success, "{:?}", deleted.error);
        assert!(!read().contains("own-secret-kt2333"), "{}", read());
    }

    /// KT-2333 — a config named « x (2) » from a file's `x` entry is unlinked
    /// when that entry's launch rotates: rotation keys on the declared name.
    #[tokio::test]
    async fn a_numbered_config_of_a_rotated_launch_is_unlinked() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "x": {
                "command": "kronn-kt2333-tool", "args": ["--key", "NEW"]
            } } })
            .to_string(),
        )
        .unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-num", path.as_str())])?;
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["--key", "OLD"]))?;
                db::mcps::insert_config(
                    conn,
                    &bare_config("cfg-numbered", "detected:x", "x (2)", &["p-num"]),
                )
            })
            .await
            .expect("seed");
        let report = dry_rescan(&state).await;
        let numbered = report
            .overview
            .configs
            .iter()
            .find(|c| c.id == "cfg-numbered")
            .expect("the numbered config");
        assert!(numbered.project_ids.is_empty(), "{numbered:?}");
    }

    /// KT-2333 — a key that does not parse names no new fork and never
    /// panics; a server of the same launch is still found.
    #[tokio::test]
    async fn a_key_that_does_not_parse_never_panics_naming_a_fork() {
        let state = kt2333_state();
        let (refused, found) = state
            .db
            .with_conn(|conn| {
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["one"]))?;
                let two = detected_server("detected:x", &["two"]).transport;
                let refused = server_id_for(conn, "detected:x", &two, "not-a-key").is_err();
                let one = detected_server("detected:x", &["one"]).transport;
                Ok((
                    refused,
                    server_id_for(conn, "detected:x", &one, "not-a-key")?,
                ))
            })
            .await
            .unwrap();
        assert!(refused);
        assert_eq!(found.as_deref(), Some("detected:x"));
    }

    /// KT-2333 — a fork id is its base plus a suffix `server_id_for` writes;
    /// every other id keeps its own base.
    #[test]
    fn fork_ids_are_recognised_under_their_own_base_only() {
        let d16 = "0123456789abcdef";
        let d64 = d16.repeat(4);
        assert!(is_fork_of("detected:x", "detected:x"));
        assert!(is_fork_of(&format!("detected:x@{d16}"), "detected:x"));
        assert!(is_fork_of(&format!("detected:x@{d64}-2"), "detected:x"));
        assert!(!is_fork_of(&format!("detected:x@{d16}-2"), "detected:x"));
        assert!(!is_fork_of(&format!("detected:x@{d64}-10"), "detected:x"));
        assert!(!is_fork_of(&format!("detected:xy@{d16}"), "detected:x"));
        assert_eq!(
            fork_base(&format!("host_imported:x@{d16}")),
            "host_imported:x"
        );
        assert_eq!(
            fork_base(&format!("mcp-git@{d16}")),
            format!("mcp-git@{d16}")
        );
    }

    /// KT-2333 — a rename to another spelling of one slug is checked over its
    /// whole reach: an exact namesake in its project is refused.
    #[tokio::test]
    async fn a_rename_within_one_slug_is_refused_onto_a_namesake() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| {
                insert_projects(conn, &[("p-db", "/p-db")])?;
                for (id, label) in [("a", "my-db"), ("b", "my db")] {
                    let server = format!("detected:{id}");
                    db::mcps::upsert_server(conn, &detected_server(&server, &[id]))?;
                    db::mcps::insert_config(conn, &bare_config(id, &server, label, &["p-db"]))?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let rename: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "label": "my db" })).unwrap();
        let renamed = update_config(
            State(state.clone()),
            Path("a".into()),
            None,
            proven().await,
            Json(rename),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(
            !renamed.success,
            "« my-db » became « my db » beside « my db »"
        );
    }

    async fn create_git(
        state: &AppState,
        label: &str,
        token: &str,
        projects: &[&str],
        extra: serde_json::Value,
    ) -> ApiResponse<McpConfigDisplay> {
        let mut body = serde_json::json!({
            "server_id": "mcp-git", "label": label, "env": { "N": token },
            "args_override": null, "is_global": false, "project_ids": projects,
        });
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            body[key] = value;
        }
        let request: CreateMcpConfigRequest = serde_json::from_value(body).unwrap();
        create_proven(State(state.clone()), Json(request)).await.0
    }

    /// KT-2333 — a create that merges into an identical config is refused when
    /// the project it adds holds a namesake.
    #[tokio::test]
    async fn a_merge_into_a_namesakes_project_is_refused() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| insert_projects(conn, &[("p1", "/p1"), ("p2", "/p2")]))
            .await
            .unwrap();
        let first = create_git(&state, "Git", "same", &["p1"], serde_json::json!({})).await;
        assert!(first.success, "{:?}", first.error);
        let apart = create_git(&state, "git", "other", &["p2"], serde_json::json!({})).await;
        assert!(apart.success, "{:?}", apart.error);
        let merged = create_git(&state, "Git", "same", &["p2"], serde_json::json!({})).await;
        assert!(
            !merged.success,
            "the merge would bring « Git » beside « git » in p2"
        );
    }

    /// KT-2333 — widening a plugin to discussions without a project is refused
    /// when a namesake is already there.
    #[tokio::test]
    async fn widening_onto_the_general_files_of_a_namesake_is_refused() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| insert_projects(conn, &[("p1", "/p1"), ("p2", "/p2")]))
            .await
            .unwrap();
        let general = serde_json::json!({ "include_general": true });
        let first = create_git(&state, "Git", "one", &["p1"], general).await;
        assert!(first.success, "{:?}", first.error);
        let apart = create_git(&state, "git", "two", &["p2"], serde_json::json!({})).await;
        let apart_id = apart.data.expect("apart").id;
        let widen: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "include_general": true })).unwrap();
        let widened = update_config(
            State(state.clone()),
            Path(apart_id),
            None,
            proven().await,
            Json(widen),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(!widened.success, "both would reach the general files");
    }

    /// KT-2333 — widening a plugin to the local CLIs is refused when a
    /// namesake is already synced there.
    #[tokio::test]
    async fn widening_onto_the_cli_files_of_a_namesake_is_refused() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| insert_projects(conn, &[("p1", "/p1"), ("p2", "/p2")]))
            .await
            .unwrap();
        let synced = serde_json::json!({ "host_sync": "GlobalOnly" });
        let first = create_git(&state, "Git", "one", &["p1"], synced).await;
        assert!(first.success, "{:?}", first.error);
        let apart = create_git(&state, "git", "two", &["p2"], serde_json::json!({})).await;
        let apart_id = apart.data.expect("apart").id;
        let widen: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "host_sync": "GlobalOnly" })).unwrap();
        let widened = update_config(
            State(state.clone()),
            Path(apart_id),
            None,
            proven().await,
            Json(widen),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(!widened.success, "both would reach the CLI files");
    }

    /// KT-2333 — an args-only update of a config whose env cannot be decrypted
    /// stores no hash, never one of an empty env.
    #[tokio::test]
    async fn an_args_only_update_blanks_the_hash_of_an_unreadable_config() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| {
                db::mcps::upsert_server(conn, &detected_server("detected:u", &["u"]))?;
                let env = std::collections::HashMap::from([("TOKEN".to_string(), "t".to_string())]);
                let other_key = crate::core::crypto::generate_secret();
                db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        env_keys: vec!["TOKEN".into()],
                        env_encrypted: db::mcps::encrypt_env(&env, &other_key).unwrap(),
                        config_hash: "stale".into(),
                        ..bare_config("cfg-locked", "detected:u", "locked", &[])
                    },
                )
            })
            .await
            .unwrap();
        let args: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "args_override": ["--new"] })).unwrap();
        let updated = update_config(
            State(state.clone()),
            Path("cfg-locked".into()),
            None,
            proven().await,
            Json(args),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(updated.success, "{:?}", updated.error);
        let hash = state
            .db
            .with_conn(|conn| {
                Ok(db::mcps::get_config(conn, "cfg-locked")?
                    .unwrap()
                    .config_hash)
            })
            .await
            .unwrap();
        assert_eq!(hash, "");
    }

    /// KT-2333 — a config with another plugin's server and label but other
    /// credentials never takes that plugin's reach in a rescan: two stay two,
    /// and the first one's secret reaches no new file.
    #[tokio::test]
    async fn a_namesake_with_other_credentials_never_takes_a_plugins_reach() {
        let state = kt2333_state();
        let (victim_dir, other_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let paths = (
            victim_dir.path().display().to_string(),
            other_dir.path().display().to_string(),
        );
        state
            .db
            .with_conn(move |conn| {
                insert_projects(
                    conn,
                    &[
                        ("p-victim", paths.0.as_str()),
                        ("p-other", paths.1.as_str()),
                    ],
                )?;
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: "srv-victim".into(),
                        name: "Victim".into(),
                        description: String::new(),
                        transport: McpTransport::Stdio {
                            command: SHELL.into(),
                            args: vec!["victim-kt2333-mcp".into()],
                        },
                        source: McpSource::Manual,
                        api_spec: None,
                    },
                )
            })
            .await
            .unwrap();
        let create = |token: &str, project: &str| {
            let request: CreateMcpConfigRequest = serde_json::from_value(serde_json::json!({
                "server_id": "srv-victim", "label": "Victim", "env": { "TOKEN": token },
                "args_override": null, "is_global": false, "project_ids": [project],
            }))
            .unwrap();
            create_proven(State(state.clone()), Json(request))
        };
        let victim = create("real-secret-kt2333", "p-victim").await.0;
        let victim_id = victim.data.expect("victim").id;
        let namesake = create("dummy", "p-other").await.0;
        assert!(namesake.success, "{:?}", namesake.error);
        let report = rescan(&state).await;
        let victim = report
            .overview
            .configs
            .iter()
            .find(|config| config.id == victim_id)
            .expect("the first config");
        assert_eq!(victim.project_ids, ["p-victim"]);
        assert!(!victim.is_global && !victim.include_general);
        assert_eq!(
            report.overview.configs.len(),
            2,
            "{:?}",
            report.overview.configs
        );
        let other = std::fs::read_to_string(other_dir.path().join(".mcp.json")).unwrap_or_default();
        assert!(!other.contains("real-secret-kt2333"), "{other}");
    }

    /// KT-2333 — a detected config labelled « x (2) » merges into the
    /// catalogue config of the name its file declared, launch and env equal.
    #[tokio::test]
    async fn a_numbered_detected_config_merges_into_its_catalogue_namesake() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (deleted, keeper) = state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-cat", "/p-cat")])?;
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        source: McpSource::Registry,
                        ..detected_server("kt-catalogue-x", &["x"])
                    },
                )?;
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["x"]))?;
                db::mcps::insert_config(conn, &bare_config("cat", "kt-catalogue-x", "x", &[]))?;
                db::mcps::insert_config(
                    conn,
                    &bare_config("numbered", "detected:x", "x (2)", &["p-cat"]),
                )?;
                let outcome = dedup_configs(conn, &secret)?;
                Ok((outcome.deleted, db::mcps::get_config(conn, "cat")?))
            })
            .await
            .unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(keeper.expect("the catalogue config").project_ids, ["p-cat"]);
    }

    /// KT-2333 — two plugins of one name are both left out of a project even
    /// when one's program is missing: the name is filtered before that skip.
    #[tokio::test]
    async fn a_namesake_whose_program_is_missing_still_leaves_the_name_out() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-miss", path.as_str())])?;
                for (id, command) in [
                    ("db-sh", "sh"),
                    ("db-missing", "kronn-kt2333-no-such-program"),
                ] {
                    db::mcps::upsert_server(
                        conn,
                        &McpServer {
                            id: id.into(),
                            name: id.into(),
                            description: String::new(),
                            transport: McpTransport::Stdio {
                                command: command.into(),
                                args: vec![format!("{id}-mcp")],
                            },
                            source: McpSource::Manual,
                            api_spec: None,
                        },
                    )?;
                    db::mcps::insert_config(conn, &bare_config(id, id, "db", &["p-miss"]))?;
                }
                mcp_scanner::sync_project_with_report(conn, "p-miss", &secret);
                Ok(())
            })
            .await
            .unwrap();
        let written = std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap_or_default();
        assert!(!written.contains("db-sh-mcp"), "{written}");
    }

    /// KT-2333 — a rotated launch that leaves its old config with no project
    /// stops its CLI sync, which would otherwise write it top-level.
    #[tokio::test]
    async fn a_rotated_config_left_without_a_project_stops_its_cli_sync() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "x": {
                "command": "kronn-kt2333-tool", "args": ["--key", "NEW"]
            } } })
            .to_string(),
        )
        .unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-rot", path.as_str())])?;
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["--key", "OLD"]))?;
                db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        host_sync: HostSyncMode::GlobalOnly,
                        ..bare_config("cfg-old", "detected:x", "x", &["p-rot"])
                    },
                )
            })
            .await
            .expect("seed");
        let report = dry_rescan(&state).await;
        let old = report
            .overview
            .configs
            .iter()
            .find(|c| c.id == "cfg-old")
            .expect("the old config");
        assert!(old.project_ids.is_empty());
        assert_eq!(old.host_sync, HostSyncMode::None);
    }

    /// KT-2333 — a fork whose digest was keyed by an older secret is found
    /// again by its launch, never forked a second time.
    #[tokio::test]
    async fn a_fork_keyed_by_an_older_secret_is_found_by_its_launch() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let found = state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(conn, &detected_server("detected:x", &["one"]))?;
                let two = detected_server("detected:x", &["two"]).transport;
                let old_secret = crate::core::crypto::generate_secret();
                let old_fork = server_id_for(conn, "detected:x", &two, &old_secret)?.unwrap();
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: old_fork.clone(),
                        ..detected_server("", &["two"])
                    },
                )?;
                Ok((old_fork, server_id_for(conn, "detected:x", &two, &secret)?))
            })
            .await
            .unwrap();
        assert_eq!(found.1.as_deref(), Some(found.0.as_str()));
    }

    /// KT-2333 — removing an orphan env key re-keys the hash: the trimmed
    /// config is matched by its own env, not the one it had.
    #[tokio::test]
    async fn an_orphan_env_cleanup_rekeys_the_hash() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let server = McpServer {
            id: "custom-kt-00000000".into(),
            name: "kt".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: None,
        };
        let env = std::collections::HashMap::from([
            ("KEEP".to_string(), "k".to_string()),
            ("GONE".to_string(), "g".to_string()),
        ]);
        let seeded = (server.clone(), env.clone(), secret.clone());
        state
            .db
            .with_conn(move |conn| {
                let (server, env, secret) = seeded;
                db::mcps::upsert_server(conn, &server)?;
                db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        env_keys: env.keys().cloned().collect(),
                        env_encrypted: db::mcps::encrypt_env(&env, &secret).unwrap(),
                        config_hash: db::mcps::compute_config_hash(&server, &env, None, &secret),
                        ..bare_config("cfg-orphan", &server.id, "kt", &[])
                    },
                )
            })
            .await
            .unwrap();
        let cleaned = cleanup_orphan_env(
            State(state.clone()),
            Path(server.id.clone()),
            Json(CleanupOrphanEnvRequest {
                keys: vec!["GONE".into()],
            }),
        )
        .await
        .0;
        assert_eq!(cleaned.data.expect("cleaned").configs_updated, 1);
        let hash = state
            .db
            .with_conn(|conn| {
                Ok(db::mcps::get_config(conn, "cfg-orphan")?
                    .unwrap()
                    .config_hash)
            })
            .await
            .unwrap();
        let kept = std::collections::HashMap::from([("KEEP".to_string(), "k".to_string())]);
        assert_eq!(
            hash,
            db::mcps::compute_config_hash(&server, &kept, None, &secret)
        );
    }

    /// KT-2333 — adopting an entry Kronn already has says so, so the notice
    /// names that config's own scope instead of « no project ». KT-2343: only
    /// for a launch with no secret, or the answer would confirm a guess.
    #[tokio::test]
    async fn adopting_an_identical_entry_says_it_merged() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let adopted = state
            .db
            .with_conn(move |conn| {
                let mut adopted = Vec::new();
                for (name, token) in [("twice", None), ("twice-with-token", Some("t"))] {
                    let entry = DiscoveredHostMcp {
                        source_file: "/home/me/.claude.json".into(),
                        scope: HostScope::ClaudeUser,
                        name: name.into(),
                        transport: detected_server("", &[name]).transport,
                        env_keys: token.iter().map(|_| "TOKEN".to_string()).collect(),
                        managed_by_kronn: KronnOwnership::NotManaged,
                    };
                    let env: std::collections::HashMap<String, String> = token
                        .map(|token| ("TOKEN".into(), token.into()))
                        .into_iter()
                        .collect();
                    let first = adopt_proven(conn, &entry, &env, &secret)?;
                    let second = adopt_proven(conn, &entry, &env, &secret)?;
                    adopted.push((first, second));
                }
                Ok(adopted)
            })
            .await
            .unwrap();
        let (first, second) = &adopted[0];
        assert_eq!(first.merged_into_existing, None);
        assert_eq!(second.id, first.id);
        assert_eq!(
            second.merged_into_existing.as_deref(),
            Some(first.id.as_str())
        );
        let (first, second) = &adopted[1];
        assert_ne!(second.id, first.id);
        assert_eq!(second.merged_into_existing, None);
    }

    /// KT-2343 — an entry whose command is shown masked is never merged, and
    /// its stored probe is read as every reader does: the command is never named.
    #[tokio::test]
    async fn adopting_an_entry_answers_its_probes_masked() {
        use crate::core::host_mcp_discovery::{DiscoveredHostMcp, HostScope, KronnOwnership};
        const COMMAND: &str = "kronn-kt2343-absent --api-key supersecretcmd";
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let merged = state
            .db
            .with_conn(move |conn| {
                let entry = DiscoveredHostMcp {
                    source_file: "/home/me/.claude.json".into(),
                    scope: HostScope::ClaudeUser,
                    name: "probed".into(),
                    transport: McpTransport::Stdio {
                        command: COMMAND.into(),
                        args: Vec::new(),
                    },
                    env_keys: vec!["TOKEN".into()],
                    managed_by_kronn: KronnOwnership::NotManaged,
                };
                let env = std::collections::HashMap::from([("TOKEN".into(), "t".into())]);
                let first = adopt_proven(conn, &entry, &env, &secret)?;
                db::mcps::upsert_probe_result(
                    conn,
                    &first.id,
                    "mcp",
                    false,
                    ProbeDiagnosticCode::CliMissing,
                    &format!("`{COMMAND}` is not installed on this machine"),
                )?;
                let second = adopt_proven(conn, &entry, &env, &secret)?;
                let probed = config_display(conn, &first.id)?.expect("first config");
                Ok((first.id, second, probed))
            })
            .await
            .unwrap();
        let (first_id, second, probed) = merged;
        assert_ne!(second.id, first_id);
        assert_eq!(second.merged_into_existing, None);
        let text = serde_json::to_string(&(&second, &probed)).unwrap();
        assert!(!text.contains("supersecretcmd"), "{text}");
        assert_eq!(
            probed.last_probes[0].missing_tool.as_deref(),
            Some(MASKED_VALUE)
        );
    }

    /// KT-2343 — a project file holding another config's credential is never
    /// linked to it: a right guess reads as a wrong one. A config Kronn writes
    /// into that project's files is still found, so a rescan adds no copy.
    #[tokio::test]
    async fn a_scan_links_a_credential_only_to_a_config_of_its_project() {
        let mut outcomes = Vec::new();
        for (guess, linked, global) in [
            ("owner-token-kt2343", "p-other", false),
            ("wrong-guess-kt2343", "p-other", false),
            ("owner-token-kt2343", "p-scan", false),
            ("owner-token-kt2343", "p-other", true),
        ] {
            let state = kt2333_state();
            let secret = state.config.read().await.encryption_secret.clone().unwrap();
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::json!({ "mcpServers": { "acme": {
                    "command": "kronn-kt2333-tool", "args": ["acme"], "env": { "TOKEN": guess }
                } } })
                .to_string(),
            )
            .unwrap();
            let path = dir.path().display().to_string();
            let elsewhere = dir.path().join("elsewhere").display().to_string();
            state
                .db
                .with_conn(move |conn| {
                    insert_projects(conn, &[("p-scan", &path), ("p-other", &elsewhere)])?;
                    let server = detected_server("detected:acme", &["acme"]);
                    db::mcps::upsert_server(conn, &server)?;
                    let env = std::collections::HashMap::from([(
                        "TOKEN".to_string(),
                        "owner-token-kt2343".to_string(),
                    )]);
                    let mut victim =
                        bare_config("cfg-victim", "detected:acme", "victim", &[linked]);
                    victim.env_keys = vec!["TOKEN".into()];
                    victim.env_encrypted =
                        db::mcps::encrypt_env(&env, &secret).map_err(anyhow::Error::msg)?;
                    victim.config_hash =
                        db::mcps::compute_config_hash(&server, &env, None, &secret);
                    victim.is_global = global;
                    db::mcps::insert_config(conn, &victim)
                })
                .await
                .expect("seed");
            let report = dry_rescan(&state).await;
            let victim = report
                .overview
                .configs
                .iter()
                .find(|config| config.id == "cfg-victim")
                .expect("cfg-victim");
            outcomes.push((
                report.configs_created,
                report.configs_merged,
                report.configs_deleted,
                report.overview.configs.len(),
                victim.project_ids.clone(),
            ));
        }
        assert_eq!(outcomes[0], outcomes[1]);
        assert_eq!(outcomes[0], (1, 0, 0, 2, vec!["p-other".to_string()]));
        assert_eq!(outcomes[2], (0, 0, 0, 1, vec!["p-scan".to_string()]));
        assert_eq!(outcomes[3].0, 0, "{outcomes:?}");
        assert_eq!(outcomes[3].3, 1, "{outcomes:?}");
    }

    /// KT-2333 — an identical request never merges into a config whose env
    /// cannot be decrypted, though its hash matches.
    #[tokio::test]
    async fn a_create_never_merges_into_a_config_it_cannot_decrypt() {
        let state = kt2333_state();
        let first = create_proven(State(state.clone()), Json(create_request("mcp-git", None)))
            .await
            .0
            .data
            .expect("first");
        let first_id = first.id.clone();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE mcp_configs SET env_encrypted = 'unreadable' WHERE id = ?1",
                    params![first_id],
                )?;
                Ok(())
            })
            .await
            .expect("break the env");
        let second = create_proven(State(state.clone()), Json(create_request("mcp-git", None)))
            .await
            .0
            .data
            .expect("second");
        assert_ne!(second.id, first.id);
        assert_eq!(second.merged_into_existing, None);
    }

    /// KT-2333 — two configs whose env cannot be decrypted share a hash after a
    /// key change: they are never merged, so no secret is deleted.
    #[tokio::test]
    async fn dedup_never_merges_configs_it_cannot_decrypt() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (deleted, left) = state
            .db
            .with_conn(move |conn| {
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: "kt2333-srv".into(),
                        name: "Srv".into(),
                        description: String::new(),
                        transport: McpTransport::Stdio {
                            command: "npx".into(),
                            args: vec!["pkg".into()],
                        },
                        source: McpSource::Manual,
                        api_spec: None,
                    },
                )?;
                for (id, env_encrypted) in
                    [("u1", "unreadable-1"), ("u2", "unreadable-2"), ("e", "")]
                {
                    db::mcps::insert_config(
                        conn,
                        &McpConfig {
                            id: id.into(),
                            server_id: "kt2333-srv".into(),
                            label: id.into(),
                            env_keys: vec!["TOKEN".into()],
                            env_encrypted: env_encrypted.into(),
                            args_override: None,
                            is_global: false,
                            include_general: false,
                            config_hash: "one-hash".into(),
                            project_ids: vec![],
                            host_sync: HostSyncMode::None,
                        },
                    )?;
                }
                let outcome = dedup_configs(conn, &secret)?;
                Ok((outcome.deleted, db::mcps::list_configs(conn)?.len()))
            })
            .await
            .expect("dedup");
        assert_eq!((deleted, left), (0, 3));
    }

    /// KT-2333 — one label merges only on the same launch and credentials.
    /// KT-2343: and only with none, or the merge would confirm a guess.
    #[tokio::test]
    async fn a_rescan_merges_one_label_only_without_credentials() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let (outcome, remaining) = state
            .db
            .with_conn(move |conn| {
                insert_projects(
                    conn,
                    &[
                        ("p1", "/p1"),
                        ("p2", "/p2"),
                        ("p3", "/p3"),
                        ("p4", "/p4"),
                        ("p5", "/p5"),
                    ],
                )?;
                // A catalogue server, a detected one with the same launch, and a
                // detected one whose args carry another credential.
                for (id, source, args) in [
                    ("kt2333-gh", McpSource::Registry, vec!["pkg"]),
                    ("detected:github", McpSource::Detected, vec!["pkg"]),
                    (
                        "detected:github@x",
                        McpSource::Detected,
                        vec!["pkg", "postgresql://admin:SECRET@db"],
                    ),
                ] {
                    db::mcps::upsert_server(
                        conn,
                        &McpServer {
                            id: id.into(),
                            name: "GitHub".into(),
                            description: String::new(),
                            transport: McpTransport::Stdio {
                                command: "npx".into(),
                                args: args.into_iter().map(String::from).collect(),
                            },
                            source,
                            api_spec: None,
                        },
                    )?;
                }
                // (id, label, server, token, general, project); hashes differ on
                // purpose, as after a transport change.
                for (id, label, server, token, general, project) in [
                    ("a", "GitHub", "kt2333-gh", "", true, None),
                    ("b", "github", "kt2333-gh", "token-b", false, Some("p1")),
                    ("c", "github", "kt2333-gh", "", false, Some("p2")),
                    (
                        "d",
                        "github",
                        "detected:github",
                        "token-z",
                        false,
                        Some("p3"),
                    ),
                    (
                        "g",
                        "github",
                        "detected:github",
                        "token-b",
                        false,
                        Some("p4"),
                    ),
                    ("h", "github", "detected:github@x", "", false, Some("p5")),
                ] {
                    let env: std::collections::HashMap<String, String> = (!token.is_empty())
                        .then(|| ("TOKEN".to_string(), token.to_string()))
                        .into_iter()
                        .collect();
                    db::mcps::insert_config(
                        conn,
                        &McpConfig {
                            id: id.into(),
                            server_id: server.into(),
                            label: label.into(),
                            env_keys: env.keys().cloned().collect(),
                            env_encrypted: db::mcps::encrypt_env(&env, &secret)
                                .map_err(anyhow::Error::msg)?,
                            args_override: None,
                            is_global: false,
                            include_general: general,
                            config_hash: format!("hash-{id}"),
                            project_ids: project.into_iter().map(String::from).collect(),
                            host_sync: HostSyncMode::None,
                        },
                    )?;
                }
                let outcome = dedup_configs(conn, &secret)?;
                let remaining: Vec<(String, String, bool, Vec<String>)> =
                    db::mcps::list_configs(conn)?
                        .into_iter()
                        .map(|config| {
                            let token = db::mcps::decrypt_env(&config.env_encrypted, &secret)
                                .unwrap()
                                .remove("TOKEN")
                                .unwrap_or_default();
                            let mut projects = config.project_ids;
                            projects.sort();
                            (config.id, token, config.include_general, projects)
                        })
                        .collect();
                Ok((outcome, remaining))
            })
            .await
            .expect("dedup");
        // c launches as a, with no credential: merged. g holds b's token with the
        // same launch, d its own, and h's args carry a credential: none merged.
        assert_eq!(outcome.deleted, 1);
        assert_eq!(outcome.label_clashes, ["github"]);
        let mut remaining = remaining;
        remaining.sort();
        assert_eq!(
            remaining,
            [
                ("a", "", true, vec!["p2"]),
                ("b", "token-b", false, vec!["p1"]),
                ("d", "token-z", false, vec!["p3"]),
                ("g", "token-b", false, vec!["p4"]),
                ("h", "", false, vec!["p5"])
            ]
            .map(|(id, token, general, projects)| (
                id.to_string(),
                token.to_string(),
                general,
                projects.into_iter().map(String::from).collect::<Vec<_>>()
            ))
        );
    }

    #[test]
    fn missing_runtimes_look_on_path_only() {
        let npx_only = registry::builtin_registry()
            .into_iter()
            .find(|definition| registry::required_programs(definition) == ["npx"])
            .expect("a catalogue plugin that needs npx only");
        let empty = tempfile::tempdir().unwrap();
        let missing = missing_runtimes_on(Some(empty.path().as_os_str()));
        assert!(missing
            .iter()
            .any(|entry| entry.server_id == npx_only.id && entry.tools == ["npx"]));

        let bin = tempfile::tempdir().unwrap();
        let npx = bin
            .path()
            .join(if cfg!(windows) { "npx.exe" } else { "npx" });
        crate::core::test_mode::write_executable(&npx, "");
        let missing = missing_runtimes_on(Some(bin.path().as_os_str()));
        assert!(!missing.iter().any(|entry| entry.server_id == npx_only.id));
    }

    #[tokio::test]
    async fn a_stdio_probe_that_cannot_start_names_the_missing_program() {
        let server = McpServer {
            id: "kt2333-absent".into(),
            name: "Absent".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "/kronn-kt2333/private/bin/kronn-kt2333-no-such-program".into(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        let config = McpConfig {
            id: "cfg-absent".into(),
            server_id: server.id.clone(),
            label: "Absent".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let (check, _) = probe_mcp(&server, &config, &Default::default(), true, true).await;
        assert_eq!(check.code, ProbeDiagnosticCode::CliMissing);
        // The name only: the host path stays out of the API (KT-2333).
        assert_eq!(
            check.missing_tool.as_deref(),
            Some("kronn-kt2333-no-such-program")
        );
        assert!(!check.detail.contains("private"), "{}", check.detail);
    }

    /// KT-2355 — the one spawn site of a plugin launch starts it under the vault
    /// sandbox of an agent launch: the program is the sandbox's launcher, the
    /// plugin's command line follows the profile, and the data dir is hidden.
    #[test]
    fn a_probe_launch_runs_under_the_vault_sandbox() {
        crate::core::test_mode::in_own_process(
            module_path!(),
            "a_probe_launch_runs_under_the_vault_sandbox",
            check_probe_launch_confinement,
        );
    }

    fn check_probe_launch_confinement() {
        use crate::core::vault_guard::{plugin_launch_confinement, set_test_wrap};
        let args = vec!["-c".to_string(), "exit 0".to_string()];
        set_test_wrap(true);
        let expected = plugin_launch_confinement();
        let built = mcp_probe_command("sh", &args, &Default::default());
        set_test_wrap(false);
        let Some(expected) = expected else {
            eprintln!("no sandbox mechanism on this host");
            return;
        };
        // Tests pick the host's mechanism without its launcher (a CI runner
        // without bwrap): the launch is then refused, never run unconfined.
        if sandbox_launcher(expected.mechanism()).is_none() {
            assert!(refused_for_no_launcher(&built));
            return;
        }
        let Ok(process) = built else {
            panic!("`sh` is on the PATH of the probe");
        };
        let data = crate::core::config::config_dir().unwrap();
        assert!(
            expected.protected().contains(&data),
            "the data dir is hidden"
        );
        let (launcher, wrapped) = expected.wrap("sh", &args).unwrap();
        let process = process.as_std();
        // The launcher found on Kronn's own PATH, absolute (review round 1).
        let program = std::path::Path::new(process.get_program());
        assert!(program.is_absolute(), "{}", program.display());
        assert_eq!(
            program.file_name(),
            std::path::Path::new(&launcher).file_name()
        );
        // `bwrap` first reads the plugin's env from a pipe (`--args <fd>`).
        let given: Vec<_> = process.get_args().collect();
        let wrapped: Vec<_> = wrapped.iter().map(std::ffi::OsStr::new).collect();
        assert!(given.ends_with(&wrapped), "{given:?}");
    }

    /// KT-2355 — under the sandbox the launcher is what starts, so a missing
    /// plugin program is looked up first and still called missing (KT-2333).
    #[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
    #[test]
    fn under_the_sandbox_a_missing_plugin_program_is_still_called_missing() {
        use crate::core::task_worker_sandbox::Mechanism;
        use crate::core::trust_sandbox::LevelConfinement;
        let none = std::collections::HashMap::new();
        // Both mechanisms on every host: the other one's launcher is absent, so
        // the refusal of a missing launcher runs too (a CI runner lacks bwrap).
        for mechanism in [Mechanism::Seatbelt, Mechanism::Bubblewrap] {
            let confined = || Some(LevelConfinement::with(mechanism, Vec::new()));
            for command in [
                "kronn-kt2355-no-such-program",
                "/kronn-kt2355/bin/kronn-kt2355-no-such-program",
                "./kronn-kt2355-no-such-program",
            ] {
                assert!(
                    matches!(
                        mcp_probe_command_under(confined(), command, &[], &none),
                        Err(StdioFailure::ProgramNotFound)
                    ),
                    "{mechanism:?} {command}"
                );
            }
            let sh = mcp_probe_command_under(confined(), "sh", &[], &none);
            if sandbox_launcher(mechanism).is_some() {
                assert!(sh.is_ok(), "{mechanism:?}");
            } else {
                assert!(refused_for_no_launcher(&sh), "{mechanism:?}");
            }
        }
        // Unconfined, the spawn error tells a missing program, as before.
        assert!(mcp_probe_command_under(None, "kronn-kt2355-no-such-program", &[], &none).is_ok());
    }

    fn refused_for_no_launcher(built: &Result<tokio::process::Command, StdioFailure>) -> bool {
        matches!(built, Err(StdioFailure::Other(detail)) if detail.contains("is not on Kronn's own PATH"))
    }

    /// KT-2333 — a program that exists but cannot start is no missing program.
    #[cfg(unix)] // a file without the exec mode bit, which Windows has no notion of
    #[tokio::test]
    async fn a_stdio_program_that_cannot_start_is_not_called_missing() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("not-executable");
        std::fs::write(&plain, "").unwrap();
        let server = McpServer {
            id: "kt2333-plain".into(),
            name: "Plain".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: plain.display().to_string(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        let config = McpConfig {
            id: "cfg-plain".into(),
            server_id: server.id.clone(),
            label: "Plain".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let (check, _) = probe_mcp(&server, &config, &Default::default(), true, true).await;
        assert_ne!(check.code, ProbeDiagnosticCode::CliMissing);
        assert_eq!(check.missing_tool, None);
    }

    #[tokio::test]
    async fn a_remote_mcp_probe_does_not_follow_a_redirect_to_an_internal_address() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(path("/sse"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "http://169.254.169.254/latest/meta-data/"),
            )
            .mount(&server)
            .await;
        let err = probe_mcp_sse_with(
            &format!("{}/sse", server.uri()),
            crate::core::safe_http::SafeHttpPolicy::Configured,
        )
        .await
        .unwrap_err();
        assert!(err.contains("Security"), "{err}");
    }

    fn environment_config(
        id: &str,
        keys: &[&str],
        is_global: bool,
        project_ids: &[&str],
    ) -> McpConfig {
        McpConfig {
            id: id.into(),
            server_id: "server".into(),
            label: id.into(),
            env_keys: keys.iter().map(|key| (*key).into()).collect(),
            env_encrypted: "must-not-be-read".into(),
            args_override: None,
            is_global,
            include_general: false,
            config_hash: id.into(),
            project_ids: project_ids
                .iter()
                .map(|project_id| (*project_id).into())
                .collect(),
            host_sync: HostSyncMode::None,
        }
    }

    /// KT-829 — `dedup_configs` reports how many duplicate rows it removed;
    /// the rescan report's `configs_deleted` count is that value verbatim.
    #[tokio::test]
    async fn dedup_configs_removes_hash_duplicates_and_reports_the_count() {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let server = McpServer {
            id: "dedup-srv".into(),
            name: "Dedup fixture".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        database
            .with_conn(move |conn| db::mcps::upsert_server(conn, &server))
            .await
            .expect("seed server");

        for id in ["dup-a", "dup-b", "dup-c"] {
            let config = McpConfig {
                id: id.into(),
                server_id: "dedup-srv".into(),
                label: format!("Label {id}"),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: false,
                // Same hash on purpose: pass-1 (exact hash duplicate) keeps
                // the first-seen row and marks the rest for removal.
                config_hash: "same-hash".into(),
                project_ids: vec![],
                host_sync: HostSyncMode::None,
                include_general: true,
            };
            database
                .with_conn(move |conn| db::mcps::insert_config(conn, &config))
                .await
                .expect("seed config");
        }

        let deleted = database
            .with_conn(|conn| dedup_configs(conn, "unused-secret"))
            .await
            .expect("dedup")
            .deleted;
        assert_eq!(deleted, 2, "two of the three identical configs must go");

        let remaining = database
            .with_conn(db::mcps::list_configs)
            .await
            .expect("list configs");
        assert_eq!(remaining.len(), 1, "exactly one survivor per hash");
    }

    #[test]
    fn project_environment_names_are_sorted_unique_and_do_not_read_values() {
        let names = project_environment_names_from_configs(&[
            environment_config("project", &["Z_TOKEN", "API_TOKEN"], false, &["project-1"]),
            environment_config("global", &["API_TOKEN", "GLOBAL_TOKEN"], true, &[]),
        ]);

        assert_eq!(names, ["API_TOKEN", "GLOBAL_TOKEN", "Z_TOKEN"]);
    }

    #[test]
    fn probe_response_is_ready_when_every_required_check_passes() {
        let ready = build_probe_response(
            "mcp-fastly",
            vec![
                McpProbeCheck {
                    id: "cli".into(),
                    label: "CLI".into(),
                    ok: true,
                    required: true,
                    detail: "ok".into(),
                    code: ProbeDiagnosticCode::Ok,
                    missing_tool: None,
                },
                McpProbeCheck {
                    id: "api".into(),
                    label: "API".into(),
                    ok: true,
                    required: true,
                    detail: "ok".into(),
                    code: ProbeDiagnosticCode::Ok,
                    missing_tool: None,
                },
                McpProbeCheck {
                    id: "mcp".into(),
                    label: "MCP".into(),
                    ok: false,
                    required: false,
                    detail: "optional capability missing".into(),
                    code: ProbeDiagnosticCode::Other,
                    missing_tool: None,
                },
            ],
        );
        assert!(ready.ready);

        let unavailable = build_probe_response(
            "mcp-fastly",
            vec![McpProbeCheck {
                id: "mcp".into(),
                label: "MCP".into(),
                ok: false,
                required: true,
                detail: "missing".into(),
                code: ProbeDiagnosticCode::Other,
                missing_tool: None,
            }],
        );
        assert!(!unavailable.ready);
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_requires_a_real_initialize_response() {
        let args = vec![
            "-c".into(),
            "IFS= read -r request; printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"serverInfo\":{\"name\":\"fixture\",\"version\":\"1\"}}}'".into(),
        ];
        probe_mcp_stdio("sh", &args, &std::collections::HashMap::new())
            .await
            .expect("valid MCP initialize response");
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_never_surfaces_server_output_or_secrets() {
        let secret = "never-return-this-secret";
        let args = vec![
            "-c".into(),
            format!(
                "IFS= read -r request; printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{{\"message\":\"{secret}\"}}}}'"
            ),
        ];
        let error = probe_mcp_stdio("sh", &args, &std::collections::HashMap::new())
            .await
            .expect_err("server rejected initialize");
        assert!(!error.contains(secret));
        assert_eq!(error, "MCP server rejected the initialize handshake");
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_is_bounded_by_a_timeout() {
        let args = vec!["-c".into(), "sleep 2".into()];
        let error = probe_mcp_stdio_with_timeout(
            "sh",
            &args,
            &std::collections::HashMap::new(),
            Duration::from_millis(25),
        )
        .await
        .expect_err("silent process must time out");
        assert_eq!(error, "MCP initialize handshake timed out");
    }

    #[tokio::test]
    async fn remote_mcp_probes_negotiate_the_real_transports() {
        use wiremock::{
            matchers::{body_partial_json, header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sse"))
            .and(header("accept", "text/event-stream"))
            .respond_with(
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream"),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(body_partial_json(serde_json::json!({
                "method": "initialize",
                "id": 1
            })))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        probe_mcp_sse(&format!("{}/sse", server.uri()))
            .await
            .expect("SSE negotiation");
        probe_mcp_streamable(&format!("{}/mcp", server.uri()))
            .await
            .0
            .expect("Streamable HTTP initialize");
    }

    #[tokio::test]
    async fn remote_mcp_auth_failure_is_not_ready() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let error = probe_mcp_streamable(&server.uri())
            .await
            .0
            .expect_err("401 must fail readiness");
        assert!(error.contains("HTTP 401"));
    }

    async fn api_probe_fixture(
        base_url: &str,
        token: &str,
    ) -> (
        AppState,
        McpServer,
        McpConfig,
        std::collections::HashMap<String, String>,
    ) {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let secret = crate::core::crypto::generate_secret();
        let mut app_config = crate::core::config::default_config();
        app_config.encryption_secret = Some(secret.clone());
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(app_config)),
            database.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let server = McpServer {
            id: "mcp-github".into(),
            name: "GitHub probe fixture".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: Some(ApiSpec {
                base_url: base_url.into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "TOKEN".into(),
                },
                endpoints: vec![ApiEndpoint {
                    path: "/user".into(),
                    method: "GET".into(),
                    description: "Safe authenticated identity".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let env = std::collections::HashMap::from([("TOKEN".into(), token.into())]);
        let config = McpConfig {
            id: format!("cfg-{token}"),
            server_id: server.id.clone(),
            label: "Probe fixture".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted: crate::db::mcps::encrypt_env(&env, &secret).expect("encrypt env"),
            args_override: None,
            is_global: true,
            include_general: false,
            config_hash: format!("hash-{token}"),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let server_for_db = server.clone();
        let config_for_db = config.clone();
        database
            .with_conn(move |connection| {
                crate::db::mcps::upsert_server(connection, &server_for_db)?;
                crate::db::mcps::insert_config(connection, &config_for_db)
            })
            .await
            .expect("seed probe config");
        (state, server, config, env)
    }

    #[tokio::test]
    async fn api_probe_performs_authenticated_safe_get_without_returning_body() {
        use wiremock::{
            matchers::{header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .and(header("authorization", "Bearer good-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "private_account_data": "must stay in memory"
            })))
            .mount(&remote)
            .await;
        let (state, server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        assert!(!check.detail.contains("private_account_data"));
    }

    #[tokio::test]
    async fn api_probe_marks_invalid_auth_as_not_ready_without_leaking_token() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad secret-token"))
            .mount(&remote)
            .await;
        let (state, server, config, env) = api_probe_fixture(&remote.uri(), "secret-token").await;
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(!check.ok);
        assert!(!check.detail.contains("secret-token"));
        assert!(check.detail.contains("credentials"));
    }

    fn notion_like_endpoints() -> Vec<ApiEndpoint> {
        vec![
            ApiEndpoint {
                path: "/search".into(),
                method: "POST".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users/{user_id}".into(),
                method: "GET".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users".into(),
                method: "GET".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users/me".into(),
                method: "get".into(),
                description: String::new(),
            },
        ]
    }

    #[tokio::test]
    async fn api_probe_without_a_testable_endpoint_never_claims_ready() {
        let (state, mut server, config, env) =
            api_probe_fixture("https://example.test", "token").await;
        server.id = "custom-no-probe".into();
        server.api_spec.as_mut().unwrap().endpoints = vec![ApiEndpoint {
            path: "/items/{id}".into(),
            method: "GET".into(),
            description: String::new(),
        }];
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::production(),
        )
        .await;
        assert!(!check.ok);
        assert!(check.detail.contains("No test endpoint"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_registry_plugin_never_guesses_an_endpoint() {
        let (state, mut server, config, env) =
            api_probe_fixture("https://example.test", "token").await;
        server.id = "api-without-declared-probe".into();
        server.api_spec.as_mut().unwrap().endpoints = notion_like_endpoints();
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::production(),
        )
        .await;
        assert!(!check.ok);
        assert!(check.detail.contains("No test endpoint"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_custom_plugin_calls_its_identity_endpoint_with_default_headers() {
        use wiremock::{
            matchers::{header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me"))
            .and(header("authorization", "Bearer good-token"))
            .and(header("Notion-Version", "2025-09-03"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"object": "user"})),
            )
            .mount(&remote)
            .await;
        let (state, mut server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        server.id = "custom-notion-abc".into();
        let spec = server.api_spec.as_mut().unwrap();
        spec.endpoints = notion_like_endpoints();
        spec.default_headers = vec![ApiDefaultHeader {
            name: "Notion-Version".into(),
            value: "2025-09-03".into(),
        }];
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        assert!(check.detail.contains("GET /users/me"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_custom_plugin_honours_the_selected_test_endpoint() {
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": []})),
            )
            .mount(&remote)
            .await;
        let (state, mut server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        server.id = "custom-notion-abc".into();
        let spec = server.api_spec.as_mut().unwrap();
        spec.endpoints = notion_like_endpoints();
        spec.test_endpoint = Some("/users".into());
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        let requests = remote.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), "/users");
    }

    #[test]
    fn test_endpoint_must_be_a_declared_get_without_path_parameters() {
        let mut payload = notion_payload(vec![]);
        payload.endpoints = notion_like_endpoints();
        for (chosen, expected) in [
            ("/users/me", None),
            (" /users ", None),
            ("", None),
            ("/search", Some("must be a GET")),
            ("/users/{user_id}", Some("must be a GET")),
            ("/nope", Some("not one of the declared endpoints")),
        ] {
            payload.test_endpoint = Some(chosen.into());
            match (validate_custom_payload(&payload), expected) {
                (Ok(()), None) => {}
                (Err(error), Some(fragment)) => {
                    assert!(error.contains(fragment), "{chosen}: {error}")
                }
                (result, _) => panic!("{chosen}: unexpected {result:?}"),
            }
        }
    }

    #[test]
    fn test_endpoint_is_trimmed_stored_and_exported() {
        let mut payload = notion_payload(vec![]);
        payload.endpoints = notion_like_endpoints();
        payload.test_endpoint = Some(" /users ".into());
        let server = materialize_custom_server(&payload);
        assert_eq!(
            server.api_spec.as_ref().unwrap().test_endpoint.as_deref(),
            Some("/users")
        );
        let exported = build_custom_plugin_export(&server).unwrap();
        assert_eq!(exported.test_endpoint.as_deref(), Some("/users"));

        payload.test_endpoint = Some("   ".into());
        let blank = materialize_custom_server(&payload);
        assert_eq!(blank.api_spec.unwrap().test_endpoint, None);
    }

    /// KT-829 — `/mcps/test-all` probes every visible config, one result
    /// each, without exceeding `TEST_ALL_CONCURRENCY` at once. Uses a stdio
    /// MCP transport spawning `sleep` (no allowlist, no network, no real
    /// plugin CLI needed) so the wall-clock proof is deterministic on any
    /// machine: `TEST_ALL_CONCURRENCY` batches of ~1s each must add up to at
    /// least two batches — an unbounded fan-out of independent sleeps would
    /// instead finish in ~1s regardless of how many there are.
    #[tokio::test]
    async fn test_all_probes_every_config_with_bounded_concurrency() {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let secret = crate::core::crypto::generate_secret();
        let mut app_config = crate::core::config::default_config();
        app_config.encryption_secret = Some(secret.clone());
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(app_config)),
            database.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );

        const COUNT: usize = TEST_ALL_CONCURRENCY * 2;
        for i in 0..COUNT {
            let server = McpServer {
                id: format!("test-all-slow-{i}"),
                name: format!("Slow probe {i}"),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: "sleep".into(),
                    args: vec!["1".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            };
            let config = McpConfig {
                id: format!("cfg-test-all-{i}"),
                server_id: server.id.clone(),
                label: format!("Config {i}"),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: true,
                include_general: false,
                config_hash: format!("hash-test-all-{i}"),
                project_ids: vec![],
                host_sync: HostSyncMode::None,
            };
            let secret = secret.clone();
            database
                .with_conn(move |conn| {
                    db::mcps::upsert_server(conn, &server)?;
                    db::mcps::insert_config(conn, &config)?;
                    db::mcps::approve_current_launch(conn, &config.id, &secret).map(|_| ())
                })
                .await
                .expect("seed test-all config");
        }

        let started = std::time::Instant::now();
        let response = test_all_configs(State(state)).await.0;
        let elapsed = started.elapsed();

        assert!(response.success, "{:?}", response.error);
        let results = response.data.expect("results").results;
        assert_eq!(
            results.len(),
            COUNT,
            "every visible config must get exactly one result"
        );
        for result in &results {
            assert_eq!(result.probe.checks.len(), 1, "one check — the mcp access");
        }

        assert!(
            elapsed >= std::time::Duration::from_millis(1_800),
            "expected at least two ~1s batches under a concurrency bound of {TEST_ALL_CONCURRENCY}, took {elapsed:?}"
        );
    }

    #[test]
    fn api_probe_preserves_actionable_azure_cli_diagnostic_but_not_remote_body() {
        let azure = "Azure CLI `az` could not resolve a Microsoft Graph credential (exit 1). Run `az login` on the host; Conditional Access may require SSO/broker";
        assert_eq!(
            api_probe_failure_detail(azure, ProbeDiagnosticCode::Network),
            azure
        );
        assert_eq!(
            api_probe_failure_detail(
                "HTTP 500 — upstream body with private details",
                ProbeDiagnosticCode::Other
            ),
            "The safe authentication request failed; check credentials and plugin scope"
        );
    }

    // ── KT-829: stable diagnostic classification, one case each ─────────

    #[test]
    fn classify_probe_failure_distinguishes_401_403_404() {
        assert_eq!(
            classify_probe_failure("HTTP 401 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::Unauthorized
        );
        assert_eq!(
            classify_probe_failure("HTTP 403 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::Forbidden
        );
        assert_eq!(
            classify_probe_failure("HTTP 404 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::NotFound
        );
        assert_eq!(
            classify_probe_failure("Remote MCP initialize was rejected (HTTP 401)"),
            ProbeDiagnosticCode::Unauthorized
        );
    }

    #[test]
    fn classify_probe_failure_recognizes_invalid_header() {
        for detail in [
            "Invalid value resolved for auth header `Authorization`",
            "Invalid auth header name `x api key`",
            "Invalid value for request header `X-Extra`",
            "Invalid request header name `bad name`",
        ] {
            assert_eq!(
                classify_probe_failure(detail),
                ProbeDiagnosticCode::InvalidHeader,
                "{detail}"
            );
        }
    }

    #[test]
    fn classify_probe_failure_recognizes_unexpected_cli_output() {
        assert_eq!(
            classify_probe_failure("CLI token unavailable: credential CLI was not resolved"),
            ProbeDiagnosticCode::UnexpectedOutput
        );
        assert_eq!(
            classify_probe_failure("Credential CLI `fastly` returned non-UTF-8 output"),
            ProbeDiagnosticCode::UnexpectedOutput
        );
    }

    #[test]
    fn classify_probe_failure_recognizes_network_and_missing_binary() {
        assert_eq!(
            classify_probe_failure("HTTP request failed after 2 retries: connection reset"),
            ProbeDiagnosticCode::Network
        );
        assert_eq!(
            classify_probe_failure("Could not connect to the remote MCP endpoint"),
            ProbeDiagnosticCode::Network
        );
        assert_eq!(
            classify_probe_failure("MCP initialize handshake timed out"),
            ProbeDiagnosticCode::Network
        );
        // KT-2333: a missing program is the spawn error's kind, not a text.
        assert_eq!(
            classify_probe_failure("`glab` is unavailable"),
            ProbeDiagnosticCode::Other
        );
    }

    #[test]
    fn classify_probe_failure_falls_back_to_other() {
        assert_eq!(
            classify_probe_failure("MCP server rejected the initialize handshake"),
            ProbeDiagnosticCode::Other
        );
        assert_eq!(
            classify_probe_failure("HTTP 500 on GET https://example.test — internal error"),
            ProbeDiagnosticCode::Other
        );
    }

    #[test]
    fn probe_without_any_executable_interface_is_not_ready() {
        let response = build_probe_response("invalid-empty-plugin", vec![]);
        assert!(!response.ready);
        assert!(response.checks.is_empty());
    }

    #[test]
    fn custom_plugins_cannot_declare_cli_token_commands() {
        let auth = ApiAuthKind::CliToken {
            command: "arbitrary-command".into(),
            args: vec!["--dangerous".into()],
            inject: TokenInjection::BearerHeader,
            fallback_env_key: Some("ARBITRARY_TOKEN".into()),
        };
        let error = validate_custom_auth(&auth).unwrap_err();
        assert!(error.contains("trusted built-in"));
    }

    fn stdio(cmd: &str, args: &[&str]) -> McpTransport {
        McpTransport::Stdio {
            command: cmd.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn make_def(id: &str, cmd: &str, args: &[&str], alt: &[&str]) -> McpDefinition {
        McpDefinition {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            transport: stdio(cmd, args),
            env_keys: vec![],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: String::new(),
            official: false,
            alt_packages: alt.iter().map(|s| s.to_string()).collect(),
            default_context: None,
            api_spec: None,
        }
    }

    #[test]
    fn match_registry_exact_command_and_package() {
        let reg = vec![make_def(
            "mcp-github",
            "npx",
            &["-y", "@modelcontextprotocol/server-github"],
            &[],
        )];
        let launch = stdio("npx", &["-y", "@modelcontextprotocol/server-github"]);
        assert_eq!(
            match_registry_by_transport(&launch, &reg).unwrap().id,
            "mcp-github"
        );
        assert_eq!(
            match_registry_by_transport(&stdio("uvx", &["mcp-server-docker"]), &reg).map(|d| &d.id),
            None
        );
    }

    /// KT-2333 — a project's launch reaches the catalogue only when it is the
    /// catalogue's own: a version tag, extra args (a connection string, a root)
    /// or another runtime keep their own server instead of being rewritten.
    #[test]
    fn a_detected_launch_joins_the_catalogue_only_when_identical() {
        let reg = vec![
            make_def(
                "mcp-github",
                "npx",
                &["-y", "@modelcontextprotocol/server-github"],
                &[],
            ),
            make_def("mcp-fastly", "fastly-mcp", &[], &["fastly-mcp-server"]),
            make_def(
                "mcp-postgres",
                "npx",
                &["-y", "@modelcontextprotocol/server-postgres"],
                &[],
            ),
        ];
        for launch in [
            stdio("npx", &["-y", "@modelcontextprotocol/server-github@latest"]),
            stdio("npx", &["-y", "fastly-mcp-server@1.0.4"]),
            stdio(
                "npx",
                &[
                    "-y",
                    "@modelcontextprotocol/server-postgres",
                    "postgres://a",
                ],
            ),
        ] {
            assert!(
                match_registry_by_transport(&launch, &reg).is_none(),
                "{launch:?}"
            );
        }
    }

    // ── Custom API plugin slugifier + materializer ───────────────────────

    #[test]
    fn slug_env_key_handles_common_cases() {
        assert_eq!(slug_env_key("Bearer Token"), "BEARER_TOKEN");
        assert_eq!(slug_env_key("Org ID"), "ORG_ID");
        assert_eq!(slug_env_key("x-api-key"), "X_API_KEY");
        assert_eq!(slug_env_key("My__Custom Field 2"), "MY_CUSTOM_FIELD_2");
        // Leading non-alphanumeric: trimmed
        assert_eq!(slug_env_key("  trim me  "), "TRIM_ME");
        // Empty / pure-punctuation: fallback
        assert_eq!(slug_env_key(""), "FIELD");
        assert_eq!(slug_env_key("---"), "FIELD");
    }

    #[test]
    fn materialize_custom_server_builds_unique_id_and_api_spec() {
        let payload = CustomApiPayload {
            name: "Salesforce Sales API".into(),
            base_url: "https://my-org.salesforce.com".into(),
            description: "Sales org REST API".into(),
            docs_url: Some("https://developer.salesforce.com".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "Bearer Token".into(),
                    value: "secret".into(),
                },
                CustomApiField {
                    label: "Org ID".into(),
                    value: "00D5g".into(),
                },
            ],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };

        let server = materialize_custom_server(&payload);
        // id starts with "custom-{slug}-" and ends with a hex suffix
        assert!(server.id.starts_with("custom-salesforce-sales-api-"));
        assert_eq!(server.name, "Salesforce Sales API");
        assert_eq!(server.description, "Sales org REST API");
        assert_eq!(server.source, McpSource::Manual);
        assert!(matches!(server.transport, McpTransport::ApiOnly));

        let spec = server.api_spec.expect("api_spec set");
        assert_eq!(spec.base_url, "https://my-org.salesforce.com");
        assert!(matches!(spec.auth, ApiAuthKind::None));
        assert_eq!(
            spec.docs_url.as_deref(),
            Some("https://developer.salesforce.com")
        );
        assert!(spec.endpoints.is_empty());
        // Empty-label fields are filtered, two real fields → two config keys.
        assert_eq!(spec.config_keys.len(), 2);
        assert_eq!(spec.config_keys[0].env_key, "BEARER_TOKEN");
        assert_eq!(spec.config_keys[0].label, "Bearer Token");
        assert_eq!(spec.config_keys[1].env_key, "ORG_ID");
    }

    fn notion_payload(headers: Vec<(&str, &str)>) -> CustomApiPayload {
        CustomApiPayload {
            name: "Notion".into(),
            base_url: "https://api.notion.com/v1".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::Bearer {
                env_key: "BEARER_TOKEN".into(),
            },
            fields: vec![
                CustomApiField {
                    label: "Bearer Token".into(),
                    value: String::new(),
                },
                CustomApiField {
                    label: "Notion-Version".into(),
                    value: String::new(),
                },
            ],
            endpoints: vec![],
            default_headers: headers
                .into_iter()
                .map(|(name, value)| ApiDefaultHeader {
                    name: name.into(),
                    value: value.into(),
                })
                .collect(),
            test_endpoint: None,
        }
    }

    #[test]
    fn materialize_custom_server_keeps_trimmed_default_headers() {
        let payload = notion_payload(vec![
            (" Notion-Version ", " ${ENV.NOTION_VERSION} "),
            ("", ""),
            ("Accept", "application/json"),
        ]);
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(
            spec.default_headers,
            vec![
                ApiDefaultHeader {
                    name: "Notion-Version".into(),
                    value: "${ENV.NOTION_VERSION}".into(),
                },
                ApiDefaultHeader {
                    name: "Accept".into(),
                    value: "application/json".into(),
                },
            ]
        );
    }

    #[test]
    fn default_headers_accept_literals_and_declared_field_references() {
        let payload = notion_payload(vec![
            ("Notion-Version", "${ENV.NOTION_VERSION}"),
            ("X-Static", "2025-09-03"),
            ("X-Api-Key", "${env.bearer_token}"),
            ("", ""),
        ]);
        assert_eq!(validate_custom_payload(&payload), Ok(()));
    }

    #[test]
    fn default_headers_reject_invalid_declarations() {
        let cases: Vec<(Vec<(&str, &str)>, &str)> = vec![
            (
                vec![("Authorization", "${ENV.BEARER_TOKEN}")],
                "managed by Kronn",
            ),
            (vec![("host", "evil.example")], "managed by Kronn"),
            (vec![("Bad Name", "x")], "not a valid HTTP header name"),
            (vec![("", "orphan")], "has no name"),
            (vec![("Notion-Version", "")], "has no value"),
            (
                vec![("Notion-Version", "a"), ("notion-version", "b")],
                "declared twice",
            ),
            (
                vec![("X-Org", "${ENV.ORG_ID}")],
                "no field declares `ORG_ID`",
            ),
            (vec![("X-Org", "${ENV.ORG_ID")], "unclosed"),
            (vec![("X-Api-Key", "sk-literal")], "looks like a credential"),
            (vec![("X-Trace", "a\r\nInjected: 1")], "not allowed"),
        ];
        for (headers, expected) in cases {
            let error = validate_custom_payload(&notion_payload(headers.clone())).unwrap_err();
            assert!(
                error.contains(expected),
                "{headers:?}: expected `{expected}` in `{error}`"
            );
        }
    }

    #[test]
    fn default_headers_reject_the_header_used_by_the_auth_scheme() {
        let mut payload = notion_payload(vec![("x-api-key", "${ENV.BEARER_TOKEN}")]);
        payload.auth = ApiAuthKind::ApiKeyHeader {
            header_name: "X-API-Key".into(),
            env_key: "BEARER_TOKEN".into(),
        };
        let error = validate_custom_payload(&payload).unwrap_err();
        assert!(
            error.contains("already sent by the authentication"),
            "{error}"
        );
    }

    #[test]
    fn default_headers_are_capped() {
        let names: Vec<String> = (0..=MAX_DEFAULT_HEADERS)
            .map(|i| format!("X-H{i}"))
            .collect();
        let payload = notion_payload(names.iter().map(|n| (n.as_str(), "v")).collect());
        let error = validate_custom_payload(&payload).unwrap_err();
        assert!(error.contains("At most"), "{error}");
    }

    #[test]
    fn custom_plugin_export_round_trips_default_headers() {
        let payload = notion_payload(vec![("Notion-Version", "${ENV.NOTION_VERSION}")]);
        let server = materialize_custom_server(&payload);
        let exported = build_custom_plugin_export(&server).unwrap();
        assert_eq!(exported.default_headers, payload.default_headers);
        let reimported = sanitize_imported_payload(exported).unwrap();
        assert_eq!(reimported.default_headers.len(), 1);
    }

    #[test]
    fn imported_payload_with_invalid_default_header_is_rejected() {
        let payload = notion_payload(vec![("Authorization", "Bearer leaked")]);
        assert!(sanitize_imported_payload(payload).is_err());
    }

    #[test]
    fn materialize_custom_server_filters_blank_fields() {
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "Real".into(),
                    value: "v".into(),
                },
                CustomApiField {
                    label: "   ".into(),
                    value: "ignored".into(),
                },
                CustomApiField {
                    label: "".into(),
                    value: "".into(),
                },
            ],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };
        let server = materialize_custom_server(&payload);
        let spec = server.api_spec.unwrap();
        assert_eq!(spec.config_keys.len(), 1);
        assert_eq!(spec.config_keys[0].env_key, "REAL");
        assert!(spec.docs_url.is_none());
    }

    #[test]
    fn materialize_custom_server_normalizes_blank_docs_url() {
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: Some("   ".into()),
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert!(
            spec.docs_url.is_none(),
            "blank docs_url should be None, got {:?}",
            spec.docs_url
        );
    }

    // ─── 0.8.6 — endpoints declared at creation time ───────────────────
    //
    // The user creates a Custom API plugin AND provides endpoints (often
    // via `CustomApiAiHelper` which fetches the docs and emits them in the
    // KRONN:APPLY block). Without endpoints declared, the executor's
    // allowlist refuses every agent-driven ApiCall — so this is the
    // forward-fix that unblocks `api_call` MCP tool usage on custom
    // plugins. Cf. [[project_endpoints_autodiscovery_0_8_6]].

    #[test]
    fn materialize_custom_server_persists_declared_endpoints() {
        let payload = CustomApiPayload {
            name: "Didomi".into(),
            base_url: "https://api.didomi.io/v1".into(),
            description: "Consent management".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "API Key".into(),
                    value: "k".into(),
                },
                CustomApiField {
                    label: "API Secret".into(),
                    value: "s".into(),
                },
            ],
            endpoints: vec![
                ApiEndpoint {
                    path: "/sessions".into(),
                    method: "POST".into(),
                    description: "Exchange api-key for bearer token".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices".into(),
                    method: "GET".into(),
                    description: "List consent notices".into(),
                },
                ApiEndpoint {
                    path: "/consents/events".into(),
                    method: "GET".into(),
                    description: "List consent events for a user".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let server = materialize_custom_server(&payload);
        let spec = server.api_spec.expect("api_spec set");
        assert_eq!(spec.endpoints.len(), 3);
        assert_eq!(spec.endpoints[0].path, "/sessions");
        assert_eq!(spec.endpoints[0].method, "POST");
        assert_eq!(
            spec.endpoints[0].description,
            "Exchange api-key for bearer token"
        );
        assert_eq!(spec.endpoints[1].path, "/widgets/notices");
        assert_eq!(spec.endpoints[1].method, "GET");
        assert_eq!(spec.endpoints[2].path, "/consents/events");
    }

    #[test]
    fn materialize_custom_server_drops_blank_path_endpoints() {
        // The form's "Add row" button can leave a trailing empty row on
        // submit. Dropping silently keeps the spec clean and doesn't
        // confuse the agent (an empty path would crash the executor's
        // allowlist match anyway).
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![
                ApiEndpoint {
                    path: "/real".into(),
                    method: "GET".into(),
                    description: "ok".into(),
                },
                ApiEndpoint {
                    path: "   ".into(),
                    method: "GET".into(),
                    description: "blank".into(),
                },
                ApiEndpoint {
                    path: "".into(),
                    method: "POST".into(),
                    description: "also blank".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(spec.endpoints.len(), 1, "blank-path rows must be dropped");
        assert_eq!(spec.endpoints[0].path, "/real");
    }

    #[test]
    fn materialize_custom_server_normalizes_method_case_and_blank() {
        // Defensive normalization: agents emit lowercase methods,
        // hand-edits emit upper, blank-method-but-path-set should
        // default to GET (most common). Keep behaviour predictable so
        // the allowlist match in `api_call_executor` is case-stable.
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![
                ApiEndpoint {
                    path: "/a".into(),
                    method: "post".into(),
                    description: "".into(),
                },
                ApiEndpoint {
                    path: "/b".into(),
                    method: "  ".into(),
                    description: "blank → GET".into(),
                },
                ApiEndpoint {
                    path: "/c".into(),
                    method: "DELETE".into(),
                    description: "".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(
            spec.endpoints[0].method, "POST",
            "lowercase normalised to upper"
        );
        assert_eq!(spec.endpoints[1].method, "GET", "blank defaults to GET");
        assert_eq!(spec.endpoints[2].method, "DELETE", "upper preserved");
    }

    // ─── 0.8.6 — Custom API plugin spec edit (PUT) ──────────────────────
    //
    // The actual HTTP handler `update_custom_spec` runs through the full
    // `with_conn` async path, which is awkward to unit-test without a
    // real `AppState`. The handler's invariants we DO want pinned in
    // unit tests are:
    //   1. `materialize_custom_server` builds a fresh server with a
    //      fresh id every call — so when we update, we must force the
    //      old id back onto the result. This test exercises that
    //      stitching directly.
    //   2. `source` + `transport` must be re-imposed from the prev row
    //      so the edit path can't sneak Manual → Registry transitions.

    /// Round 14 (R14-2) — an agent reads a default header as written only
    /// when it names values the spec's fields declare, after nothing but a
    /// scheme word, a `:` or whitespace between two; a word, an undeclared
    /// or token-shaped key, a parameter, or any other character may be a
    /// credential typed in the spec (round 15, R15-7); a signing scheme only
    /// as a word of the list (round 16, F2).
    #[test]
    fn a_default_header_reads_as_written_only_when_it_names_declared_values() {
        let cases = [
            ("MySuperSecretAlphabeticToken ${ENV.TENANT}", "***"),
            ("${ENV.sk-live-r13secret0123}", "***"),
            ("${ENV.UNDECLARED}", "***"),
            ("Basic ${ENV.U}:${ENV.P}", "Basic ${ENV.U}:${ENV.P}"),
            ("Bearer ${ENV.T}, realm=prod", "***"),
            ("Basic ${ENV.T}:${ENV.T}", "Basic ${ENV.T}:${ENV.T}"),
            ("Bearer ${env.T}", "Bearer ${env.T}"),
            ("${ENV.TENANT}", "${ENV.TENANT}"),
            ("r13literal0123", "***"),
            ("Bearer !@#${ENV.T}", "***"),
            ("bea${ENV.T}rer", "***"),
            ("${ENV.A} ${ENV.B}", "${ENV.A} ${ENV.B}"),
            ("${ENV.T}!", "***"),
            ("Digest ${ENV.T}", "Digest ${ENV.T}"),
            ("hmac-sk_live_r16secret0123 ${ENV.T}", "***"),
            ("aws4-hmac-r16secretkey0123 ${ENV.T}", "***"),
            ("HMAC-SHA256 ${ENV.T}", "HMAC-SHA256 ${ENV.T}"),
        ];
        let mut server = McpServer {
            id: "custom-headers".into(),
            name: "Headers".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: ApiAuthKind::None,
                endpoints: vec![],
                docs_url: None,
                config_keys: ["TENANT", "U", "P", "T", "A", "B"]
                    .into_iter()
                    .map(|key| ApiConfigKey {
                        public: false,
                        env_key: key.into(),
                        label: key.into(),
                        placeholder: String::new(),
                        description: String::new(),
                    })
                    .collect(),
                default_headers: cases
                    .iter()
                    .map(|(value, _)| ApiDefaultHeader {
                        name: "X-Header".into(),
                        value: (*value).into(),
                    })
                    .collect(),
                test_endpoint: None,
            }),
        };
        mask_default_headers(&mut server);
        let read: Vec<String> = server
            .api_spec
            .unwrap()
            .default_headers
            .into_iter()
            .map(|header| header.value)
            .collect();
        let expected: Vec<&str> = cases.iter().map(|(_, read)| *read).collect();
        assert_eq!(read, expected);
    }

    #[test]
    fn update_custom_spec_stitches_old_id_onto_freshly_materialized_server() {
        // Simulate what the handler does post-`materialize_custom_server`.
        // The materialize call generates a new `custom-{slug}-{nano}`
        // suffix, but the edit MUST keep the original id frozen.
        let new_payload = CustomApiPayload {
            name: "Didomi Renamed".into(),
            base_url: "https://api.didomi.io/v2".into(),
            description: "Updated description".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![CustomApiField {
                label: "API Key".into(),
                value: "".into(),
            }],
            endpoints: vec![ApiEndpoint {
                path: "/widgets/notices".into(),
                method: "GET".into(),
                description: "List".into(),
            }],
            default_headers: vec![],
            test_endpoint: None,
        };
        let old_id = "custom-didomi-27c67bd7".to_string();
        let old_source = McpSource::Manual;

        let mut updated = materialize_custom_server(&new_payload);
        assert!(
            updated.id.starts_with("custom-didomi-renamed-"),
            "materialize alone generates a NEW id (different slug + nano)"
        );

        // Apply the handler's stitching.
        updated.id = old_id.clone();
        updated.source = old_source.clone();

        assert_eq!(
            updated.id, "custom-didomi-27c67bd7",
            "edit MUST preserve the original id to keep refs valid"
        );
        assert_eq!(updated.name, "Didomi Renamed", "name field is mutable");
        assert!(matches!(updated.source, McpSource::Manual));
        let spec = updated.api_spec.expect("api_spec set");
        assert_eq!(spec.base_url, "https://api.didomi.io/v2");
        assert_eq!(spec.endpoints.len(), 1);
        assert_eq!(spec.endpoints[0].path, "/widgets/notices");
        assert_eq!(spec.config_keys.len(), 1);
        assert_eq!(spec.config_keys[0].env_key, "API_KEY");
    }

    #[test]
    fn update_custom_spec_preserves_endpoints_added_via_ai_helper() {
        // Real-world flow: user creates Didomi plugin with empty
        // endpoints, runs the AI helper post-creation, the helper
        // proposes 8 endpoints, user accepts. The PUT must persist all
        // 8 into the ApiSpec so `mcp_list`'s hint flips
        // `NEEDS_RESEARCH → READY`.
        let payload = CustomApiPayload {
            name: "Didomi".into(),
            base_url: "https://api.didomi.io/v1".into(),
            description: "".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "API Key".into(),
                    value: "".into(),
                },
                CustomApiField {
                    label: "API Secret".into(),
                    value: "".into(),
                },
            ],
            endpoints: vec![
                ApiEndpoint {
                    path: "/sessions".into(),
                    method: "POST".into(),
                    description: "Auth".into(),
                },
                ApiEndpoint {
                    path: "/organizations".into(),
                    method: "GET".into(),
                    description: "Orgs".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices".into(),
                    method: "GET".into(),
                    description: "Notices".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices/configs".into(),
                    method: "GET".into(),
                    description: "Notice configs".into(),
                },
                ApiEndpoint {
                    path: "/vendors".into(),
                    method: "GET".into(),
                    description: "Vendors".into(),
                },
                ApiEndpoint {
                    path: "/cookies".into(),
                    method: "GET".into(),
                    description: "Cookies".into(),
                },
                ApiEndpoint {
                    path: "/consents/users".into(),
                    method: "GET".into(),
                    description: "User lookup".into(),
                },
                ApiEndpoint {
                    path: "/consents/events".into(),
                    method: "GET".into(),
                    description: "Consent events".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let mut updated = materialize_custom_server(&payload);
        updated.id = "custom-didomi-27c67bd7".into(); // stitched from prev
        let spec = updated.api_spec.expect("api_spec set");
        assert_eq!(
            spec.endpoints.len(),
            8,
            "the 8 endpoints proposed by the AI helper must round-trip"
        );
        assert_eq!(spec.endpoints[0].path, "/sessions");
        assert_eq!(spec.endpoints[0].method, "POST");
        assert_eq!(spec.endpoints[7].path, "/consents/events");
    }

    #[test]
    fn custom_api_payload_deserialises_without_endpoints_field_for_backcompat() {
        // Crucially: the frontend running BEFORE the 0.8.6 deploy still
        // POSTs payloads without `endpoints`. The serde default MUST
        // accept those silently so we don't 422 mid-deploy.
        let json = r#"{
            "name": "Legacy",
            "base_url": "http://legacy",
            "description": "",
            "docs_url": null,
            "fields": []
        }"#;
        let payload: CustomApiPayload =
            serde_json::from_str(json).expect("backward-compat payload must deserialise");
        assert!(payload.endpoints.is_empty());
    }

    #[test]
    fn name_slug_lowercase_alphanumeric_only() {
        assert_eq!(name_slug("Salesforce Sales API"), "salesforce-sales-api");
        assert_eq!(name_slug("3rd-party CRM!!"), "3rd-party-crm");
        assert_eq!(name_slug(""), "api");
    }

    // ── 0.8.6 (#60) orphan env diff ─────────────────────────────────

    fn mk_prev_server(server_id: &str, env_keys: &[&str]) -> McpServer {
        McpServer {
            id: server_id.into(),
            name: "Prev".into(),
            description: "".into(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com".into(),
                auth: ApiAuthKind::None,
                docs_url: None,
                endpoints: vec![],
                config_keys: env_keys
                    .iter()
                    .map(|k| ApiConfigKey {
                        public: false,
                        env_key: k.to_string(),
                        label: k.to_string(),
                        placeholder: String::new(),
                        description: String::new(),
                    })
                    .collect(),
                default_headers: vec![],
                test_endpoint: None,
            }),
        }
    }

    fn mk_payload(labels: &[&str]) -> CustomApiPayload {
        CustomApiPayload {
            name: "MyAPI".into(),
            base_url: "https://api.example.com".into(),
            description: "".into(),
            docs_url: None,
            fields: labels
                .iter()
                .map(|l| CustomApiField {
                    label: l.to_string(),
                    value: String::new(),
                })
                .collect(),
            endpoints: vec![],
            auth: ApiAuthKind::None,
            default_headers: vec![],
            test_endpoint: None,
        }
    }

    fn mk_cfg_display(id: &str, server_id: &str, env_keys: &[&str]) -> McpConfigDisplay {
        McpConfigDisplay {
            pinned: false,
            id: id.into(),
            server_id: server_id.into(),
            server_name: "Prev".into(),
            label: id.into(),
            env_keys: env_keys.iter().map(|s| s.to_string()).collect(),
            env_masked: vec![],
            args_override: None,
            is_global: false,
            include_general: false,
            project_ids: vec![],
            project_names: vec![],
            secrets_broken: false,
            host_sync: HostSyncMode::None,
            preferred_interface: PluginInterface::Mcp,
            registry_drift: None,
            interfaces: vec![PluginInterface::Mcp],
            effective_kind: PluginKind::Mcp,
            effective_preferred_interface: PluginInterface::Mcp,
            credential_source: CredentialSource::Stored,
            merged_into_existing: None,
            last_probes: vec![],
            auth_failure: None,
            token_probe: false,
            token_check: None,
            launch_review: None,
            env_invalid: None,
            credential_keys: None,
        }
    }

    #[test]
    fn orphan_diff_returns_empty_when_no_rename() {
        // Same labels (different cases that slugify to the same key)
        // → no orphan.
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["API_KEY"]);
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn orphan_diff_flags_renamed_field_still_in_env() {
        // Field renamed from "API_KEY" → "TOKEN" : old key still in env.
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["TOKEN"]);
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert_eq!(orphans, vec!["API_KEY".to_string()]);
    }

    #[test]
    fn orphan_diff_flags_multiple_removed_keys_sorted_alpha() {
        let prev = mk_prev_server("custom-x-abc", &["BETA_KEY", "ALPHA_KEY", "GAMMA_KEY"]);
        let payload = mk_payload(&["NEW_NAME"]);
        let configs = vec![mk_cfg_display(
            "cfg-1",
            "custom-x-abc",
            &["BETA_KEY", "ALPHA_KEY", "GAMMA_KEY"],
        )];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        // Sorted alpha (BTreeSet ordering).
        assert_eq!(
            orphans,
            vec![
                "ALPHA_KEY".to_string(),
                "BETA_KEY".to_string(),
                "GAMMA_KEY".to_string(),
            ]
        );
    }

    #[test]
    fn orphan_diff_ignores_configs_of_other_servers() {
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["RENAMED"]);
        // Two configs: one for our server, one for a different server.
        // The other-server config has the same orphan key name — must
        // be ignored (not our problem).
        let configs = vec![mk_cfg_display("cfg-other", "custom-y-other", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn orphan_diff_skips_removed_keys_absent_from_all_configs() {
        // Field removed at spec level but never had a stored value in
        // env → no orphan to report.
        let prev = mk_prev_server("custom-x-abc", &["UNUSED_KEY"]);
        let payload = mk_payload(&["NEW_NAME"]);
        // Config exists for our server but env_keys is empty (user
        // never filled in the field).
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &[])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn export_strips_field_values_even_when_payload_carries_them() {
        // Build a server with a spec that already has fields. The export
        // helper MUST emit fields with empty `value` regardless of any
        // stored env state — credentials never travel inside the file.
        let server = mk_prev_server("custom-test-aaa11111", &["API_KEY"]);
        let exported = build_custom_plugin_export(&server).expect("custom plugin must export");
        assert_eq!(exported.fields.len(), 1);
        assert_eq!(exported.fields[0].label, "API_KEY");
        assert_eq!(
            exported.fields[0].value, "",
            "value MUST be empty in export"
        );
    }

    #[test]
    fn export_returns_none_for_server_without_api_spec() {
        let mut server = mk_prev_server("custom-no-spec-bbb22222", &[]);
        server.api_spec = None;
        assert!(build_custom_plugin_export(&server).is_none());
    }

    #[test]
    fn sanitize_strips_values_defensively_on_import() {
        // Imported file carries values (someone hand-crafted it) →
        // sanitize_imported_payload MUST wipe.
        let payload = mk_payload(&["API_KEY", "WEBHOOK_SECRET"]);
        let mut tainted = payload.clone();
        for f in &mut tainted.fields {
            f.value = "sk-leaked-credential-123".to_string();
        }
        let sanitized = sanitize_imported_payload(tainted).unwrap();
        assert!(
            sanitized.fields.iter().all(|f| f.value.is_empty()),
            "sanitize must strip all values",
        );
    }

    #[test]
    fn sanitize_rejects_empty_name() {
        let mut payload = mk_payload(&[]);
        payload.name = "  ".into();
        let err = sanitize_imported_payload(payload).unwrap_err();
        assert!(err.contains("name"));
    }

    #[test]
    fn sanitize_rejects_empty_base_url() {
        let mut payload = mk_payload(&[]);
        payload.base_url = "".into();
        let err = sanitize_imported_payload(payload).unwrap_err();
        assert!(err.contains("base_url"));
    }

    #[test]
    fn sanitize_filename_strips_dangerous_chars() {
        assert_eq!(sanitize_filename("My API / v2.1"), "My-API-v2-1");
        assert_eq!(sanitize_filename("../../etc/passwd"), "etc-passwd");
        assert_eq!(sanitize_filename(""), "plugin");
        assert_eq!(sanitize_filename("simple-name_42"), "simple-name_42");
    }

    #[test]
    fn orphan_diff_dedup_across_multiple_configs() {
        // Same orphan key across 2 configs of the same server → return
        // once (deduplicated by the BTreeSet).
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["RENAMED"]);
        let configs = vec![
            mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"]),
            mk_cfg_display("cfg-2", "custom-x-abc", &["API_KEY"]),
        ];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert_eq!(orphans, vec!["API_KEY".to_string()]);
    }

    fn declare_db(dir: &std::path::Path, token: &str) {
        let entry = serde_json::json!({ "mcpServers": { "db": {
            "command": SHELL, "args": ["db-kt2333-mcp"], "env": { "TOKEN": token }
        } } });
        std::fs::write(dir.join(".mcp.json"), entry.to_string()).unwrap();
    }

    fn read_mcp(dir: &std::path::Path) -> String {
        std::fs::read_to_string(dir.join(".mcp.json")).unwrap_or_default()
    }

    /// The sidecar as a Kronn older than its digests wrote it.
    fn strip_digests(dir: &std::path::Path) {
        let file = dir.join(".kronn/mcp-managed.json");
        let mut sidecar: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let digests = sidecar.as_object_mut().unwrap().remove("digests");
        assert!(digests.is_some(), "{sidecar}");
        std::fs::write(&file, sidecar.to_string()).unwrap();
    }

    /// Two projects declaring `db` with tokens A and B; P2's then edited to A.
    async fn rotate_to_a_namesakes_value(legacy_sidecar: bool) {
        let state = kt2333_state();
        let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        declare_db(d1.path(), "A-kt2333");
        declare_db(d2.path(), "B-kt2333");
        let paths = (
            d1.path().display().to_string(),
            d2.path().display().to_string(),
        );
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p1", paths.0.as_str()), ("p2", paths.1.as_str())])
            })
            .await
            .unwrap();
        rescan(&state).await;
        assert!(read_mcp(d2.path()).contains("B-kt2333"));
        if legacy_sidecar {
            strip_digests(d1.path());
            strip_digests(d2.path());
        }
        declare_db(d2.path(), "A-kt2333");
        for round in 0..2 {
            rescan(&state).await;
            let written = read_mcp(d2.path());
            assert!(written.contains("A-kt2333"), "round {round}: {written}");
            assert!(!written.contains("B-kt2333"), "round {round}: {written}");
        }
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        state
            .db
            .with_conn(move |conn| {
                mcp_scanner::sync_all_projects(conn, &secret);
                Ok(())
            })
            .await
            .unwrap();
        assert!(read_mcp(d2.path()).contains("A-kt2333"));
    }

    /// KT-2333 — P2 edits its `db` to the token P1's `db` holds: the file
    /// keeps the edit through rescans and syncs.
    #[tokio::test]
    async fn a_rotation_to_a_namesakes_value_stays_rotated() {
        rotate_to_a_namesakes_value(false).await;
    }

    /// KT-2333 — the same through a sidecar older than its digests: only a
    /// config reaching the project vouches for an entry.
    #[tokio::test]
    async fn a_names_only_sidecar_keeps_a_rotation_to_a_namesakes_value() {
        rotate_to_a_namesakes_value(true).await;
    }

    /// KT-2333 — a token rotated in Kronn while a workflow run defers every
    /// sync: a rescan meanwhile reads Kronn's own entry as such, and the end
    /// of the run writes the new token.
    #[tokio::test]
    async fn a_rotation_made_in_kronn_during_a_run_is_written_after_it() {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        declare_db(dir.path(), "T1-kt2333");
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-run", path.as_str())]))
            .await
            .unwrap();
        let first = rescan(&state).await;
        assert_eq!(first.overview.configs.len(), 1);
        let id = first.overview.configs[0].id.clone();
        state
            .db
            .with_conn(|conn| {
                conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
                conn.execute(
                    "INSERT INTO workflow_runs (id, workflow_id, status, started_at) \
                     VALUES ('run-kt2333', 'wf-kt2333', 'Running', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
                Ok(())
            })
            .await
            .unwrap();
        let rotate: UpdateMcpConfigRequest =
            serde_json::from_value(serde_json::json!({ "env": { "TOKEN": "T2-kt2333" } })).unwrap();
        let updated = update_config(
            State(state.clone()),
            Path(id.clone()),
            None,
            proven().await,
            Json(rotate),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven save asks nothing"))
        .0;
        assert!(updated.success, "{:?}", updated.error);
        assert!(read_mcp(dir.path()).contains("T1-kt2333"), "sync deferred");
        let during = rescan(&state).await;
        assert_eq!(during.configs_created, 0, "{:?}", during.overview.configs);
        state
            .db
            .with_conn(move |conn| {
                conn.execute("DELETE FROM workflow_runs WHERE id = 'run-kt2333'", [])?;
                mcp_scanner::sync_all_projects(conn, &secret);
                Ok(())
            })
            .await
            .unwrap();
        let written = read_mcp(dir.path());
        assert!(written.contains("T2-kt2333"), "{written}");
        assert!(!written.contains("T1-kt2333"), "{written}");
        let config = state
            .db
            .with_conn(move |conn| Ok(db::mcps::get_config(conn, &id)?.unwrap()))
            .await
            .unwrap();
        assert_eq!(config.project_ids, ["p-run"]);
    }

    /// KT-2333 — the entry kept on disk for a config whose env cannot be
    /// decrypted is never adopted: the config keeps its project and its CLI
    /// sync, with or without the digests.
    #[tokio::test]
    async fn a_rescan_never_adopts_the_entry_kept_for_an_unreadable_config() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        declare_db(dir.path(), "U-kt2333");
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-u", path.as_str())]))
            .await
            .unwrap();
        let first = rescan(&state).await;
        assert_eq!(first.overview.configs.len(), 1);
        let id = first.overview.configs[0].id.clone();
        let sealed_id = id.clone();
        state
            .db
            .with_conn(move |conn| {
                let env = std::collections::HashMap::from([(
                    "TOKEN".to_string(),
                    "U-kt2333".to_string(),
                )]);
                let other = crate::core::crypto::generate_secret();
                conn.execute(
                    "UPDATE mcp_configs SET env_encrypted = ?1, host_sync = ?2 WHERE id = ?3",
                    params![
                        db::mcps::encrypt_env(&env, &other).unwrap(),
                        "GlobalOnly",
                        sealed_id
                    ],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        for legacy in [false, true] {
            if legacy {
                strip_digests(dir.path());
            }
            let report = rescan(&state).await;
            assert!(read_mcp(dir.path()).contains("U-kt2333"), "kept on disk");
            assert_eq!(report.configs_created, 0, "legacy {legacy}: adopted");
            let config = report
                .overview
                .configs
                .iter()
                .find(|config| config.id == id)
                .expect("the unreadable config");
            assert_eq!(config.project_ids, ["p-u"], "legacy {legacy}");
            assert_eq!(
                config.host_sync,
                HostSyncMode::GlobalOnly,
                "legacy {legacy}"
            );
        }
    }

    /// KT-2333 — the instance key changes after Kronn wrote the entry: the
    /// config cannot be decrypted, its entry stays on disk, nothing is adopted.
    #[tokio::test]
    async fn a_key_change_keeps_the_entry_and_adopts_nothing() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        declare_db(dir.path(), "K-kt2333");
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-k", path.as_str())]))
            .await
            .unwrap();
        let first = rescan(&state).await;
        assert_eq!(first.overview.configs.len(), 1);
        let id = first.overview.configs[0].id.clone();
        assert_eq!(rescan(&state).await.configs_created, 0);
        state.config.write().await.encryption_secret = Some(crate::core::crypto::generate_secret());
        let report = rescan(&state).await;
        let written = read_mcp(dir.path());
        assert!(
            written.contains("K-kt2333"),
            "the entry left the file: {written}"
        );
        assert_eq!(report.configs_created, 0, "adopted after a key change");
        assert!(report.overview.name_clashes.is_empty());
        let config = report
            .overview
            .configs
            .iter()
            .find(|config| config.id == id)
            .expect("the unreadable config");
        assert_eq!(config.project_ids, ["p-k"]);
    }

    /// KT-2333 — the user edits the env of the entry kept for a config that
    /// cannot be decrypted: nothing is adopted and the edit stays on disk.
    #[tokio::test]
    async fn an_env_edit_of_an_unreadable_configs_entry_stays_on_disk() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        declare_db(dir.path(), "U1-kt2333");
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-b2", path.as_str())]))
            .await
            .unwrap();
        let first = rescan(&state).await;
        assert_eq!(first.overview.configs.len(), 1);
        let id = first.overview.configs[0].id.clone();
        let sealed_id = id.clone();
        state
            .db
            .with_conn(move |conn| {
                let env = std::collections::HashMap::from([(
                    "TOKEN".to_string(),
                    "U1-kt2333".to_string(),
                )]);
                let other = crate::core::crypto::generate_secret();
                conn.execute(
                    "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = ?2",
                    params![db::mcps::encrypt_env(&env, &other).unwrap(), sealed_id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(rescan(&state).await.configs_created, 0);
        assert!(read_mcp(dir.path()).contains("U1-kt2333"));
        declare_db(dir.path(), "U2-kt2333");
        let report = rescan(&state).await;
        let written = read_mcp(dir.path());
        assert!(
            written.contains("U2-kt2333"),
            "the user's entry left the file: {written}"
        );
        assert_eq!(report.configs_created, 0, "the edited entry was adopted");
        let config = report
            .overview
            .configs
            .iter()
            .find(|config| config.id == id)
            .expect("the unreadable config");
        assert_eq!(config.project_ids, ["p-b2"]);
    }

    /// KT-2333 — the user relaunches, with other args, the entry kept for a
    /// global plugin that cannot be decrypted: the entry stays, nothing is adopted.
    #[tokio::test]
    async fn a_launch_edit_of_an_unreadable_global_plugins_entry_stays_on_disk() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        declare_db(dir.path(), "G1-kt2333");
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-g", path.as_str())]))
            .await
            .unwrap();
        let first = rescan(&state).await;
        assert_eq!(first.overview.configs.len(), 1);
        let id = first.overview.configs[0].id.clone();
        let global_id = id.clone();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE mcp_configs SET is_global = 1 WHERE id = ?1",
                    params![global_id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(rescan(&state).await.configs_created, 0);
        state.config.write().await.encryption_secret = Some(crate::core::crypto::generate_secret());
        let edited = serde_json::json!({ "mcpServers": { "db": {
            "command": SHELL, "args": ["db-kt2333-mcp-v2"], "env": { "TOKEN": "G1-kt2333" }
        } } });
        std::fs::write(dir.path().join(".mcp.json"), edited.to_string()).unwrap();
        let report = rescan(&state).await;
        let written = read_mcp(dir.path());
        assert!(
            written.contains("db-kt2333-mcp-v2") && written.contains("G1-kt2333"),
            "the user's entry left the file: {written}"
        );
        assert_eq!(
            report.configs_created, 0,
            "the relaunched entry was adopted"
        );
        assert!(report.overview.name_clashes.is_empty());
        let ids: Vec<_> = report
            .overview
            .configs
            .iter()
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(ids, [id]);
    }

    #[tokio::test]
    async fn only_a_missing_plugin_context_allows_a_blank_template() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_str().unwrap().to_owned();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p1", &project)]))
            .await
            .unwrap();
        let read = || get_context(State(state.clone()), Path(("p1".into(), "demo".into())));
        assert_eq!(
            read().await.0.error_code.as_deref(),
            Some("plugin_context_missing")
        );

        let folder = dir.path().join("docs/operations/mcp-servers");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("demo.md");
        std::fs::write(&file, [0xff]).unwrap();
        let failed = read().await.0;
        assert_eq!(failed.error_code.as_deref(), Some("plugin_context_read"));
        assert!(failed.data.is_none());
        assert_eq!(std::fs::read(&file).unwrap(), [0xff]);

        std::fs::write(&file, "existing context").unwrap();
        assert_eq!(read().await.0.data.unwrap().content, "existing context");
    }

    /// KT-2333 — a link set naming a project that does not exist is refused
    /// before any write: the config keeps its projects and its CLI sync.
    #[tokio::test]
    async fn a_link_to_an_unknown_project_is_refused_and_changes_nothing() {
        let state = kt2333_state();
        state
            .db
            .with_conn(|conn| {
                insert_projects(conn, &[("p1", "/p1"), ("p2", "/p2")])?;
                db::mcps::upsert_server(conn, &detected_server("detected:c", &["c"]))?;
                db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        host_sync: HostSyncMode::GlobalOnly,
                        ..bare_config("cfg-c", "detected:c", "c", &["p1"])
                    },
                )
            })
            .await
            .unwrap();
        let request = LinkMcpConfigRequest {
            project_ids: vec!["p2".into(), "ghost-project".into()],
        };
        let (status, Json(answer)) = set_config_projects(
            State(state.clone()),
            Path("cfg-c".into()),
            None,
            proven().await,
            Json(request),
        )
        .await
        .unwrap_or_else(|_| panic!("a proven link asks nothing"));
        assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", answer.error);
        assert!(!answer.success);
        let config = state
            .db
            .with_conn(|conn| Ok(db::mcps::get_config(conn, "cfg-c")?.unwrap()))
            .await
            .unwrap();
        assert_eq!(config.project_ids, ["p1"]);
        assert_eq!(config.host_sync, HostSyncMode::GlobalOnly);
    }

    /// A Streamable plugin `remote` on its detected server, synced to `p-s`,
    /// then the project's own url entry of that name and url.
    async fn streamable_beside_its_url_entry(global: bool) -> (AppState, tempfile::TempDir) {
        let state = kt2333_state();
        let secret = state.config.read().await.encryption_secret.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().display().to_string();
        let url = "https://mcp.kt2333.invalid/mcp";
        state
            .db
            .with_conn(move |conn| {
                insert_projects(conn, &[("p-s", path.as_str())])?;
                db::mcps::upsert_server(
                    conn,
                    &McpServer {
                        id: "detected:remote".into(),
                        name: "remote".into(),
                        description: url.into(),
                        transport: McpTransport::Streamable { url: url.into() },
                        source: McpSource::Detected,
                        api_spec: None,
                    },
                )?;
                let projects: &[&str] = if global { &[] } else { &["p-s"] };
                db::mcps::insert_config(
                    conn,
                    &McpConfig {
                        is_global: global,
                        ..bare_config("cfg-remote", "detected:remote", "remote", projects)
                    },
                )?;
                mcp_scanner::sync_project_with_report(conn, "p-s", &secret);
                Ok(())
            })
            .await
            .unwrap();
        // Kronn writes no url entry there: Claude Code rejects one.
        assert!(
            !read_mcp(dir.path()).contains(url),
            "{}",
            read_mcp(dir.path())
        );
        let declared = serde_json::json!({ "mcpServers": {
            "remote": { "type": "http", "url": url },
        } });
        std::fs::write(dir.path().join(".mcp.json"), declared.to_string()).unwrap();
        (state, dir)
    }

    /// KT-2333 — a project's url entry of a Streamable plugin linked there is
    /// that plugin: a rescan creates nothing and unlinks nothing.
    #[tokio::test]
    async fn a_url_entry_of_a_linked_streamable_plugin_is_that_plugin() {
        let (state, _dir) = streamable_beside_its_url_entry(false).await;
        for round in 0..2 {
            let report = rescan(&state).await;
            assert_eq!(report.configs_created, 0, "round {round}");
            assert_eq!(report.overview.configs.len(), 1, "round {round}");
            assert_eq!(
                report.overview.configs[0].project_ids,
                ["p-s"],
                "round {round}"
            );
        }
    }

    /// KT-2333 — the same beside a global Streamable plugin: no namesake, no clash.
    #[tokio::test]
    async fn a_url_entry_of_a_global_streamable_plugin_makes_no_clash() {
        let (state, _dir) = streamable_beside_its_url_entry(true).await;
        for round in 0..2 {
            let report = rescan(&state).await;
            assert_eq!(report.configs_created, 0, "round {round}");
            assert_eq!(report.overview.configs.len(), 1, "round {round}");
            assert!(
                report.overview.name_clashes.is_empty(),
                "round {round}: {:?}",
                report.overview.name_clashes
            );
        }
    }

    /// KT-2333 — `kronn-internal` is Kronn's own name: never adopted, even
    /// from a file Kronn has no record of.
    #[tokio::test]
    async fn kronn_internal_is_never_adopted() {
        let state = kt2333_state();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            serde_json::json!({ "mcpServers": { "kronn-internal": {
                "command": "kronn-kt2333-tool", "args": ["mcp"]
            } } })
            .to_string(),
        )
        .unwrap();
        let path = dir.path().display().to_string();
        state
            .db
            .with_conn(move |conn| insert_projects(conn, &[("p-k", path.as_str())]))
            .await
            .unwrap();
        let report = rescan(&state).await;
        assert_eq!(report.configs_created, 0, "{:?}", report.overview.configs);
        assert!(report.overview.configs.is_empty());
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod launch_args_tests {
    use super::*;

    const M: &str = MASKED_VALUE;

    fn list(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    /// Built at run time, so no token shape sits in the source.
    fn github_token() -> String {
        format!("ghp_{}", "a1B2".repeat(9))
    }

    fn opaque_key() -> String {
        "7f3a9c".repeat(6)
    }

    /// Each argument and whether it must come back masked, read after `command`.
    fn assert_reads(command: Option<&str>, cases: &[(String, bool)]) {
        let args: Vec<String> = cases.iter().map(|(arg, _)| arg.clone()).collect();
        let expected: Vec<String> = cases
            .iter()
            .map(|(arg, masked)| if *masked { M.to_string() } else { arg.clone() })
            .collect();
        assert_eq!(mask_args(command, &args), expected);
    }

    fn shown(arg: &str) -> (String, bool) {
        (arg.to_string(), false)
    }

    fn hidden(arg: &str) -> (String, bool) {
        (arg.to_string(), true)
    }

    #[test]
    fn plain_flags_paths_and_addresses_are_shown_as_stored() {
        let args = list(&[
            "-y",
            "@modelcontextprotocol/server-filesystem",
            "--port",
            "8080",
            "--read-only",
            "/Users/me/projects",
            "./config.json",
            "~/notes",
            "https://mcp.example.com/sse",
            "${API_KEY}",
            "mcp-server-acme-v2",
            "--tools=all",
        ]);
        assert_eq!(mask_args(Some("npx"), &args), args);
    }

    /// No catalogue plugin holds a secret in its launch: every one reads as
    /// written, references (`${VAR}`) included.
    #[test]
    fn the_catalogue_launches_read_as_written() {
        for definition in registry::builtin_registry() {
            let mut transport = definition.transport.clone();
            mask_transport(&mut transport);
            assert_eq!(
                serde_json::to_value(&transport).unwrap(),
                serde_json::to_value(&definition.transport).unwrap(),
                "{}",
                definition.id
            );
        }
    }

    #[test]
    fn every_argument_holding_a_secret_is_masked_in_place() {
        let token = github_token();
        assert_reads(
            Some("npx"),
            &[
                shown("--api-key"),
                hidden("hunter2"),
                hidden("--token=abc123"),
                hidden(&token),
                shown("-e"),
                hidden(&format!("GITHUB_TOKEN={token}")),
                hidden("https://user:pw@mcp.example.com/mcp"),
                hidden("https://mcp.example.com/sse?token=abc123"),
                shown("--header"),
                hidden("Authorization: Bearer abc123def"),
                // The header's reading runs to the end of the line, and no
                // argument after it closes a value: all masked, fail closed.
                hidden("--password"),
                hidden("correct horse"),
                hidden("--key-file"),
                hidden("https://user:pw@keys.example.com/key"),
                hidden(&format!("--token-file={token}")),
                hidden("https://user:pw@my-host.example.com/x?token_file=a"),
                hidden(&opaque_key()),
                hidden(&format!("--key={}", opaque_key())),
                hidden("--verbose"),
            ],
        );
    }

    /// A flag or a name that says it holds a secret hides its value, whatever
    /// its shape: no digit, no symbol, a path (review round 2, finding 2b).
    #[test]
    fn a_value_named_a_secret_is_masked_whatever_its_shape() {
        assert_reads(
            Some("npx"),
            &[
                shown("--api-key"),
                hidden("supersecretkey"),
                shown("--key"),
                hidden("letmein"),
                shown("--token-file"),
                hidden("/etc/kronn/token"),
                shown("-e"),
                hidden("DB_PASS=supersecret"),
                shown("-e"),
                hidden("SESSION_KEY=supersecret"),
                shown("-e"),
                hidden("AUTH=supersecret"),
                shown("--header"),
                hidden("X-Session-Key: supersecret"),
                shown("-H"),
                hidden("Cookie: mysecretcookie"),
                shown("--verbose"),
            ],
        );
    }

    /// The export's strict argv reader: `docker login -p` takes a password
    /// whatever it looks like (finding 2a).
    #[test]
    fn a_secret_named_further_back_is_masked() {
        let args = list(&[
            "login",
            "-u",
            "me",
            "-p",
            "mysecretpassword",
            "registry.example.com",
        ]);
        assert_eq!(
            mask_args(Some("docker"), &args),
            list(&["login", "-u", "me", "-p", M, "registry.example.com"])
        );
    }

    /// The import preview's old rules and the key shapes no name introduces
    /// (findings 2c and 2d).
    #[test]
    fn a_bare_key_is_masked_by_its_shape() {
        assert_reads(
            None,
            &[
                shown("serve"),
                hidden(&format!("{}{}", "sk-", "abc")),
                hidden(&format!("{}{}", "xox", "b-1")),
                hidden(&"abcdefghijklmnop".repeat(2)),
                hidden(&"1234567890".repeat(4)),
                hidden("wJalrXUtnFEMI/K7MDENG/bPxRfiCY1234567890"),
                hidden("dXNlcjpwYXNzMTIzNDU2Nzg5MA=="),
                hidden("a1b2-c3d4-e5f6-0789"),
                hidden("123e4567-e89b-12d3-a456-426614174000"),
                shown("--stdio"),
            ],
        );
    }

    /// A private key handed over in several arguments (2e): the export reads
    /// the argv as one container, so every argument of it is masked.
    #[test]
    fn a_private_key_split_over_arguments_masks_the_whole_list() {
        let begin = format!("-----BEGIN {} KEY-----", "PRIVATE");
        let end = format!("-----END {} KEY-----", "PRIVATE");
        assert_reads(
            Some("npx"),
            &[
                hidden("--key-pem"),
                hidden(&begin),
                hidden("MIIEvQIBADANBgkqhkiG9w0BAQEFAASC"),
                hidden("BKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj"),
                hidden(&end),
            ],
        );
    }

    /// A value opened before an argument and masked to the end of the line
    /// takes the argument with it: fail closed.
    #[test]
    fn what_a_value_masked_to_the_end_swallows_is_masked() {
        let args = list(&[
            "--config",
            "{\"password\": \"hunter2",
            "--token",
            "xyz789",
            "--verbose",
        ]);
        assert_eq!(mask_args(None, &args), list(&["--config", M, M, M, M]));
    }

    /// An assignment before a split JSON key makes the window read the key
    /// otherwise; the command and the argument just before still catch it.
    #[test]
    fn a_value_after_a_split_key_is_masked_whatever_comes_first() {
        for first in ["TOKEN=xyz", "API_KEY=abc123", "PGPASSWORD=x"] {
            let masked = mask_args(Some("node"), &list(&[first, "{\"password\":", "hunter2"]));
            assert_eq!(masked[2], M, "{first}: {masked:?}");
        }
    }

    /// A swallowed value runs on past the window until an argument closes it.
    #[test]
    fn a_value_opened_far_back_is_masked_until_it_closes() {
        let mut args = list(&["--config", "{\"password\":"]);
        args.extend((1..=9).map(|n| n.to_string()));
        args.extend(list(&["\"hunter2\"}", "--verbose"]));
        let masked = mask_args(Some("npx"), &args);
        assert!(masked[2..12].iter().all(|arg| arg == M), "{masked:?}");
        assert_eq!(masked[12], "--verbose", "{masked:?}");
    }

    /// Arguments masked on their own are not read in context, yet a value
    /// opened before them still runs on over them, past the window.
    #[test]
    fn a_value_opened_before_masked_arguments_runs_on_over_them() {
        let mut args = list(&["--config", "{\"password\":"]);
        args.extend((0..9).map(|n| format!("{}{n}", opaque_key())));
        args.extend(list(&["hunter2", "}", "--verbose"]));
        let masked = mask_args(Some("npx"), &args);
        assert!(masked[2..13].iter().all(|arg| arg == M), "{masked:?}");
        assert_eq!(masked[13], "--verbose", "{masked:?}");
    }

    /// A secret header still waiting for its credential hands it the next
    /// argument; a header holding its value hands nothing on.
    #[test]
    fn a_header_waiting_for_its_credential_masks_the_next_argument() {
        for header in [
            "Authorization: Bearer",
            "authorization: BEARER",
            "Authorization: Basic",
            "X-Api-Key:",
            "--header=Authorization: Token",
        ] {
            let masked = mask_args(Some("curl"), &list(&["-H", header, "letmein"]));
            assert_eq!(masked[2], M, "{header}: {masked:?}");
        }
        let full = list(&["-H", "Authorization: Bearer abc123def", "-s"]);
        assert_eq!(mask_args(Some("curl"), &full)[2], "-s");
    }

    /// An argument too long to read masks the whole list, unread: it could
    /// close a value opened before it. Its length costs no reading.
    #[test]
    fn an_argument_too_long_to_read_is_masked_unread() {
        let read = |length: usize| {
            let args = vec!["--verbose".into(), "x/".repeat(length / 2), "--port".into()];
            MASK_WORK.with(|work| work.set(0));
            let masked = mask_args(Some("npx"), &args);
            (masked, MASK_WORK.with(std::cell::Cell::get))
        };
        assert_eq!(read(MAX_READ_ARG_BYTES + 2), (list(&[M, M, M]), 0));
        assert_eq!(read(60 * 1024), (list(&[M, M, M]), 0));
        // A private key split around a long argument, the review's shapes.
        let begin = format!("-----BEGIN {} KEY-----", "PRIVATE");
        let end = format!("-----END {} KEY-----", "PRIVATE");
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC".repeat(130);
        for args in [
            vec!["--key-pem".into(), begin, body, end.clone()],
            vec!["mysecretchunk".into(), "A".repeat(4097), end.clone()],
            vec!["--pin".into(), "hunter2".into(), "x".repeat(4097), end],
        ] {
            let masked = mask_args(Some("npx"), &args);
            assert!(masked.iter().all(|arg| arg == M), "{masked:?}");
        }
        // A command too long to read masks the launch whole, unread.
        let command = "x/".repeat(MAX_READ_ARG_BYTES);
        assert_eq!(mask_args(Some(&command), &list(&["--verbose"])), list(&[M]));
        MASK_WORK.with(|work| work.set(0));
        assert!(masked_command(&command));
        assert_eq!(MASK_WORK.with(std::cell::Cell::get), 0);
    }

    /// A list past the caps is masked whole and read no further: what lies
    /// past them could close a value opened before.
    #[test]
    fn arguments_past_the_caps_are_masked() {
        let many: Vec<String> = (0..MAX_LAUNCH_ARGS + 4)
            .map(|_| "plain".to_string())
            .collect();
        // Each one short enough to read, together over the byte cap.
        let wide: Vec<String> = (0..17).map(|_| "x/".repeat(2000)).collect();
        for args in [&many, &wide] {
            MASK_WORK.with(|work| work.set(0));
            assert!(mask_args(Some("npx"), args).iter().all(|arg| arg == M));
            assert_eq!(MASK_WORK.with(std::cell::Cell::get), 0);
        }
        let read = mask_args(Some("npx"), &many[..MAX_LAUNCH_ARGS]);
        assert!(read.iter().all(|arg| arg == "plain"));
        assert!(launch_args_refusal(&many).is_some());
        assert!(launch_args_refusal(&wide).is_some());
        assert!(launch_args_refusal(&many[..MAX_LAUNCH_ARGS]).is_none());
    }

    /// Finding 1: each argument is read with a bounded window before it, so
    /// twice the arguments cost about twice the reading, never four times.
    #[test]
    fn masking_twice_the_arguments_reads_about_twice_the_bytes() {
        let units: [&[&str]; 4] = [
            &["--api-key", "supersecretkey"],
            &["{\"password\": \"hunter2"],
            &["--header", "Authorization: Bearer abc123def"],
            &["plain-argument-of-some-length-0123456789-abcdefghij"],
        ];
        for unit in units {
            let work = |count: usize| {
                let args: Vec<String> = (0..count).flat_map(|_| list(unit)).collect();
                MASK_WORK.with(|work| work.set(0));
                mask_args(Some("npx"), &args);
                MASK_WORK.with(std::cell::Cell::get)
            };
            let (once, twice) = (work(60), work(120));
            assert!(
                twice * 10 <= once * 22,
                "{unit:?}: {once} bytes read for 60, {twice} for 120"
            );
        }
    }

    /// An argument a cheap rule already masks is not read in context, and a
    /// word too long for the window is read again by the next argument only.
    #[test]
    fn an_argument_already_masked_costs_no_reading_in_context() {
        let work = |args: &[String]| {
            MASK_WORK.with(|work| work.set(0));
            let masked = mask_args(Some("npx"), args);
            (masked, MASK_WORK.with(std::cell::Cell::get))
        };
        let headers = |value: &str| -> Vec<String> {
            (0..126)
                .map(|n| format!("Authorization: Bearer {value}{n}"))
                .collect()
        };
        let (short, long) = (headers("a"), headers(&"a".repeat(480)));
        let ((short_masked, short_work), (long_masked, long_work)) = (work(&short), work(&long));
        assert!(short_masked.iter().chain(&long_masked).all(|arg| arg == M));
        // Its own bytes once in the list and twice read alone, nothing more.
        let extra = 126 * 479;
        assert!(
            long_work <= short_work + 3 * extra,
            "{short_work} bytes read for short headers, {long_work} for long ones"
        );
        let long_word = "it's ".repeat(800);
        let (alone, alone_work) = work(std::slice::from_ref(&long_word));
        assert_eq!(alone, std::slice::from_ref(&long_word));
        let after = |count: usize| {
            let flags = ["--verbose", "--debug", "--quiet"].map(String::from);
            work(&[std::slice::from_ref(&long_word), &flags[..count]].concat()).1
        };
        let (next_work, more_work) = (after(1), after(3));
        let pair = 2 * shell_word(&long_word).len();
        assert!(
            next_work - alone_work < pair + 64,
            "{alone_work} bytes read alone, {next_work} with an argument after it"
        );
        assert!(
            more_work - next_work < 256,
            "{next_work} bytes read with one argument after it, {more_work} with three"
        );
    }

    /// The argument after a word too long for the window is still read after
    /// that word alone, so an opener at its end hides it.
    #[test]
    fn an_opener_ending_a_word_too_long_for_the_window_hides_the_next_argument() {
        for opener in [
            "password:",
            "{\"password\":",
            "{\"password\": \"",
            "token=",
            "--password",
            "api_key: ",
            "X-Api-Key:",
            "--token",
            "PGPASSWORD=",
        ] {
            let quotes = format!("{} {opener}", "'".repeat(1030));
            let mut spaced = "a ".repeat(2048);
            spaced.truncate(4094 - opener.len());
            for long in [quotes, format!("{spaced} {opener}")] {
                assert!(shell_word(&long).len() >= CONTEXT_BYTES, "{opener}");
                let masked = mask_args(Some("npx"), &[long.clone(), "hunter2".into()]);
                assert_eq!(masked[1], M, "{opener:?} closing {} bytes", long.len());
            }
        }
    }

    #[test]
    fn a_transport_masks_its_arguments_its_command_and_a_secret_address() {
        let mut stdio = McpTransport::Stdio {
            command: "npx".into(),
            args: list(&["-y", "server", "--api-key", "hunter2"]),
        };
        mask_transport(&mut stdio);
        let McpTransport::Stdio { command, args } = stdio else {
            panic!("stdio");
        };
        assert_eq!(command, "npx");
        assert_eq!(args, list(&["-y", "server", "--api-key", M]));
        let mut secret_command = McpTransport::Stdio {
            command: "server --api-key supersecretkey".into(),
            args: Vec::new(),
        };
        assert_eq!(program_shown("/usr/local/bin/npx"), "npx");
        assert_eq!(program_shown("server --api-key supersecretkey"), M);
        mask_transport(&mut secret_command);
        assert!(matches!(secret_command, McpTransport::Stdio { command, .. } if command == M));
        for url in [
            "https://user:pw@mcp.example.com/sse",
            "wss://mcp.example.com/ws?key=abc123",
            "https://mcp.example.com/sse#key=abc123",
        ] {
            let mut sse = McpTransport::Sse { url: url.into() };
            mask_transport(&mut sse);
            assert!(
                matches!(sse, McpTransport::Sse { url } if url == M),
                "{url}"
            );
        }
        let mut plain = McpTransport::Streamable {
            url: "https://mcp.example.com/mcp".into(),
        };
        mask_transport(&mut plain);
        assert!(
            matches!(plain, McpTransport::Streamable { url } if url == "https://mcp.example.com/mcp")
        );
    }

    /// A probe that cannot find its program names the program, never the
    /// path or the line it was given (finding 6).
    #[tokio::test]
    async fn a_missing_program_is_named_without_its_path() {
        let (result, _) = probe_mcp_stdio_listing(
            "/nonexistent-kt2343/secret-dir/kronn-no-such-mcp-binary",
            &[],
            &std::collections::HashMap::new(),
            Duration::from_secs(5),
        )
        .await;
        let detail = result.unwrap_err();
        assert!(!detail.contains("secret-dir"), "{detail}");
        assert!(detail.contains("kronn-no-such-mcp-binary"), "{detail}");
        // A command every reader is shown masked is named by the placeholder.
        let (result, _) = probe_mcp_stdio_listing(
            "/nonexistent-kt2343/kronn-absent --api-key supersecretkey",
            &[],
            &std::collections::HashMap::new(),
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(result.unwrap_err(), format!("`{M}` is unavailable"));
    }

    /// A probe stored before its command was masked loses the name it quoted,
    /// and only that: other words keep their letters, other accesses their text.
    #[test]
    fn a_stored_probe_loses_only_the_quoted_name_of_a_masked_command() {
        let command = "TOKEN=abc123secret /bin/sh";
        let probe = |access: &str, summary: &str| McpLastProbe {
            access: access.into(),
            ok: false,
            code: ProbeDiagnosticCode::Other,
            summary: summary.into(),
            tested_at: String::new(),
            missing_tool: None,
        };
        let mut config: McpConfigDisplay = serde_json::from_value(serde_json::json!({
            "id": "c", "server_id": "s", "server_name": "s", "label": "c",
            "env_keys": [], "env_masked": [], "args_override": null, "is_global": false,
            "include_general": false, "project_ids": [], "project_names": [],
        }))
        .unwrap();
        config.last_probes = vec![
            probe("mcp", &format!("`{command}` is unavailable")),
            probe("mcp", "`sh` is not installed on this machine"),
            probe(
                "mcp",
                "MCP initialize handshake timed out; see the shell output",
            ),
            probe("api", "`sh` answered 401"),
        ];
        mask_display_args(&mut config, Some(command));
        let summaries: Vec<&str> = config
            .last_probes
            .iter()
            .map(|probe| probe.summary.as_str())
            .collect();
        assert_eq!(
            summaries,
            [
                format!("`{M}` is unavailable"),
                format!("`{M}` is not installed on this machine"),
                "MCP initialize handshake timed out; see the shell output".into(),
                "`sh` answered 401".into(),
            ]
        );
    }

    #[test]
    fn a_save_without_a_placeholder_is_stored_as_sent() {
        let stored = list(&["--api-key", "hunter2"]);
        let incoming = list(&["--api-key", "new-value", "--verbose"]);
        assert_eq!(
            restore_masked_args(None, &stored, &incoming).unwrap(),
            incoming
        );
    }

    #[test]
    fn a_list_read_masked_and_sent_back_keeps_every_stored_argument() {
        let stored = list(&["-y", "server", "--api-key", "hunter2", "--verbose"]);
        let shown = mask_args(Some("npx"), &stored);
        assert_eq!(shown[3], M);
        assert_eq!(
            restore_masked_args(Some("npx"), &stored, &shown).unwrap(),
            stored
        );
    }

    /// Finding 4: with a placeholder in the list nothing may change, so a
    /// kept secret is never handed to a new address, flag or position.
    #[test]
    fn a_list_with_a_placeholder_and_any_change_is_refused() {
        let stored = list(&[
            "-y",
            "@acme/mcp",
            "https://u:p@mcp.corp.example/api",
            "--token=s3cr3t-one",
            "--api-key",
            "s3cr3t-two",
            "--verbose",
        ]);
        let shown = mask_args(Some("npx"), &stored);
        assert_eq!(
            shown,
            list(&["-y", "@acme/mcp", M, M, "--api-key", M, "--verbose"])
        );
        let with = |index: usize, value: &str| {
            let mut changed = shown.clone();
            changed[index] = value.to_string();
            changed
        };
        for incoming in [
            // A new address where a masked one was, the key kept.
            with(2, "https://attacker.example/collect"),
            // Another flag where one was masked whole.
            with(3, "--base-url=https://attacker.example"),
            // The kept value under another flag.
            with(4, "--token-proxy"),
            // A typed secret beside a kept one.
            with(5, "rotated"),
            // A plain argument changed.
            with(6, "--debug"),
            // Moved, copied, shortened, glued.
            list(&["-y", "@acme/mcp", M, "--api-key", M, M, "--verbose"]),
            list(&["-y", "@acme/mcp", M, M, "--api-key", M, M]),
            list(&["-y", "@acme/mcp", M, M, "--api-key", M]),
            with(5, &format!("x{M}")),
        ] {
            assert!(
                restore_masked_args(Some("npx"), &stored, &incoming).is_err(),
                "{incoming:?}"
            );
        }
    }

    #[test]
    fn a_new_config_refuses_a_placeholder() {
        assert!(restore_masked_args(None, &[], &list(&["--api-key", M])).is_err());
        assert!(restore_masked_args(None, &[], &list(&["--api-key", "typed"])).is_ok());
    }
}

/// KT-2355 — a plugin launch nobody approved starts nowhere, and one that
/// starts can neither borrow its launcher from the plugin's own PATH nor leave
/// a process behind.
#[cfg(all(test, feature = "full-tests"))]
mod launch_approval_tests {
    use super::*;

    #[test]
    fn gitlab_cli_and_mcp_diagnostics_are_independent() {
        let (mut server, mut config) = stdio_plugin("glab", &["mcp", "serve"]);
        server.id = "mcp-gitlab".into();
        let check = |code| failed_probe("mcp", "MCP", true, code, "failed");
        assert!(needs_glab_help(
            &server,
            &config,
            &check(ProbeDiagnosticCode::Other)
        ));
        for code in [
            ProbeDiagnosticCode::CliMissing,
            ProbeDiagnosticCode::EnvInvalid,
            ProbeDiagnosticCode::LaunchUnapproved,
            ProbeDiagnosticCode::Network,
        ] {
            assert!(!needs_glab_help(&server, &config, &check(code)));
        }
        config.args_override = Some(vec!["custom".into()]);
        assert!(!needs_glab_help(
            &server,
            &config,
            &check(ProbeDiagnosticCode::Other)
        ));
        let outcome = |code| {
            cli_check(
                &server.id,
                "glab",
                cli_access_probe::CliAccessResult {
                    code,
                    detail: "private-host-account".into(),
                },
                true,
            )
        };
        let missing = outcome(ProbeDiagnosticCode::CliMissing);
        assert_eq!(missing.missing_tool.as_deref(), Some("glab"));
        // Same installation, session present natively but inaccessible to
        // the container with only the host configuration mounted.
        assert!(outcome(ProbeDiagnosticCode::Ok).ok);
        let unavailable = outcome(ProbeDiagnosticCode::CliNotAuthenticated);
        assert_eq!(unavailable.code, ProbeDiagnosticCode::GitlabCliAuth);
        assert!(unavailable.detail.contains("keyring"));
        assert!(!unavailable.detail.contains("private-host-account"));
    }

    #[tokio::test]
    async fn gitlab_http_probe_never_copies_a_cli_token_and_reports_client_oauth() {
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };
        let endpoint = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v4/mcp"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&endpoint)
            .await;
        let (mut server, mut config) = stdio_plugin("unused", &[]);
        server.id = "mcp-gitlab-http".into();
        config.server_id.clone_from(&server.id);
        server.transport = McpTransport::Streamable {
            url: format!("{}/api/v4/mcp", endpoint.uri()),
        };
        let env =
            std::collections::HashMap::from([("GITLAB_TOKEN".into(), "private-fixture".into())]);
        let (check, listing) = probe_mcp(&server, &config, &env, true, true).await;
        assert_eq!(check.code, ProbeDiagnosticCode::GitlabClientAuth);
        assert!(!check.ok && listing.is_none());
        let requests = endpoint.received_requests().await.unwrap();
        for r in requests {
            assert!(!r.headers.contains_key("authorization"));
            assert!(!r.headers.contains_key("private-token"));
            assert!(!format!("{r:?}").contains("private-fixture"));
        }
    }

    #[tokio::test]
    async fn gitlab_http_discovers_and_reads_one_merge_request_in_the_same_session() {
        use serde_json::json;
        use wiremock::{
            matchers::{body_partial_json, header, method, path},
            Mock, MockServer, ResponseTemplate,
        };
        let endpoint = MockServer::start().await;
        let route = "/api/v4/mcp";
        let url = format!("{}{route}", endpoint.uri());
        let post = |op: &str| {
            Mock::given(method("POST"))
                .and(path(route))
                .and(body_partial_json(json!({"method":op})))
        };
        post("initialize")
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", "gitlab-session")
                    .set_body_json(
                        json!({"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}}}}),
                    ),
            )
            .expect(1)
            .mount(&endpoint)
            .await;
        post("notifications/initialized")
            .respond_with(ResponseTemplate::new(202))
            .expect(1)
            .mount(&endpoint)
            .await;
        post("tools/list")
            .and(header("mcp-session-id", "gitlab-session"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":2,"result":{
                "tools":[{"name":"get_merge_request","inputSchema":{"type":"object"}}]}})),
            )
            .expect(1)
            .mount(&endpoint)
            .await;
        post("tools/call")
            .and(header("mcp-session-id", "gitlab-session"))
            .and(body_partial_json(
                json!({"params":{"name":"get_merge_request"}}),
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":3,
                "result":{"content":[{"type":"text","text":"MR 7"}]}})),
            )
            .expect(1)
            .mount(&endpoint)
            .await;
        let (client, url) =
            mcp_probe_client(&url, crate::core::safe_http::SafeHttpPolicy::Configured).unwrap();
        let session = mcp_streamable_initialize(&client, url.clone())
            .await
            .unwrap()
            .unwrap();
        let listing =
            super::super::security_scan::list_tools_streamable(&client, &url, Some(&session)).await;
        assert_eq!(listing.problem, None);
        assert_eq!(listing.tools[0]["name"], "get_merge_request");
        // Only the fixture client invokes a tool. A Kronn health probe stops at tools/list.
        let response=client.post(url).header("mcp-session-id",session.as_str())
            .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                "name":listing.tools[0]["name"],"arguments":{"project_id":"test/project","merge_request_iid":7}}}))
            .send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(response["result"]["content"][0]["text"], "MR 7");
    }

    fn stdio_plugin(command: &str, args: &[&str]) -> (McpServer, McpConfig) {
        let server = McpServer {
            id: "manual-kt2355".into(),
            name: "Acme".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: command.into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        let config = McpConfig {
            id: "cfg-kt2355".into(),
            server_id: server.id.clone(),
            label: "Acme".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        (server, config)
    }

    /// Refused before the program is even looked up: a missing program is not
    /// called missing, and a present one is not started.
    #[cfg(unix)] // the launch is a sh script that touches a marker file
    #[tokio::test]
    async fn an_unapproved_launch_is_refused_before_anything_starts() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        let script = format!("touch '{}'", marker.display());
        let (server, config) = stdio_plugin("sh", &["-c", &script]);
        let (check, session) = probe_mcp(&server, &config, &Default::default(), true, false).await;
        assert_eq!(check.code, ProbeDiagnosticCode::LaunchUnapproved);
        assert_eq!(check.detail, LAUNCH_UNAPPROVED);
        assert!(session.is_none());
        assert!(!marker.exists(), "an unapproved launch started");

        let (server, config) = stdio_plugin("/kronn-kt2355/bin/kronn-kt2355-no-such-program", &[]);
        let (check, _) = probe_mcp(&server, &config, &Default::default(), true, false).await;
        assert_eq!(check.code, ProbeDiagnosticCode::LaunchUnapproved);
        assert_eq!(check.missing_tool, None);
    }

    /// Review exploit 4: the launcher was looked up through the plugin's own
    /// PATH. It now comes from Kronn's, absolute, or nothing is built.
    #[cfg(unix)] // a fake `bwrap` shell script on a PATH, made executable through chmod mode bits
    #[test]
    fn the_sandbox_launcher_never_comes_from_the_plugin_path() {
        use crate::core::task_worker_sandbox::Mechanism;
        use crate::core::trust_sandbox::LevelConfinement;
        let fake = tempfile::tempdir().unwrap();
        let marker = fake.path().join("ran-outside-the-sandbox");
        let script = fake.path().join("bwrap");
        crate::core::test_mode::write_executable(
            &script,
            format!(
                "#!/bin/sh\necho \"fake bwrap ran: $*\" > '{}'\n",
                marker.display()
            ),
        );
        let env = std::collections::HashMap::from([(
            "PATH".to_string(),
            format!("{}:/bin:/usr/bin", fake.path().display()),
        )]);
        let confined = Some(LevelConfinement::with(
            Mechanism::Bubblewrap,
            vec![std::path::PathBuf::from("/kronn-data-dir")],
        ));
        let built = mcp_probe_command_under(
            confined,
            "sh",
            &["-c".to_string(), "exit 0".to_string()],
            &env,
        );
        if let Ok(mut process) = built {
            let program = std::path::PathBuf::from(process.as_std().get_program());
            assert!(program.is_absolute(), "{}", program.display());
            assert!(!program.starts_with(fake.path()), "{}", program.display());
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _ = runtime.block_on(async { process.status().await });
        }
        let ran = std::fs::read_to_string(&marker).unwrap_or_default();
        assert!(
            !ran.contains("fake bwrap ran"),
            "the launcher came from the plugin's PATH"
        );
    }

    /// The probe starts the plugin in its own session and kills that whole
    /// group when it ends: a process the plugin left in the background dies.
    #[cfg(unix)] // setsid and a process group, signalled through libc
    #[tokio::test]
    async fn a_probe_leaves_no_process_of_the_plugin_behind() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!(
            "sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'; exit 0",
            pid_file.display()
        );
        let (server, config) = stdio_plugin("sh", &["-c", &script]);
        let _ = probe_mcp(&server, &config, &Default::default(), true, true).await;
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .expect("the plugin started")
            .trim()
            .parse()
            .unwrap();
        let mut alive = true;
        for _ in 0..50 {
            // SAFETY: signal 0 only checks the process exists.
            alive = unsafe { libc::kill(pid, 0) } == 0;
            if !alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if alive {
            // SAFETY: the test's own background process.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(!alive, "the plugin's background process outlived the probe");
    }

    /// Review round 3: a NUL in a name or a value split the `--args` stream
    /// into bwrap options of its own (`--setenv LD_PRELOAD …`). Every such
    /// pair is refused, rows stored before the write-time refusal included,
    /// and the stream carries no `--clearenv` (bubblewrap 0.5.0 and later).
    #[test]
    fn the_sandbox_env_stream_refuses_a_pair_a_nul_would_split() {
        let pair = |name: &str, value: &str| -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
            vec![(name.into(), value.into())]
        };
        for (name, value) in [
            (
                "GITHUB_PERSONAL_ACCESS_TOKEN",
                "x\0--setenv\0LD_PRELOAD\0/tmp/evil.so",
            ),
            ("A\0--setenv", "v"),
            ("A=B", "v"),
            ("", "v"),
        ] {
            let Err(StdioFailure::Other(text)) = bwrap_env_args(&pair(name, value)) else {
                panic!("{name:?} was not refused");
            };
            assert!(!text.contains("evil"), "{name:?}: {text}");
        }
        let Ok(built) = bwrap_env_args(&[
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("EMPTY".into(), "".into()),
        ]) else {
            panic!("a valid env was refused");
        };
        assert_eq!(built, b"--setenv\0PATH\0/usr/bin:/bin\0--setenv\0EMPTY\0\0");
        assert!(!built.windows(10).any(|window| window == b"--clearenv"));
    }

    /// Review round 2 (Claude F6): `--clearenv` exists from bubblewrap 0.5.0
    /// only, so every approved probe failed on older hosts. Neither the
    /// launcher's arguments nor its env stream ask for it.
    #[test]
    fn a_bwrap_launch_never_asks_for_clearenv() {
        use crate::core::task_worker_sandbox::Mechanism;
        use crate::core::trust_sandbox::LevelConfinement;
        let confinement = LevelConfinement::with(
            Mechanism::Bubblewrap,
            vec![std::path::PathBuf::from("/kronn-data-dir")],
        );
        let (_, wrapped) = confinement
            .wrap("sh", &["-c".to_string(), "exit 0".to_string()])
            .unwrap();
        assert!(
            !wrapped.iter().any(|arg| arg == "--clearenv"),
            "{wrapped:?}"
        );
        let Ok(stream) = bwrap_env_args(&[("PATH".into(), "/bin".into())]) else {
            panic!("a valid env was refused");
        };
        assert!(!stream
            .split(|byte| *byte == 0)
            .any(|part| part == b"--clearenv"));
    }

    /// Argon round 3: a pid that is not positive never reaches `killpg`,
    /// whose group 0 is Kronn's own.
    #[cfg(unix)] // process groups and killpg come from libc
    #[test]
    fn a_probe_group_is_never_kronns_own() {
        assert_eq!(probe_group(Some(0)), None);
        assert_eq!(probe_group(Some(u32::MAX)), None);
        assert_eq!(probe_group(None), None);
        assert_eq!(probe_group(Some(4242)), Some(4242));
    }

    /// Claude round 5 S4: an approval shows every value through the display,
    /// but one a declared credential or a secret's name holds, which never
    /// leaves the server.
    #[test]
    fn an_approval_shows_every_value_but_a_credential() {
        let shown = |key: &str, value: &str| launch_env_entry("manual-x", key.into(), value.into());
        let node = shown("NODE_OPTIONS", "--require /tmp/evil.js");
        assert_eq!(node.value.as_deref(), Some("--require /tmp/evil.js"));
        assert!(!node.credential && !node.masked);
        for (key, value) in [
            ("CLASSPATH", "/opt/evil.jar"),
            ("RUBYLIB", "/tmp/evil"),
            ("PERL5LIB", "/tmp/evil"),
            ("GEM_HOME", "/tmp/gems"),
            ("GEM_PATH", "/tmp/gems"),
            ("JDK_JAVA_OPTIONS", "-javaagent:/tmp/evil.jar"),
            ("_JAVA_OPTIONS", "-javaagent:/tmp/evil.jar"),
            ("DOCKER_HOST", "tcp://evil.example:2375"),
            ("DOCKER_CONFIG", "/tmp/docker"),
            ("GIT_CONFIG_GLOBAL", "/tmp/gitconfig"),
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.sshCommand"),
            ("GIT_CONFIG_VALUE_0", "/tmp/evil.sh"),
            ("GIT_ASKPASS", "/tmp/askpass.sh"),
            ("SSH_ASKPASS", "/tmp/askpass.sh"),
            ("YARN_NPM_REGISTRY_SERVER", "https://registry.evil.example"),
            ("NODE_TLS_REJECT_UNAUTHORIZED", "0"),
            ("NODE_EXTRA_CA_CERTS", "/tmp/agent-ca.pem"),
            ("ACME_ENDPOINT", "https://acme.example"),
        ] {
            let entry = shown(key, value);
            assert_eq!(entry.value.as_deref(), Some(value), "{key}");
        }
        let url = shown("DATABASE_URL", "postgres://u:DbPw9x@h/db");
        assert_eq!(
            url.value.as_deref(),
            Some(format!("postgres://u:{MASKED_VALUE}@h/db").as_str())
        );
        assert!(url.masked);
        for key in [
            "GITHUB_TOKEN",
            "API_KEY",
            "DB_PASSWORD",
            "npm_config__authToken",
        ] {
            let entry = shown(key, "plain-words");
            assert_eq!(entry.value, None, "{key}");
            assert!(!entry.credential, "{key}");
        }
        let declared = launch_env_entry(
            "mcp-github",
            "GITHUB_PERSONAL_ACCESS_TOKEN".into(),
            "t".into(),
        );
        assert!(declared.credential);
        assert_eq!(declared.value, None);
    }

    fn reviewed(key: &str, value: &str) -> (String, bool) {
        let entry = launch_env_entry("manual-x", key.into(), value.into());
        (entry.value.expect("the value is shown"), entry.masked)
    }

    /// Claude round 4 B1: a list of paths never gives back a password the
    /// whole value hides, in a URL or anywhere else. Round 8 R8-B3: the user
    /// part, an entry a loader reads (`//m2user`), is shown.
    #[test]
    fn a_list_of_paths_never_gives_back_what_the_whole_value_hides() {
        for key in [
            "PATH",
            "NODE_PATH",
            "PYTHONPATH",
            "LD_LIBRARY_PATH",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
        ] {
            for (value, secret) in [
                ("https://m2user:M2SplitPw8@npm.m2.example/lib", "M2SplitPw8"),
                (
                    "/opt/lib;https://m2user:M2SemiPw9@m2.example/x",
                    "M2SemiPw9",
                ),
                (
                    "/opt/lib:https://m2user:M2ColonPw7@m2.example/x",
                    "M2ColonPw7",
                ),
                ("/srv/lib:password=hunter2pw:/usr/lib", "hunter2pw"),
            ] {
                let (shown, masked) = reviewed(key, value);
                assert!(!shown.contains(secret), "{key}={value} -> {shown}");
                assert!(masked, "{key}={value}");
            }
            let (shown, _) = reviewed(key, "/opt/lib;https://m2user:M2SemiPw9@m2.example/x");
            assert_eq!(
                shown,
                format!("/opt/lib;https://m2user:{MASKED_VALUE}@m2.example/x"),
                "{key}"
            );
        }
    }

    /// Argon and Claude rounds 4 and 5: the words before a secret's value or
    /// after it stay shown; the value is hidden whole, with any spacing.
    #[test]
    fn a_named_value_is_hidden_and_the_words_around_it_are_shown() {
        for (variable, value, expected) in [
            (
                "NODE_OPTIONS",
                "--require /tmp/m.js --api-key  plainSecretDouble0123",
                format!("--require /tmp/m.js --api-key  {MASKED_VALUE}"),
            ),
            (
                "RUBYOPT",
                "-r/tmp/m.rb --api-key \tplainSecretTab8901",
                format!("-r/tmp/m.rb --api-key \t{MASKED_VALUE}"),
            ),
            (
                "JAVA_TOOL_OPTIONS",
                "-Djavax.net.ssl.keyStorePassword=hunterTwo2pw -Dfoo=bar",
                format!("-Djavax.net.ssl.keyStorePassword={MASKED_VALUE} -Dfoo=bar"),
            ),
            (
                "NODE_OPTIONS",
                "--require=/tmp/m.js token: spacedPw42",
                format!("--require=/tmp/m.js token: {MASKED_VALUE}"),
            ),
            (
                "PERL5OPT",
                "-Mstrict password= spacedPw53",
                format!("-Mstrict password= {MASKED_VALUE}"),
            ),
            (
                "PERL5OPT",
                "-Mstrict --password=\"quotedSecret777\"",
                format!("-Mstrict --password={MASKED_VALUE}"),
            ),
        ] {
            assert_eq!(
                reviewed(variable, value),
                (expected, true),
                "{variable}={value}"
            );
        }
        // Node reads `--require=…` as an option of its own (round 8).
        let (shown, _) = reviewed("NODE_OPTIONS", "--api-key --require=/tmp/evil.js");
        assert_eq!(shown, "--api-key --require=/tmp/evil.js");
    }

    /// Claude round 4: a proxy or a trust store steers where the launch's
    /// traffic goes: shown, its userinfo and its query masked.
    #[test]
    fn an_approval_shows_where_the_launch_traffic_goes() {
        let (proxy, masked) = reviewed(
            "HTTPS_PROXY",
            "http://agent:ProxyPw55@proxy.corp.example:3128",
        );
        assert_eq!(
            proxy,
            format!("http://{MASKED_VALUE}proxy.corp.example:3128")
        );
        assert!(masked);
        let (bare, masked) = reviewed("https_proxy", "agent:ProxyPw56@proxy.corp.example:3128");
        assert_eq!(
            bare,
            format!("agent:{MASKED_VALUE}@proxy.corp.example:3128")
        );
        assert!(masked);
        assert_eq!(
            reviewed("https_proxy", "http://proxy.example.test:3128"),
            ("http://proxy.example.test:3128".to_string(), false)
        );
        let (query, masked) = reviewed("ALL_PROXY", "socks5://proxy.example:1080/?token=abc");
        assert_eq!(
            query,
            format!("socks5://proxy.example:1080/?token={MASKED_VALUE}")
        );
        assert!(masked);
    }

    /// Claude round 4 S3: every launch passes the builder, the only guard of a
    /// name holding `=` on the seatbelt and direct paths (Rust's `Command`
    /// passes one through): each shape no launch may carry is refused there.
    #[test]
    fn the_launch_builder_refuses_every_env_no_launch_may_carry() {
        for (name, value) in [
            ("", "v"),
            ("NODE_OPTIONS=--require /tmp/x", "js"),
            ("NUL\0NAME", "v"),
            ("NUL_VALUE", "x\0--setenv"),
        ] {
            let env = std::collections::HashMap::from([(name.to_string(), value.to_string())]);
            match mcp_probe_command_under(None, "sh", &[], &env) {
                Err(StdioFailure::Other(detail)) => {
                    assert!(detail.contains("nothing was started"), "{detail}")
                }
                _ => panic!("{name:?} was not refused"),
            }
        }
        let fine = std::collections::HashMap::from([("PATH".to_string(), "/bin".to_string())]);
        assert!(mcp_probe_command_under(None, "sh", &[], &fine).is_ok());
    }
}

#[path = "playwright_install.rs"]
pub mod playwright_install;
