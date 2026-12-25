//! Which files an ACP agent may read: versioned environment templates yes, real
//! secret files no.
//!
//! A `.env.dist` (like `.env.example`, `.env.sample`, `.env.template`) is a
//! template committed on purpose: variable names and placeholder values, no
//! secret. A `.env`, `.env.local` or a key file is the real thing. Both sit under
//! the same `*.env.*` glob, so a runtime that guards environment files by glob
//! alone refuses the two alike (OpenCode does: `read` on `*.env.*` is `ask`).
//!
//! Two places apply this rule, for two kinds of runtime:
//! - the permission broker for a runtime that reports the
//!   path of a read it asks about;
//! - [`opencode_config_content`], handed to OpenCode at spawn, because OpenCode
//!   asks about a `read` WITHOUT its path — the broker sees "a read" and nothing
//!   else, so the decision has to be made inside OpenCode, by pattern.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Suffixes that make an environment file a template.
pub const TEMPLATE_SUFFIXES: [&str; 4] = ["dist", "example", "sample", "template"];

/// What an environment file name says about its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvFile {
    /// A versioned template: names and placeholders, no secret.
    Template,
    /// The real file, or anything Kronn cannot prove is a template.
    Secret,
}

/// Classify a bare file name. `None` when it is not an environment file at all.
pub(crate) fn classify_env_file(name: &str) -> Option<EnvFile> {
    let name = name.to_ascii_lowercase();
    // `.envrc` (direnv) and `.env.*` both start with `.env`; `prod.env` only ends
    // with it. All of them hold variables.
    if !(name.starts_with(".env") || name.ends_with(".env") || name.contains(".env.")) {
        return None;
    }
    let template = name.contains(".env.")
        && name
            .rsplit('.')
            .next()
            .is_some_and(|suffix| TEMPLATE_SUFFIXES.contains(&suffix));
    Some(if template {
        EnvFile::Template
    } else {
        EnvFile::Secret
    })
}

/// True when reading `path` could disclose a secret: a real environment file or a
/// key / credential file. A versioned environment template never is.
pub fn is_secret_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if let Some(kind) = classify_env_file(name) {
        return kind == EnvFile::Secret;
    }
    let name = name.to_ascii_lowercase();
    name.ends_with(".pem")
        || name.ends_with(".key")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || name.ends_with(".p12")
        || name.ends_with(".pfx")
        || name == ".netrc"
        || name == ".npmrc"
        || name == ".pgpass"
        || name == "credentials"
        || name == "credentials.json"
        || KRONN_SECRET_NAMES.contains(&name.as_str())
        || (name == "config.toml" && in_kronn_data_dir(path))
        || path.components().any(|component| {
            // In any letter case, like the file names above (RED-R4-3).
            matches!(component, Component::Normal(part)
                if part.eq_ignore_ascii_case(".ssh") || part.eq_ignore_ascii_case(".aws"))
        })
        || path
            .components()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|pair| {
                matches!(pair, [Component::Normal(a), Component::Normal(b)] if a.eq_ignore_ascii_case(".kronn") && b.eq_ignore_ascii_case("backups"))
            })
}

/// [`is_secret_file`] for a path a reader is about to FOLLOW: the written path, or
/// anything it passes through once symlinks are followed. A link `key-view.txt ->
/// .ssh/review-key` is as secret as its target. A path that does not resolve
/// (missing, dangling) has nothing to read and is judged by the names it walks.
///
/// Every name counts, at every level: the walk goes component by component and
/// name-checks each prefix as the OS would reach it, following each link (file or
/// directory) it meets. `.env -> settings-data` is secret by its written name
/// although its target is ordinary; `view.txt -> .env -> settings-data` by the name
/// in the middle of the chain; `keys/review-key` with `keys -> .ssh -> vault` by
/// the `.ssh` the directory chain passes through, although the canonical path
/// (`vault/review-key`) no longer says so.
pub fn is_secret_path(path: &Path) -> bool {
    secret_walk(path, &is_secret_file)
}

