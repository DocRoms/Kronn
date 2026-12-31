//! KT-1496 — the routes that return a secret, or are an instance operation, ask
//! for the strong confirmation of KT-1492 (`core::trust_proof`) when one is
//! enrolled.
//!
//! This module holds the pure parts: which routes are protected, the object a
//! proof is bound to, and the short-lived single-use grants the screen obtains
//! once the code is typed. The gate that applies them is `api::strong_confirm`.
//!
//! Without an enrolment nothing here refuses anything: the owner's rule is to
//! never bridle more than before. With one, the proof is a code of the
//! authenticator (the code is the proof on every channel) or a grant minted
//! from such a code, and it is spent on one route and one object.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// The header that carries a grant minted by `POST /api/trust/grants`.
pub const GRANT_HEADER: &str = "x-kronn-grant";
/// The JSON body field that may carry the code, for a caller that cannot set a header.
pub const BODY_FIELD: &str = "kronn_confirm";
/// Seconds a grant lives.
pub const GRANT_TTL_SECS: u64 = 120;
/// Grants kept at once: older ones are dropped first.
pub const MAX_GRANTS: usize = 64;
/// Prefix of a grant, so a leaked one is recognisable.
const GRANT_PREFIX: &str = "kgr_";

/// Whether a route asks for the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// Nothing is asked (this module never refuses a route it does not list).
    Open,
    /// Every call needs the proof.
    Always,
    /// Only some calls need it: the handler decides on the body and the stored
    /// state, and asks through `api::strong_confirm::Strong::require`.
    Conditional,
}

/// Routes whose every call returns a secret, yields one, changes what protects
/// one (the inventory of KT-1496), or is an operation on the instance itself.
/// This list is the whole of what asks for the proof, besides the sensitive
/// deletions and the conditional routes: `is_destructive` (the local-or-token
/// gate) does not decide it. A non-secret maintenance route stays open here.
pub const ALWAYS: &[(&str, &str)] = &[
    // The passphrase that wraps the encryption key, and the code that unwraps it.
    ("POST", "/api/config/recovery/set"),
    // Every encrypted row plus the recovery blob.
    ("GET", "/api/config/export"),
    // A decrypted value.
    ("POST", "/api/mcps/configs/{id}/reveal"),
    ("POST", "/api/external-api/connections/{id}/reveal"),
    ("POST", "/api/execution-context/{run_kind}/{run_id}/reveal"),
    // A new operator token, and who may reach it.
    ("POST", "/api/config/auth-token/regenerate"),
    ("POST", "/api/config/network-exposure"),
    // Provider keys written into other tools' files.
    ("POST", "/api/config/sync-agent-tokens"),
    // Where Kronn listens, which GitHub identity a project uses.
    ("POST", "/api/config/server"),
    ("PUT", "/api/projects/{id}/github"),
    // A human credential is revoked for good (the admin secret is its own gate
    // for who may; the code is the owner's, for whether now).
    ("POST", "/api/human-credentials/revoke"),
    // A new grant, or a new admin secret: once an authenticator is enrolled the
    // admin secret alone is no standing authority (KT-1534).
    ("POST", "/api/human-credentials/enrol"),
    ("POST", "/api/human-credentials/admin/rotate"),
    // Instance operations (owner decision, 28/10): wipe it, replace it with an
    // import, re-encrypt an import, remove an agent CLI, or bring in a page that
    // can carry code.
    ("POST", "/api/setup/reset"),
    ("POST", "/api/config/import"),
    ("POST", "/api/config/recovery/reencrypt"),
    ("POST", "/api/agents/uninstall"),
    ("POST", "/api/pages/import"),
    // The gitignored paths copied into a project's task worktrees (KT-1438): a
    // seed puts files of the main checkout where a worker reads them. The owner
    // may waive the code for this route alone (`WAIVABLE_BY_SETTING`).
    ("PUT", "/api/projects/{id}/lane-seeds"),
    // A human activates a Quick Exec line an agent wrote (KT-2212): it is the
    // approval the form's ticked box gives, which asks for the proof too.
    ("POST", "/api/quick-execs/{id}/activate"),
    // The same act for several lines the human read at once: one proof for the
    // whole list (KT-2212, round 6).
    ("POST", "/api/quick-execs/activate-batch"),
    // The panel Approve is the gate a repository-held Quick Exec (or workflow,
    // skill, …) passes before Kronn runs it: the same act as an activation.
    ("POST", "/api/projects/{id}/repository-resources/approve"),
    // KT-2729: what this ComfyUI graph runs, on this machine or the one it names.
    ("POST", "/api/media/workflows/{id}/approve"),
    // KT-2353 — « Publier N PR »: the room's branches leave the machine, with
    // each project's credentials, and a request opens on the forge.
    ("POST", "/api/discussions/{id}/publication/publish"),
    // KT-2580 — an export written with the masked values its owner keeps. The
    // path stands for the content and the values shown, so a grant does too.
    ("POST", "/api/exports/{approval}/kept"),
];