/// [`is_secret_path`] for a path in the root `base`: the folders `base` sits in
/// never count (a project under `~/credentials`); its own name and every name
/// below it do (a root that is `.ssh` holds nothing to show). A name reached out
/// of `base` through a link is judged on its whole path.
pub fn is_secret_path_below(base: &Path, path: &Path) -> bool {
    let canonical = std::fs::canonicalize(base).ok();
    let bases: Vec<&Path> = std::iter::once(base).chain(canonical.as_deref()).collect();
    let judge = |walked: &Path| {
        if let Some(below) = bases.iter().find_map(|base| {
            walked
                .starts_with(base)
                .then(|| walked.strip_prefix(base.parent().unwrap_or(base)).ok())
                .flatten()
        }) {
            return is_secret_file(below);
        }
        !bases.iter().any(|base| base.starts_with(walked)) && is_secret_file(walked)
    };
    secret_walk(path, &judge)
}

fn secret_walk(path: &Path, is_secret_file: &dyn Fn(&Path) -> bool) -> bool {
    if is_secret_file(path) {
        return true;
    }
    let mut pending: VecDeque<Step> = steps(path).collect();
    let mut walked = PathBuf::new();
    let mut hops = 0;
    while let Some(step) = pending.pop_front() {
        match step {
            Step::Prefix(_) | Step::RootDir(_) => walked = reroot(walked, &step),
            Step::Up => {
                walked.pop();
            }
            Step::Name(name) => {
                walked.push(name);
                if is_secret_file(&walked) {
                    return true;
                }
                let Ok(target) = std::fs::read_link(&walked) else {
                    continue;
                };
                hops += 1;
                if hops > MAX_LINK_HOPS {
                    // A loop, or a chain too deep to trust: refuse to read it.
                    return true;
                }
                walked.pop();
                for step in steps(&target).collect::<Vec<_>>().into_iter().rev() {
                    pending.push_front(step);
                }
            }
        }
    }
    std::fs::canonicalize(path)
        .ok()
        .is_some_and(|resolved| is_secret_file(&resolved))
}

/// Cap on the links followed to name-check a path (loops included).
const MAX_LINK_HOPS: usize = 40;

/// One step of the walk [`is_secret_path`] makes.
enum Step {
    /// A Windows drive or UNC share (`D:`, `\\host\share`); never produced on Unix.
    Prefix(OsString),
    /// The root separator, which follows the prefix on Windows.
    RootDir(OsString),
    Up,
    Name(OsString),
}

/// Where the walk stands after a root step. A prefix starts over; the root
/// separator keeps the drive or share the walk is on (`D:` + `\` is `D:\`, not
/// `\`), which `PathBuf::push` does for a prefix-less root.
fn reroot(walked: PathBuf, step: &Step) -> PathBuf {
    match step {
        Step::Prefix(prefix) => PathBuf::from(prefix),
        Step::RootDir(root) => {
            let mut rooted = walked;
            rooted.push(root);
            rooted
        }
        Step::Up | Step::Name(_) => walked,
    }
}

fn steps(path: &Path) -> impl Iterator<Item = Step> + '_ {
    path.components().filter_map(|component| match component {
        Component::Prefix(_) => Some(Step::Prefix(component.as_os_str().to_os_string())),
        Component::RootDir => Some(Step::RootDir(component.as_os_str().to_os_string())),
        Component::CurDir => None,
        Component::ParentDir => Some(Step::Up),
        Component::Normal(name) => Some(Step::Name(name.to_os_string())),
    })
}

/// Files Kronn itself writes that hold the encryption key, credentials or
/// decrypted MCP environments.
const KRONN_SECRET_NAMES: [&str; 10] = [
    "encryption_key",
    // The recovery passphrase wrap of the key (KT-1495). The `.key` suffix
    // already matched it by luck; the name is listed so a rename of the rule
    // cannot drop it.
    "recovery.key",
    "human-admin-secret",
    // The TOTP seed and recovery digests of the strong confirmation (KT-1492).
    "trust-proof.json",
    "secrets.toml",
    ".mcp.json",
    "kronn.db",
    "kronn.db-wal",
    "kronn.db-shm",
    "kronn.db-journal",
];