/// The route the owner may release from the strong confirmation with
/// `server.lane_seeds_strong_confirm = false` (Settings › Worktrees, default on).
/// Changing that setting is a `POST /api/config/server`, which always asks.
pub const LANE_SEEDS_ROUTE: (&str, &str) = ("PUT", "/api/projects/{id}/lane-seeds");

/// Whether this call is the one the `lane_seeds_strong_confirm` setting governs.
pub fn is_lane_seeds_save(method: &str, pattern: &str) -> bool {
    method.eq_ignore_ascii_case(LANE_SEEDS_ROUTE.0) && pattern == LANE_SEEDS_ROUTE.1
}

/// The deletions that ask for the proof (owner decision, 28/10): an
/// irreversible loss of value. A project; a plugin or a connection together with
/// its credentials; a stored provider API key; a set-aside `config.toml.corrupt.<ts>` (KT-1594). Every other `DELETE` is an
/// everyday deletion (a message, a discussion, a task, a workflow, a page, a
/// Quick Prompt, a Quick Exec, a skill, …) and goes through: it stays behind the
/// destructive gate of `auth_allows` (local or token), which this does not touch.
pub const SENSITIVE_DELETES: &[&str] = &[
    "/api/projects/{id}",
    "/api/mcps/configs/{id}",
    "/api/external-api/connections/{id}",
    "/api/config/api-keys/{id}",
    // A kept config.toml that may hold the last copy of a credential or a key.
    "/api/config/recovery/set-aside-files/{name}",
];

/// Routes where the handler decides, because only part of the calls matter:
/// a bundle export with values, a base URL or endpoint that changes, a Quick
/// Exec saved with the human approval, a widening of a project's validations
/// or of a plugin's reach.
/// An agent install asks on every call, but only once its prerequisite is
/// found. A bridge-token request on any of them is still proven by the gate.
pub const CONDITIONAL: &[(&str, &str)] = &[
    ("POST", "/api/mcps/bundles/export"),
    ("PUT", "/api/mcps/custom/{server_id}"),
    ("PUT", "/api/external-api/connections/{id}"),
    ("POST", "/api/quick-execs"),
    ("PUT", "/api/quick-execs/{id}"),
    // A human's save that gives a step its approval (a new one, or one that
    // replaces a trust level's mark) is the approval `/activate` gives a Quick
    // Exec (KT-2212 rounds 15-17); any other workflow save asks nothing.
    ("PUT", "/api/workflows/{id}"),
    ("PATCH", "/api/workflows/{id}/step"),
    // So does a human's new workflow, or wizard bundle, with an approved step
    // (KT-2212 round 17).
    ("POST", "/api/workflows"),
    ("POST", "/api/workflows/bundle/human"),
    // KT-2152 — the review's shown lines across workflows, one proof for the
    // list, asked once the handler finds the list still the one shown.
    ("POST", "/api/workflows/approve-lines"),
    // A holder renewing its own grant asks nothing; an administering rotation
    // hands back another grant's secret, which is a mint (KT-1534).
    ("POST", "/api/human-credentials/rotate"),
    // Opening the host to a project's validations asks; a strict lowering, which
    // the handler proves against the stored value, does not (KT-2332).
    ("PUT", "/api/projects/{id}/validations-access"),
    // Installing an agent CLI always asks, after its prerequisite is checked, so
    // no code is spent on an install that cannot run (KT-2332).
    ("POST", "/api/agents/install"),
    ("POST", "/api/mcps/playwright/install-browser"),
    // A plugin's credential reaching more projects, discussions or CLI files
    // asks; a save the handler proves narrower or unchanged does not (KT-2342).
    // So does a launch only a human may approve, changed (KT-2355).
    ("PATCH", "/api/mcps/configs/{id}"),
    // Linking a plugin to a project its stored links lack asks (KT-2342).
    ("PATCH", "/api/mcps/configs/{id}/projects"),
    // Letting more agents, or more paths, through a credentialed API asks (KT-2342).
    ("PUT", "/api/mcps/servers/{server_id}/access-policy"),
    // A new project linked to existing plugins asks; one with none does not (KT-2342).
    ("POST", "/api/projects/bootstrap"),
    // KT-2355: a launch only a human may approve asks wherever it is written,
    // and the proven write approves it: an import whose consent applies
    // arguments, a creation or a host adoption off the catalogue's own launch,
    // and the approval of a launch nobody approved yet.
    ("POST", "/api/mcps/bundles/import"),
    ("POST", "/api/mcps/configs"),
    ("POST", "/api/mcps/host-discovery/adopt"),
    ("POST", "/api/mcps/configs/{id}/approve-launch"),
    // KT-2369 (owner decision D19) — each grant of access to another Kronn: a
    // pairing code handed out, a contact added, a discussion shared, rooms given
    // back to a contact paired again. The handler checks the request first and
    // asks for the code before it writes, so a refused grant spends none
    // (KT-2342's pattern); a bridge token is refused on them, code or not
    // (`bridge_token::CONTACT_GRANT_ROUTES`). Taking access back and the peer's
    // own half of a pairing stay open.
    ("POST", "/api/contacts/pairing-offer"),
    ("POST", "/api/contacts"),
    ("POST", "/api/discussions/{id}/share"),
    ("POST", "/api/contacts/{id}/give-back"),
    ("POST", "/api/contacts/{id}/chat"),
];