/// `config.toml` is an ordinary project name; it is a secret only as Kronn's
/// own config (it holds provider keys), i.e. inside the Kronn data directory.
fn in_kronn_data_dir(path: &Path) -> bool {
    if let Ok(dir) = crate::core::data_dir::config_dir() {
        if path.starts_with(&dir) {
            return true;
        }
    }
    path.parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "kronn" || name == "com.kronn.kronn")
}

/// The inline OpenCode configuration Kronn starts `opencode acp` with
/// (`OPENCODE_CONFIG_CONTENT`, merged after the user's and the project's own
/// configuration). It carries two things:
///
/// - `permission.read`: the real environment files are DENIED, the templates
///   ALLOWED. OpenCode evaluates the last matching rule, so the allows come after
///   the `*.env.*` deny. A denial is not a question put to Kronn: OpenCode hands
///   the agent an error as the tool's answer and the turn goes on.
/// - `experimental.continue_loop_on_deny`: a refusal the broker gives to a
///   question OpenCode DID ask (a path outside the project, say) used to end the
///   turn (`RejectedError` stops the session loop unless this is set), so one
///   refused read aborted the whole audit step. With it the agent reads the
///   refusal as the tool's answer and carries on.
pub fn opencode_config_content() -> String {
    let mut read = String::from(r#""*.env":"deny","*.env.*":"deny""#);
    for suffix in TEMPLATE_SUFFIXES {
        read.push_str(&format!(
            r#","*.env.{suffix}":"allow","*.env.*.{suffix}":"allow""#
        ));
    }
    format!(
        r#"{{"permission":{{"read":{{{read}}}}},"experimental":{{"continue_loop_on_deny":true}}}}"#
    )
}

/// The inline configuration OpenCode starts with, or `None` to leave the
/// operator's own untouched. OpenCode runs only at Accès complet (KT-2451,
/// `runner::runs_only_at_full_access`): this policy is no confinement.
pub fn opencode_full_access_config(operator: Option<&str>) -> Option<String> {
    operator.is_none().then(opencode_config_content)
}

// Out of `full-tests`: the CI portability jobs (Windows, macOS) run it.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn secret(path: &str) -> bool {
        is_secret_file(Path::new(path))
    }

    #[test]
    fn versioned_environment_templates_are_not_secrets() {
        for name in [
            ".env.dist",
            ".env.example",
            ".env.sample",
            ".env.template",
            ".env.local.dist",
            ".env.production.example",
            "config/.env.dist",
            ".ENV.DIST",
        ] {
            assert_eq!(
                classify_env_file(name.rsplit('/').next().unwrap()),
                Some(EnvFile::Template),
                "{name}"
            );
            assert!(!secret(name), "{name} is a template");
        }
    }

    #[test]
    fn real_environment_files_and_keys_are_secrets() {
        for name in [
            ".env",
            ".env.local",
            ".env.production",
            ".env.dist.local",
            "prod.env",
            ".envrc",
            "config/.env",
            "server.pem",
            "tls/private.key",
            "id_rsa",
            "id_ed25519.pub",
            "id_ecdsa",
            "id_ecdsa.pub",
            "id_dsa",
            "certs/client.p12",
            "certs/CLIENT.PFX",
            "home/.netrc",
            "repo/.npmrc",
            "home/.pgpass",
            "credentials.json",
            ".aws/config",
            "home/.ssh/known_hosts",
        ] {
            assert!(secret(name), "{name} must stay refused");
        }
    }

    #[test]
    fn kronn_key_config_db_and_mcp_files_are_secrets() {
        for name in [
            "/home/u/.config/kronn/encryption_key",
            "/home/u/.config/kronn/config.toml",
            "/Users/u/Library/Application Support/com.kronn.kronn/config.toml",
            "/data/human-admin-secret",
            "/data/recovery.key",
            "/data/trust-proof.json",
            "/data/secrets.toml",
            "/data/kronn.db",
            "/data/kronn.db-wal",
            "repo/.mcp.json",
            "repo/.kronn/backups/mcp-configs/x.backup",
            // Any letter case, as a case-insensitive volume names the same folder.
            "repo/.KRONN/Backups/mcp-configs/x.backup",
        ] {
            assert!(secret(name), "{name} must be refused");
        }
    }

    #[test]
    fn an_ordinary_project_config_toml_stays_readable() {
        for name in [
            "repo/config.toml",
            "repo/.cargo/config.toml",
            "repo/backups/notes.md",
        ] {
            assert!(!secret(name), "{name}");
        }
    }

    #[test]
    fn ordinary_files_are_not_secrets() {
        for name in [
            "README.md",
            "src/main.rs",
            "docs/environment.md",
            "env.example",
            "keys.md",
        ] {
            assert!(!secret(name), "{name}");
        }
    }

    #[test]
    fn the_opencode_config_denies_real_env_files_and_allows_templates_in_that_order() {
        let content = opencode_config_content();
        let parsed: Value = serde_json::from_str(&content).expect("valid JSON");
        assert_eq!(parsed["experimental"]["continue_loop_on_deny"], true);
        assert_eq!(parsed["permission"]["read"]["*.env"], "deny");
        assert_eq!(parsed["permission"]["read"]["*.env.*"], "deny");
        for suffix in TEMPLATE_SUFFIXES {
            assert_eq!(
                parsed["permission"]["read"][format!("*.env.{suffix}")],
                "allow"
            );
            assert_eq!(
                parsed["permission"]["read"][format!("*.env.*.{suffix}")],
                "allow"
            );
        }
        // OpenCode honours the LAST matching rule, in the order written: every
        // allow has to come after the `*.env.*` deny it carves an exception from.
        let deny = content.find(r#""*.env.*":"deny""#).unwrap();
        for suffix in TEMPLATE_SUFFIXES {
            assert!(
                content
                    .find(&format!(r#""*.env.{suffix}":"allow""#))
                    .unwrap()
                    > deny
            );
            assert!(
                content
                    .find(&format!(r#""*.env.*.{suffix}":"allow""#))
                    .unwrap()
                    > deny
            );
        }
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_symlink_to_a_secret_file_is_a_secret_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::write(root.join(".ssh/review-key"), "synthetic\n").unwrap();
        std::fs::write(root.join("notes.txt"), "plain\n").unwrap();
        std::os::unix::fs::symlink(".ssh/review-key", root.join("key-view.txt")).unwrap();
        std::os::unix::fs::symlink(".ssh", root.join("keys")).unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("notes-link.txt")).unwrap();
        std::os::unix::fs::symlink("gone", root.join("dangling.txt")).unwrap();
        // The written name says nothing; the target does.
        assert!(!is_secret_file(&root.join("key-view.txt")));
        assert!(is_secret_path(&root.join("key-view.txt")));
        assert!(is_secret_path(&root.join("keys/review-key")));
        assert!(is_secret_path(&root.join(".ssh/review-key")));
        assert!(!is_secret_path(&root.join("notes-link.txt")));
        assert!(!is_secret_path(&root.join("dangling.txt")));
        assert!(!is_secret_path(&root.join("missing.txt")));
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_secret_written_name_is_a_secret_path_whatever_it_resolves_to() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::write(root.join("settings-data"), "plain\n").unwrap();
        std::os::unix::fs::symlink("settings-data", root.join(".env")).unwrap();
        std::os::unix::fs::symlink("../settings-data", root.join(".ssh/settings-view")).unwrap();
        std::os::unix::fs::symlink(".env", root.join("view.txt")).unwrap();
        assert!(is_secret_path(&root.join(".env")));
        assert!(is_secret_path(&root.join(".ssh/settings-view")));
        // A chain keeps the names it passes through.
        assert!(is_secret_path(&root.join("view.txt")));
        assert!(!is_secret_path(&root.join("settings-data")));
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn chain_directory_component_keeps_secret_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("vault")).unwrap();
        std::fs::write(root.join("vault/review-key"), "synthetic\n").unwrap();
        std::fs::create_dir_all(root.join("plain")).unwrap();
        std::fs::write(root.join("plain/notes.txt"), "plain\n").unwrap();
        std::os::unix::fs::symlink("vault", root.join(".ssh")).unwrap();
        std::os::unix::fs::symlink(".ssh", root.join("keys")).unwrap();
        std::os::unix::fs::symlink("keys", root.join("shortcut")).unwrap();
        std::os::unix::fs::symlink("plain", root.join("docs-view")).unwrap();
        std::os::unix::fs::symlink("../keys", root.join("plain/back")).unwrap();
        std::os::unix::fs::symlink("loop-b", root.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", root.join("loop-b")).unwrap();
        // The canonical target has lost the `.ssh` name.
        let canonical = std::fs::canonicalize(root.join("keys/review-key")).unwrap();
        assert!(!is_secret_file(&canonical));
        assert!(is_secret_path(&root.join("keys/review-key")));
        assert!(is_secret_path(&root.join("shortcut/review-key")));
        assert!(is_secret_path(&root.join("docs-view/back/review-key")));
        assert!(is_secret_path(&root.join("plain/../keys/review-key")));
        assert!(is_secret_path(&root.join("loop-a/x")));
        assert!(!is_secret_path(&root.join("docs-view/notes.txt")));
        assert!(!is_secret_path(&root.join("plain/notes.txt")));
    }

    /// The walk's starting point for `path`: its root steps composed in order.
    fn walked_root(path: &Path) -> PathBuf {
        steps(path)
            .filter(|step| matches!(step, Step::Prefix(_) | Step::RootDir(_)))
            .fold(PathBuf::new(), |walked, step| reroot(walked, &step))
    }

    #[test]
    fn a_root_step_replaces_a_relative_walk_and_a_prefix_starts_over() {
        let rooted = reroot(
            PathBuf::from("repo/keys"),
            &Step::RootDir(OsString::from(std::path::MAIN_SEPARATOR_STR)),
        );
        assert_eq!(rooted, PathBuf::from(std::path::MAIN_SEPARATOR_STR));
        let restarted = reroot(
            PathBuf::from("repo/keys"),
            &Step::Prefix(OsString::from("D:")),
        );
        assert_eq!(restarted, PathBuf::from("D:"));
        let kept = reroot(PathBuf::from("repo"), &Step::Up);
        assert_eq!(kept, PathBuf::from("repo"));
    }

    #[cfg(unix)] // asserts the POSIX root `/` as the walk origin
    #[test]
    fn a_unix_absolute_path_walks_from_the_root() {
        assert_eq!(walked_root(Path::new("/repo/keys/key")), PathBuf::from("/"));
        assert_eq!(walked_root(Path::new("repo/keys/key")), PathBuf::new());
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_drive_or_share_survives_the_root_dir() {
        assert_eq!(
            walked_root(Path::new(r"D:\repo\keys\key")),
            PathBuf::from(r"D:\")
        );
        assert_eq!(
            walked_root(Path::new(r"\\host\share\repo\key")),
            PathBuf::from(r"\\host\share\")
        );
        assert_eq!(
            walked_root(Path::new(r"\\?\D:\repo\key")),
            PathBuf::from(r"\\?\D:\")
        );
        // A link target rooted without a drive keeps the drive the walk is on.
        let on_d = reroot(
            PathBuf::from(r"D:\repo\keys"),
            &Step::RootDir(OsString::from(r"\")),
        );
        assert_eq!(on_d, PathBuf::from(r"D:\"));
    }

    #[test]
    fn the_operator_s_inline_config_is_theirs() {
        assert_eq!(opencode_full_access_config(Some("{}")), None);
        assert_eq!(
            opencode_full_access_config(None),
            Some(opencode_config_content())
        );
    }
}