/// Routes that stay open on purpose, though `is_destructive` lists them:
/// - the trust routes ask for the proof themselves (`api::trust`), and take the
///   same code, so asking twice would spend two codes for one action;
/// - the old per-agent full-access switch is a trust write (KT-2103): it asks
///   the proof the same way, refused with no enrolment;
/// - a restore carries the recovery passphrase, its own proof;
/// - starting a new key is for a key that is lost, so the seed that would be
///   checked is lost with it.
pub const OWN_PROOF: &[(&str, &str)] = &[
    ("POST", "/api/config/agent-access"),
    ("POST", "/api/config/recovery/restore"),
    ("POST", "/api/config/recovery/start-new-key"),
];

/// The protection of a route, by its method and its matched pattern.
pub fn protection(method: &str, pattern: &str) -> Protection {
    // A HEAD runs the GET handler (the body is dropped after the work is done).
    let method = if method.eq_ignore_ascii_case("HEAD") {
        "GET"
    } else {
        method
    };
    let is = |list: &[(&str, &str)]| {
        list.iter()
            .any(|(m, p)| m.eq_ignore_ascii_case(method) && *p == pattern)
    };
    if pattern == "/api/trust" || pattern.starts_with("/api/trust/") || is(OWN_PROOF) {
        return Protection::Open;
    }
    if is(CONDITIONAL) {
        return Protection::Conditional;
    }
    if method.eq_ignore_ascii_case("DELETE") {
        // An explicit list, not "every DELETE": see `SENSITIVE_DELETES`.
        return if SENSITIVE_DELETES.contains(&pattern) {
            Protection::Always
        } else {
            Protection::Open
        };
    }
    // An explicit list too: a route that `is_destructive` gates, and that is not
    // in `ALWAYS`, is everyday maintenance (a log purge, a quota rearm, …) and
    // keeps only its local-or-token gate. The tests classify each one on purpose.
    if is(ALWAYS) {
        Protection::Always
    } else {
        Protection::Open
    }
}

/// `METHOD /pattern`, as a proof is bound to it and the journal names it.
pub fn route_label(method: &str, pattern: &str) -> String {
    format!("{} {}", method.to_ascii_uppercase(), pattern)
}

/// The object of a call: the values of the pattern's `{…}` segments, in order
/// (`-` when it has none), read from the concrete path.
pub fn object_of(pattern: &str, path: &str) -> String {
    let values: Vec<&str> = pattern
        .split('/')
        .zip(path.split('/'))
        .filter(|(pattern, _)| pattern.starts_with('{') && pattern.ends_with('}'))
        .map(|(_, value)| value)
        .collect();
    if values.is_empty() {
        "-".to_owned()
    } else {
        values.join("/")
    }
}

/// The code a JSON body carries in [`BODY_FIELD`], if any.
pub fn body_code(bytes: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()?
        .get(BODY_FIELD)?
        .as_str()
        .map(|code| code.trim().to_owned())
        .filter(|code| !code.is_empty())
}

#[derive(Debug)]
struct Grant {
    target: String,
    expires: u64,
}

/// What a grant is bound to: the method and the concrete path of the one call
/// (`DELETE /api/projects/p1`), so it names the route and the object at once.
pub fn target_of(method: &str, path: &str) -> String {
    format!("{} {}", method.to_ascii_uppercase(), path)
}

fn grants() -> &'static Mutex<HashMap<String, Grant>> {
    static GRANTS: std::sync::OnceLock<Mutex<HashMap<String, Grant>>> = std::sync::OnceLock::new();
    GRANTS.get_or_init(Default::default)
}

/// A grant for one call ([`target_of`]), valid for [`GRANT_TTL_SECS`] from
/// `now`. It lives in memory only: a restart ends every grant.
pub fn mint(target: &str, now: u64) -> String {
    let mut bytes = [0u8; 24];
    crate::core::crypto::fill_random(&mut bytes);
    let token = format!(
        "{GRANT_PREFIX}{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let mut all = grants().lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, grant| grant.expires > now);
    while all.len() >= MAX_GRANTS {
        let Some(oldest) = all
            .iter()
            .min_by_key(|(_, grant)| grant.expires)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        all.remove(&oldest);
    }
    all.insert(
        token.clone(),
        Grant {
            target: target.to_owned(),
            expires: now + GRANT_TTL_SECS,
        },
    );
    token
}

/// Spend a grant on the call `target`. A grant is removed by the first attempt
/// that names it, whatever its binding: one presented on another call is burnt,
/// not kept for a second try.
pub fn consume(token: &str, target: &str, now: u64) -> bool {
    let mut all = grants().lock().unwrap_or_else(|p| p.into_inner());
    match all.remove(token.trim()) {
        Some(grant) => grant.expires > now && grant.target == target,
        None => false,
    }
}

/// A path as the file system would resolve it, without needing it to exist. A
/// relative path starts from the working directory; the file system resolves
/// the deepest existing ancestor as written, so a `..` after a symlink climbs
/// from its target; a dangling symlink is followed to its target; only the
/// missing tail is folded.
fn resolved(path: &Path) -> PathBuf {
    resolved_following(path, 40)
}

fn resolved_following(path: &Path, links: u8) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut tail = Vec::new();
    let mut head = absolute.as_path();
    loop {
        if let Ok(real) = head.canonicalize() {
            let climbs = tail.contains(&Component::ParentDir);
            let path = folded(real, tail.into_iter().rev());
            // A `..` in the missing tail can land back on existing folders and
            // links (Windows folds `missing\..` before it looks): resolve those.
            return if climbs && links > 0 {
                resolved_following(&path, links - 1)
            } else {
                path
            };
        }
        if let (Some(target), Some(parent), true) =
            (std::fs::read_link(head).ok(), head.parent(), links > 0)
        {
            let next = tail
                .into_iter()
                .rev()
                .fold(parent.join(target), |acc, part| acc.join(part));
            return resolved_following(&next, links - 1);
        }
        match (head.components().next_back(), head.parent()) {
            (Some(last), Some(parent)) => {
                tail.push(last);
                head = parent;
            }
            _ => return folded(PathBuf::new(), absolute.components()),
        }
    }
}

fn folded<'a>(mut path: PathBuf, parts: impl Iterator<Item = Component<'a>>) -> PathBuf {
    for part in parts {
        match part {
            Component::ParentDir => {
                path.pop();
            }
            Component::CurDir => {}
            other => path.push(other.as_os_str()),
        }
    }
    path
}

/// Whether `path` is the data directory, inside it, or contains it. A project
/// there would let project commands read the vault (KT-1496), so it is refused
/// whatever the enrolment.
pub fn overlaps_data_dir(path: &Path, data_dir: &Path) -> bool {
    let (path, data) = (resolved(path), resolved(data_dir));
    path.starts_with(&data) || data.starts_with(&path)
}
