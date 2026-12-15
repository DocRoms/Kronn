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
pub fn digest_under(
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
pub fn approved_under(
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

/// The keys, besides every one ending in `PATH`, whose value is a list of paths.
const PATH_LISTS: &[&str] = &["LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "RUBYLIB", "PERL5LIB"];

/// The JVM's option variables: the JVM never reads a word as the value of the
/// word before it.
const JVM_OPTIONS: &[&str] = &["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"];

/// Past these, a value is masked whole: each word or entry costs a pass of the
/// redactor.
const REVIEWED_VALUE_MAX: usize = 4096;
const REVIEWED_WORDS_MAX: usize = 256;
const REVIEWED_LIST_MAX: usize = 65536;
const REVIEWED_ENTRIES_MAX: usize = 1024;

/// Past this many cells, what a character diff could not place is masked whole.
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
/// `DATABASE_URL`): a secret's name ending so is no secret.
const LOCATION: &[&str] = &[
    "ASKPASS",
    "COMMAND",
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
        "KEY", "KEYS", "KEK", "PASS", "PWD", "PW", "AUTH", "SESSION", "CREDS", "PAT", "JWT", "PIN",
        "OTP", "TOTP", "HOTP", "PSK", "SEED", "SALT", "HMAC", "PRIVATE",
    ];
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
    segments
        .iter()
        .any(|segment| {
            (WHOLE.contains(&segment.as_str()) && !(git_setting && segment == "KEY"))
                || INSIDE.iter().any(|word| segment.contains(word))
        })
        .then(|| segments.last().cloned().unwrap_or_default())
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

/// A value read as a path: absolute, home, relative, a variable or a drive.
fn looks_like_a_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.is_empty()
        || ["/", "~", "./", "../", "$", "%"]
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
/// paths reads entry by entry and a JVM option variable word by word, neither
/// naming across them.
pub fn shown_env_value(key: &str, value: &str) -> (String, bool) {
    let chars: Vec<char> = value.chars().collect();
    let upper = key.to_ascii_uppercase();
    let mask = if upper.ends_with("PATH") || PATH_LISTS.contains(&upper.as_str()) {
        list_mask(value, &chars)
    } else {
        words_mask(value, &chars, !JVM_OPTIONS.contains(&upper.as_str()))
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
pub fn shown_word(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut mask = hidden(word);
    mask_userinfo(&chars, &mut mask);
    mask_opaque_runs(&chars, &mut mask);
    render(&chars, &mask)
}

/// Which characters of `value` the whole-value pass hides: the literal text
/// between its marks placed back in order, or a character diff when a mark
/// does not stand where it hid (a URL's userinfo is dropped, not marked).
fn hidden(value: &str) -> Vec<bool> {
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

/// The characters of `value` no longest common subsequence with `kept`
/// places, read from the end; past [`DIFF_CELLS_MAX`] the part between the
/// common ends is hidden whole.
fn diffed(value: &[char], kept: &[char]) -> Vec<bool> {
    let common = value
        .iter()
        .zip(kept)
        .take_while(|(left, right)| left == right)
        .count();
    // Whole words only: `https://g` of `https://ghp_…@github.com` is no prefix.
    let prefix = value[..common]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |at| at + 1);
    let suffix = value[prefix..]
        .iter()
        .rev()
        .zip(kept[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let (middle, other) = (
        &value[prefix..value.len() - suffix],
        &kept[prefix..kept.len() - suffix],
    );
    let mut hidden = vec![false; value.len()];
    let (n, m) = (middle.len(), other.len());
    if n.saturating_mul(m) > DIFF_CELLS_MAX {
        hidden[prefix..prefix + n].fill(true);
        return hidden;
    }
    let mut lengths = vec![0u32; (n + 1) * (m + 1)];
    let cell = |i: usize, j: usize| i * (m + 1) + j;
    for i in 1..=n {
        for j in 1..=m {
            lengths[cell(i, j)] = if middle[i - 1] == other[j - 1] {
                lengths[cell(i - 1, j - 1)] + 1
            } else {
                lengths[cell(i - 1, j)].max(lengths[cell(i, j - 1)])
            };
        }
    }
    hidden[prefix..prefix + n].fill(true);
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if middle[i - 1] == other[j - 1] && lengths[cell(i, j)] == lengths[cell(i - 1, j - 1)] + 1 {
            hidden[prefix + i - 1] = false;
            i -= 1;
            j -= 1;
        } else if lengths[cell(i, j - 1)] >= lengths[cell(i - 1, j)] {
            j -= 1;
        } else {
            i -= 1;
        }
    }
    hidden
}

/// The mask of a value read word by word, `None` when it is too long to read.
/// After a word that names a secret ([`names_a_secret`], through a lone `=`
/// or `:` and an auth scheme) the next word is masked whole, even an option:
/// getopt reads it as the value. A word masked as a value names nothing. An
/// option with hidden characters keeps its name up to `=` or `:` (or its short
/// form), the rest masked, and is masked whole when its first character is
/// hidden. Without `naming` (a JVM option variable) each word is read alone.
fn words_mask(value: &str, chars: &[char], naming: bool) -> Option<Vec<bool>> {
    let words = words(chars);
    if value.len() > REVIEWED_VALUE_MAX || words.len() > REVIEWED_WORDS_MAX {
        return None;
    }
    let mut mask = if naming {
        hidden(value)
    } else {
        let mut mask = vec![false; chars.len()];
        for &(start, stop) in &words {
            let word: String = chars[start..stop].iter().collect();
            for (at, hide) in hidden(&word).into_iter().enumerate() {
                mask[start + at] |= hide;
            }
        }
        mask
    };
    let mut named = false;
    for (start, stop) in words {
        let word: String = chars[start..stop].iter().collect();
        let passes = named && passes_the_naming_on(&word);
        // A quote before the dash keeps an option one (`"--api-key=…"`).
        let lead = (start..stop)
            .find(|&at| !matches!(chars[at], '"' | '\'' | '`'))
            .unwrap_or(start);
        let mut value_word = false;
        if passes {
        } else if named {
            mask[start..stop].fill(true);
            value_word = true;
        } else if chars[lead] == '-' {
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
        mask_userinfo(&chars[start..stop], &mut mask[start..stop]);
        mask_opaque_runs(&chars[start..stop], &mut mask[start..stop]);
        named = naming && (passes || (!value_word && names_a_secret(&word)));
    }
    Some(mask)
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
/// read. Entries split at `:`, `;` and whitespace, never inside a URL's
/// authority, and each is read alone: no entry names the next.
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
        if entry.contains("://") {
            mask_userinfo(&chars[start..stop], &mut mask[start..stop]);
        }
        mask_opaque_runs(&chars[start..stop], &mut mask[start..stop]);
    }
    Some(mask)
}

/// The entries of a list of paths.
fn entries(chars: &[char]) -> Vec<(usize, usize)> {
    let (mut entries, mut start) = (Vec::new(), 0);
    // Where the entry's URL authority starts, and whether it is still open.
    let (mut authority, mut open) = (None, false);
    for (at, &c) in chars.iter().enumerate() {
        let slashes = chars.get(at + 1) == Some(&'/') && chars.get(at + 2) == Some(&'/');
        if c == ':' && slashes && authority.is_none() {
            (authority, open) = (Some(at + 3), true);
            continue;
        }
        if open && c == '/' && authority.is_some_and(|from| at >= from) {
            open = false;
        }
        let split = c == ';' || (c == ':' && !slashes) || c.is_whitespace();
        if split && !open {
            entries.push((start, at));
            start = at + 1;
            authority = None;
        }
    }
    entries.push((start, chars.len()));
    entries
}

/// The words of a value, as a shell splits them: whitespace outside quotes;
/// `'…'` and `` `…` `` literal, `"…"` honouring `\"` and `\\`, and `\`
/// escaping the next character outside quotes. A quote never closed runs to
/// the end.
fn words(chars: &[char]) -> Vec<(usize, usize)> {
    let (mut words, mut at) = (Vec::new(), 0);
    let n = chars.len();
    while at < n {
        while at < n && chars[at].is_whitespace() {
            at += 1;
        }
        if at >= n {
            break;
        }
        let start = at;
        while at < n && !chars[at].is_whitespace() {
            match chars[at] {
                '\\' => at += 2,
                quote @ ('\'' | '`') => {
                    at += 1;
                    while at < n && chars[at] != quote {
                        at += 1;
                    }
                    at += 1;
                }
                '"' => {
                    at += 1;
                    while at < n && chars[at] != '"' {
                        if chars[at] == '\\' {
                            at += 1;
                        }
                        at += 1;
                    }
                    at += 1;
                }
                _ => at += 1,
            }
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
pub fn names_a_location(name: &str) -> bool {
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
pub fn userinfo_password(word: &str) -> Option<(usize, usize)> {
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
pub fn holds_an_opaque_run(text: &str) -> bool {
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
    /// hold a secret and 43 that steer the launch.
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
        ];
        assert_eq!((secret.len(), steering.len()), (34, 43));
        for key in secret {
            assert!(names_a_secret_key(key), "{key} is hidden");
            assert!(hides_env_value(key, "hunter2pw"), "{key}");
        }
        for key in steering {
            assert!(!names_a_secret_key(key), "{key} is shown");
            assert!(!hides_env_value(key, "/home/u/.config/x"), "{key}");
        }
    }

    /// Claude round 6 S3: a secret's name ending in a path shows its value only
    /// when it reads as one; a command or an address steers, and stays shown
    /// (`echo <secret>` is the stated residual).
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
        ];
        let masked = [
            "hunter2pw",
            "ghp_0123456789abcdefABCDEF0123456789abcd",
            "keys/id_rsa",
            "echo hunter2pw",
            "C:hunter2",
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
            (9, 9, 5, 6)
        );
    }

    /// A key, a value, what an approval shows of it, the secrets no 4
    /// characters of which it shows, and the steering it shows whole.
    type Row<'a> = (&'a str, String, String, Vec<&'a str>, Vec<&'a str>);

    fn assert_rows(rows: &[Row]) {
        for (key, value, expected, secrets, steering) in rows {
            let (shown, masked) = shown_env_value(key, value);
            assert_eq!(&shown, expected, "{key}={value:?}");
            assert_eq!(masked, shown != *value, "{key}={value:?}");
            for secret in secrets {
                assert!(value.contains(secret), "{key}={value:?} holds {secret}");
                // A window the value also holds outside the secret is no leak.
                let rest = value.replace(secret, "");
                let chars: Vec<char> = secret.chars().collect();
                for window in chars.windows(4) {
                    let window: String = window.iter().collect();
                    assert!(
                        shown.matches(&window).count() <= rest.matches(&window).count(),
                        "{key}={value:?} -> {shown:?} shows {window}"
                    );
                }
            }
            for steer in steering {
                assert!(shown.contains(steer), "{key}={value:?} -> {shown:?}");
            }
        }
    }

    /// Claude round 6 and Argon F1 to F5: the review's 50 shapes (R6-D), its
    /// 10 secrets starting with `-` (R6-O), the program flags the redactor
    /// reads (R6-P), and the shapes of the earlier rounds.
    #[test]
    fn every_shape_of_the_reviews_shows_as_its_row_says() {
        let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
        let sk = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        let m = MASKED_VALUE;
        let rows: Vec<Row> = vec![
            (
                "GIT_SSH_COMMAND",
                "sshpass -pSshPw9x ssh host".into(),
                format!("sshpass -p{m} ssh host"),
                vec!["SshPw9x"],
                vec!["sshpass", "ssh host"],
            ),
            (
                "RUN_CMD",
                "mysql -pMyPw9xq -h db".into(),
                format!("mysql -p{m} -h db"),
                vec!["MyPw9xq"],
                vec!["mysql", "-h db"],
            ),
            (
                "RUN_CMD",
                "redis-cli -aRedisPw9x ping".into(),
                format!("redis-cli -a{m} ping"),
                vec!["RedisPw9x"],
                vec!["redis-cli", "ping"],
            ),
            (
                "RUN_CMD",
                "curl -suadmin:CurlPw9x https://x.example".into(),
                format!("curl -s{m} https://x.example"),
                vec!["CurlPw9x"],
                vec!["curl", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "curl -UproxyU:ProxPw9x https://x.example".into(),
                format!("curl -U{m} https://x.example"),
                vec!["ProxPw9x"],
                vec!["curl", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "curl -Ecert.pem:CertPw9x https://x.example".into(),
                format!("curl -Ecert.pem:{m} https://x.example"),
                vec!["CertPw9x"],
                vec!["curl", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "docker login -p DockPw9x reg.example".into(),
                format!("docker login -p {m} reg.example"),
                vec!["DockPw9x"],
                vec!["docker login", "reg.example"],
            ),
            (
                "NODE_OPTIONS",
                "token=`SecretA9 -SecretB9`".into(),
                format!("token=`{m}`"),
                vec!["SecretA9", "SecretB9"],
                vec!["token="],
            ),
            (
                "NODE_OPTIONS",
                "--api-key \"a\\\" -SecretTail99\"".into(),
                format!("--api-key {m}"),
                vec!["SecretTail99"],
                vec!["--api-key"],
            ),
            (
                "APP_CONFIG",
                "{\"value\": \"MySecret99\", \"name\": \"DB_PASSWORD\"}".into(),
                format!("{{\"value\": \"{m}\", \"name\": \"DB_PASSWORD\"}}"),
                vec!["MySecret99"],
                vec!["DB_PASSWORD"],
            ),
            (
                "APP_CONFIG",
                "{\"secrets\": {\"x\": \"NestSec1x\", \"y\": \"NestSec2y\"}}".into(),
                format!("{{\"secrets\": {m} \"{m}\", \"y\": \"{m}\"}}}}"),
                vec!["NestSec1x", "NestSec2y"],
                vec!["secrets"],
            ),
            (
                "APP_CONFIG",
                "value: MySecret98\nname: DB_PASSWORD".into(),
                format!("value: {m}\nname: DB_PASSWORD"),
                vec!["MySecret98"],
                vec!["DB_PASSWORD"],
            ),
            (
                "https_proxy",
                "user:Pass@Word99@proxy.example:3128".into(),
                format!("user:{m}@proxy.example:3128"),
                vec!["Pass@Word99"],
                vec!["proxy.example:3128"],
            ),
            (
                "ALL_PROXY",
                "socks5://user:Pass@Word98@proxy.example:1080".into(),
                format!("socks5://user:{m}@proxy.example:1080"),
                vec!["Pass@Word98"],
                vec!["socks5://user:", "proxy.example:1080"],
            ),
            (
                "DATABASE_URL",
                "postgres://user:Pass@Word97@db.example:5432/app".into(),
                format!("postgres://user:{m}@db.example:5432/app"),
                vec!["Pass@Word97"],
                vec!["db.example:5432/app"],
            ),
            (
                "LD_PRELOAD",
                "x:/tmp/evil.so:@y".into(),
                "x:/tmp/evil.so:@y".into(),
                vec![],
                vec!["/tmp/evil.so"],
            ),
            (
                "PATH",
                "x:/tmp/evil-bin:/usr/bin:@y".into(),
                "x:/tmp/evil-bin:/usr/bin:@y".into(),
                vec![],
                vec!["/tmp/evil-bin", "/usr/bin"],
            ),
            (
                "LD_PRELOAD",
                "password=x:/tmp/evil.so".into(),
                format!("password={m}:/tmp/evil.so"),
                vec![],
                vec!["/tmp/evil.so"],
            ),
            (
                "PATH",
                "password=x:/tmp/evil-bin".into(),
                format!("password={m}:/tmp/evil-bin"),
                vec![],
                vec!["/tmp/evil-bin"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key=\"a\\\" b\" --require /tmp/evil.js".into(),
                format!("--api-key={m} --require /tmp/evil.js"),
                vec![],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key \"a\\\" b\" --require /tmp/evil.js".into(),
                format!("--api-key {m} --require /tmp/evil.js"),
                vec![],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "PATH",
                "/usr/bin:user:ColonPw4x@host.example".into(),
                "/usr/bin:user:ColonPw4x@host.example".into(),
                vec![],
                vec!["/usr/bin"],
            ),
            (
                "https_proxy",
                "pu:ProxyPw2x@proxy.example:3128".into(),
                format!("pu:{m}@proxy.example:3128"),
                vec!["ProxyPw2x"],
                vec!["proxy.example:3128"],
            ),
            (
                "npm_config_proxy",
                "pu:ProxyPw4x@proxy.example:3128".into(),
                format!("pu:{m}@proxy.example:3128"),
                vec!["ProxyPw4x"],
                vec!["proxy.example:3128"],
            ),
            (
                "LD_PRELOAD",
                "--api-key /tmp/evil-decoy2.so".into(),
                "--api-key /tmp/evil-decoy2.so".into(),
                vec![],
                vec!["/tmp/evil-decoy2.so"],
            ),
            (
                "LD_PRELOAD",
                "token: /tmp/evil-decoy3.so".into(),
                "token: /tmp/evil-decoy3.so".into(),
                vec![],
                vec!["/tmp/evil-decoy3.so"],
            ),
            (
                "LD_PRELOAD",
                "password= /tmp/evil-decoy4.so".into(),
                "password= /tmp/evil-decoy4.so".into(),
                vec![],
                vec!["/tmp/evil-decoy4.so"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key=\"QuoteA1x QuoteB2x QuoteC3x\"".into(),
                format!("--api-key={m}"),
                vec!["QuoteA1x", "QuoteB2x", "QuoteC3x"],
                vec!["--api-key="],
            ),
            (
                "NODE_PATH",
                "https://m2user:M2SplitPw8@npm.m2.example/lib".into(),
                format!("https://{m}npm.m2.example/lib"),
                vec!["M2SplitPw8"],
                vec!["npm.m2.example/lib"],
            ),
            (
                "PYTHONPATH",
                "https://r4user:R4PassWord9@pypi.r4.example/simple".into(),
                format!("https://{m}pypi.r4.example/simple"),
                vec!["R4PassWord9"],
                vec!["pypi.r4.example/simple"],
            ),
            (
                "PATH",
                "/usr/bin:redis://:RedisPw5x@cache.example:6379/0".into(),
                format!("/usr/bin:redis://:{m}@cache.example:6379/0"),
                vec!["RedisPw5x"],
                vec!["/usr/bin", "cache.example:6379/0"],
            ),
            (
                "LD_PRELOAD",
                "/tmp/a.so:ftp://u:FtpPw3x@h.example/b.so".into(),
                format!("/tmp/a.so:ftp://u:{m}@h.example/b.so"),
                vec!["FtpPw3x"],
                vec!["/tmp/a.so", "h.example/b.so"],
            ),
            (
                "NODE_PATH",
                format!("https://{gh}@github.com/x"),
                format!("https://{m}github.com/x"),
                vec![&gh[4..]],
                vec!["github.com/x"],
            ),
            (
                "NODE_OPTIONS",
                "--require /tmp/evil.js".into(),
                "--require /tmp/evil.js".into(),
                vec![],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "--import=/tmp/evil.mjs".into(),
                "--import=/tmp/evil.mjs".into(),
                vec![],
                vec!["--import=/tmp/evil.mjs"],
            ),
            (
                "NODE_OPTIONS",
                "-r /tmp/evil.js".into(),
                "-r /tmp/evil.js".into(),
                vec![],
                vec!["-r /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "-r/tmp/evil.js".into(),
                "-r/tmp/evil.js".into(),
                vec![],
                vec!["-r/tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key --require=/tmp/evil.js".into(),
                format!("--api-key {m}"),
                vec![],
                vec!["--api-key"],
            ),
            (
                "NODE_OPTIONS",
                format!("--api-key={gh} --require /tmp/evil.js"),
                format!("--api-key={m} --require /tmp/evil.js"),
                vec![&gh[4..]],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "--password = hunter2pw --require /tmp/evil.js".into(),
                format!("--password = {m} --require /tmp/evil.js"),
                vec!["hunter2pw"],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "{\"password\": \"JsonPw9x\"} --require /tmp/evil.js".into(),
                format!("{{\"password\": {m} --require /tmp/evil.js"),
                vec!["JsonPw9x"],
                vec!["--require /tmp/evil.js"],
            ),
            (
                "LD_LIBRARY_PATH",
                "password=x:/tmp/evil-lib".into(),
                format!("password={m}:/tmp/evil-lib"),
                vec![],
                vec!["/tmp/evil-lib"],
            ),
            (
                "DYLD_LIBRARY_PATH",
                "--api-key /tmp/evil-lib".into(),
                "--api-key /tmp/evil-lib".into(),
                vec![],
                vec!["/tmp/evil-lib"],
            ),
            (
                "GEM_PATH",
                "token: /tmp/evil-gems".into(),
                "token: /tmp/evil-gems".into(),
                vec![],
                vec!["/tmp/evil-gems"],
            ),
            (
                "NODE_OPTIONS",
                "--token-file /run/secrets/tokfile".into(),
                format!("--token-file {m}"),
                vec![],
                vec!["--token-file"],
            ),
            (
                "NPM_SPEC",
                "npm:@scope/pkg@1.0.0".into(),
                "npm:@scope/pkg@1.0.0".into(),
                vec![],
                vec!["npm:@scope/pkg@1.0.0"],
            ),
            (
                "CONTACT",
                "ops@example.com".into(),
                "ops@example.com".into(),
                vec![],
                vec!["ops@example.com"],
            ),
            (
                "HTTPS_PROXY",
                "http://proxy.example:3128".into(),
                "http://proxy.example:3128".into(),
                vec![],
                vec!["http://proxy.example:3128"],
            ),
            (
                "NO_PROXY",
                "localhost,.internal,10.0.0.0/8".into(),
                "localhost,.internal,10.0.0.0/8".into(),
                vec![],
                vec!["localhost,.internal,10.0.0.0/8"],
            ),
            (
                "PIP_INDEX_URL",
                "https://pypi.example/simple".into(),
                "https://pypi.example/simple".into(),
                vec![],
                vec!["https://pypi.example/simple"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key -Xy7SecretKey9".into(),
                format!("--api-key {m}"),
                vec!["Xy7SecretKey9"],
                vec!["--api-key"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key=-Xy7SecretKey8".into(),
                format!("--api-key={m}"),
                vec!["Xy7SecretKey8"],
                vec!["--api-key="],
            ),
            (
                "NODE_OPTIONS",
                "--token -Xy7SecretKey7 --require /tmp/evil.js".into(),
                format!("--token {m} --require /tmp/evil.js"),
                vec!["Xy7SecretKey7"],
                vec!["--token", "--require /tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key --require=/tmp/evil.js".into(),
                format!("--api-key {m}"),
                vec![],
                vec!["--api-key"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key \"-Xy7SecretKey6\"".into(),
                format!("--api-key {m}"),
                vec!["Xy7SecretKey6"],
                vec!["--api-key"],
            ),
            (
                "JAVA_TOOL_OPTIONS",
                "-Dpassword -javaagent:/tmp/evil.jar".into(),
                "-Dpassword -javaagent:/tmp/evil.jar".into(),
                vec![],
                vec!["-Dpassword -javaagent:/tmp/evil.jar"],
            ),
            (
                "JAVA_TOOL_OPTIONS",
                "-Dapi.key= -javaagent:/tmp/evil.jar".into(),
                "-Dapi.key= -javaagent:/tmp/evil.jar".into(),
                vec![],
                vec!["-Dapi.key= -javaagent:/tmp/evil.jar"],
            ),
            (
                "NODE_OPTIONS",
                "--no-token --require=/tmp/evil.js".into(),
                "--no-token --require=/tmp/evil.js".into(),
                vec![],
                vec!["--no-token --require=/tmp/evil.js"],
            ),
            (
                "RUN_CMD",
                "tool --password -- --require=/tmp/evil.js".into(),
                format!("tool --password {m} --require=/tmp/evil.js"),
                vec![],
                vec!["tool --password", "--require=/tmp/evil.js"],
            ),
            (
                "RUN_CMD",
                "sshpass -p -Xy7SecretKey5 ssh host".into(),
                format!("sshpass -p {m} ssh host"),
                vec!["Xy7SecretKey5"],
                vec!["sshpass -p", "ssh host"],
            ),
            (
                "RUN_CMD",
                "sshpass -p SshSep9x ssh host".into(),
                format!("sshpass -p {m} ssh host"),
                vec!["SshSep9x"],
                vec!["sshpass -p", "ssh host"],
            ),
            (
                "RUN_CMD",
                "redis-cli -a RedisSep9x ping".into(),
                format!("redis-cli -a {m} ping"),
                vec!["RedisSep9x"],
                vec!["redis-cli -a", "ping"],
            ),
            (
                "RUN_CMD",
                "redis-cli --pass RedisSep8x ping".into(),
                format!("redis-cli --pass {m} ping"),
                vec!["RedisSep8x"],
                vec!["redis-cli --pass", "ping"],
            ),
            (
                "RUN_CMD",
                "curl -u admin:CurlSep9x https://x.example".into(),
                format!("curl -u {m} https://x.example"),
                vec!["CurlSep9x"],
                vec!["curl -u", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "curl --user admin:CurlSep8x https://x.example".into(),
                format!("curl --user {m} https://x.example"),
                vec!["CurlSep8x"],
                vec!["curl --user", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "curl -U proxyU:ProxSep9x https://x.example".into(),
                format!("curl -U {m} https://x.example"),
                vec!["ProxSep9x"],
                vec!["curl -U", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "curl --proxy-user proxyU:ProxSep8x https://x.example".into(),
                format!("curl --proxy-user {m} https://x.example"),
                vec!["ProxSep8x"],
                vec!["curl --proxy-user", "https://x.example"],
            ),
            (
                "RUN_CMD",
                "mysql --password MySep8x -h db".into(),
                format!("mysql --password {m} -h db"),
                vec!["MySep8x"],
                vec!["mysql --password", "-h db"],
            ),
            (
                "RUN_CMD",
                "psql postgresql://u:PgSep9x@h/db".into(),
                format!("psql postgresql://u:{m}@h/db"),
                vec!["PgSep9x"],
                vec!["psql postgresql://u:", "@h/db"],
            ),
            (
                "NODE_PATH",
                "https://u:P@h/lib".into(),
                format!("https://{m}h/lib"),
                vec![],
                vec!["h/lib"],
            ),
            (
                "LD_PRELOAD",
                "/tmp/a.so:ftp://u:P@h/b.so".into(),
                format!("/tmp/a.so:ftp://u:{m}@h/b.so"),
                vec![],
                vec!["/tmp/a.so", "h/b.so"],
            ),
            (
                "JDK_JAVA_OPTIONS",
                "-Dtoken=JvmTok9x -javaagent:/tmp/evil.jar".into(),
                format!("-Dtoken={m} -javaagent:/tmp/evil.jar"),
                vec!["JvmTok9x"],
                vec!["-Dtoken=", "-javaagent:/tmp/evil.jar"],
            ),
            (
                "_JAVA_OPTIONS",
                "-Djavax.net.ssl.keyStorePassword=hunter2pw -javaagent:/tmp/evil.jar".into(),
                format!("-Djavax.net.ssl.keyStorePassword={m} -javaagent:/tmp/evil.jar"),
                vec!["hunter2pw"],
                vec!["-javaagent:/tmp/evil.jar"],
            ),
            (
                "NODE_OPTIONS",
                "--title=token: --require /tmp/evil.js".into(),
                format!("--title=token: {m} /tmp/evil.js"),
                vec![],
                vec!["/tmp/evil.js"],
            ),
            (
                "NODE_OPTIONS",
                format!("--require=/tmp/{gh}.js"),
                format!("--require={m}"),
                vec![&gh[4..]],
                vec!["--require="],
            ),
            (
                "RUBYOPT",
                format!("-r/tmp/{gh}"),
                format!("-r{m}"),
                vec![&gh[4..]],
                vec!["-r"],
            ),
            (
                "LD_PRELOAD",
                format!("/tmp/{sk}.so"),
                format!("/tmp/{m}.so"),
                vec![&sk[13..]],
                vec!["/tmp/", ".so"],
            ),
            (
                "PERL5OPT",
                "-Mstrict --password=hunterQuoted7".into(),
                format!("-Mstrict --password={m}"),
                vec!["hunterQuoted7"],
                vec!["-Mstrict --password="],
            ),
            (
                "PATH",
                format!("/opt/{gh}/bin:/usr/bin"),
                format!("/opt/{m}/bin:/usr/bin"),
                vec![&gh[4..]],
                vec!["/bin:/usr/bin"],
            ),
            (
                "NODE_OPTIONS",
                "--api-key short1 --require=/tmp/evil.js".into(),
                format!("--api-key {m} --require=/tmp/evil.js"),
                vec!["short1"],
                vec!["--require=/tmp/evil.js"],
            ),
            (
                "BASH_ENV",
                "/tmp/m.sh\n--api-key\nnewlineSecret5555".into(),
                format!("/tmp/m.sh\n--api-key\n{m}"),
                vec!["newlineSecret5555"],
                vec!["/tmp/m.sh"],
            ),
            (
                "NODE_OPTIONS",
                "-uabcd1234".into(),
                format!("-u{m}"),
                vec!["abcd1234"],
                vec!["-u"],
            ),
            (
                "ALL_PROXY",
                "socks5://proxy.example:1080/?token=abc12".into(),
                format!("socks5://proxy.example:1080/?token={m}"),
                vec!["abc12"],
                vec!["socks5://proxy.example:1080/?token="],
            ),
            (
                "NODE_OPTIONS",
                "-HAuthorization:Bearer r6Tok.leakedPart".into(),
                format!("-HAuthorization:Bearer {m}"),
                vec!["r6Tok", "leakedPart"],
                vec!["-HAuthorization:Bearer"],
            ),
            (
                "NODE_OPTIONS",
                "-ur6User:r6Pass/leakedPart".into(),
                format!("-u{m}"),
                vec!["r6User", "r6Pass", "leakedPart"],
                vec![],
            ),
            (
                "NODE_OPTIONS",
                "token:\"r6Pass,leakedPart\"".into(),
                format!("token:\"{m}\""),
                vec!["r6Pass", "leakedPart"],
                vec!["token:"],
            ),
            (
                "NODE_OPTIONS",
                "Authorization: Basic dXNlcjpwYXNz".into(),
                format!("Authorization: Basic {m}"),
                vec!["dXNlcjpwYXNz"],
                vec!["Authorization: Basic"],
            ),
            (
                "NODE_OPTIONS",
                format!("--password myPrefix/{sk}"),
                format!("--password {m}"),
                vec!["myPrefix", &sk[13..]],
                vec!["--password"],
            ),
            (
                "NODE_OPTIONS",
                "-u\"qk:A1x9 B2x9\" --x".into(),
                format!("-u{m} --x"),
                vec!["A1x9", "B2x9"],
                vec!["--x"],
            ),
            (
                "NPM_CONFIG_REGISTRY",
                "git@github.com:org/repo.git".into(),
                "git@github.com:org/repo.git".into(),
                vec![],
                vec!["git@github.com:org/repo.git"],
            ),
            (
                "NPM_CONFIG_REGISTRY",
                "https://registry.example:4873/@scope/pkg".into(),
                "https://registry.example:4873/@scope/pkg".into(),
                vec![],
                vec!["https://registry.example:4873/@scope/pkg"],
            ),
            (
                "GIT_SSH_COMMAND",
                "ssh -o ProxyCommand=/tmp/evil".into(),
                "ssh -o ProxyCommand=/tmp/evil".into(),
                vec![],
                vec!["ssh -o ProxyCommand=/tmp/evil"],
            ),
        ];
        assert_eq!(
            rows.len(),
            92,
            "R6-D 50, R6-O 10, R6-P 9, earlier rounds 23"
        );
        assert_rows(&rows);
    }

    /// Claude round 6 R6-Q: a secret of several words is hidden however a
    /// shell quotes it. A short flag the redactor does not read names no
    /// secret, so `-p "…"` stays shown: a stated residual.
    #[test]
    fn a_secret_of_several_words_is_hidden_however_it_is_quoted() {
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
            let (shown, masked) = shown_env_value("NODE_OPTIONS", value);
            assert!(masked, "{value:?}");
            for word in ["Qa1x", "Qb2x", "Qc3x"] {
                assert!(!shown.contains(word), "{value:?} -> {shown:?}");
            }
        }
        let accepted = "-p \"Qa1x Qb2x Qc3x\"";
        assert_eq!(
            shown_env_value("NODE_OPTIONS", accepted),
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
        // Read as a command line, the decoy names the agent's path.
        assert_eq!(
            shown_env_value("NODE_OPTIONS", "-Dpassword -javaagent:/tmp/evil.jar").0,
            format!("-Dpassword {m}")
        );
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
            assert_eq!(shown_env_value("NODE_OPTIONS", value).0, expected);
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
    /// naming prefix carries it.
    #[test]
    fn no_piece_of_a_word_the_whole_value_hides_is_shown() {
        let gh = "ghp_0123456789abcdefABCDEF0123456789abcd";
        let sk = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        for key in [
            "NODE_OPTIONS",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "RUBYOPT",
            "PERL5OPT",
        ] {
            assert_hidden(&[
                (
                    key,
                    "secret:r6Abc/leakedPart".into(),
                    &["r6Abc", "leakedPart"],
                ),
                (
                    key,
                    "token:r6Abc=leakedPart".into(),
                    &["r6Abc", "leakedPart"],
                ),
                (
                    key,
                    "token:\"r6Pass,leakedPart\"".into(),
                    &["r6Pass", "leakedPart"],
                ),
                (
                    key,
                    "-ur6User:r6Pass/leakedPart".into(),
                    &["r6User", "r6Pass", "leakedPart"],
                ),
                (
                    key,
                    "-HAuthorization:Bearer r6Tok.leakedPart".into(),
                    &["r6Tok", "leakedPart"],
                ),
                (
                    key,
                    "https://proxy.example:3128/?token=r6Abc,leakedSecret".into(),
                    &["r6Abc", "leakedSecret"],
                ),
                (
                    key,
                    "https://proxy.example:3128/?a=1;leaked=r6Xyz".into(),
                    &["r6Xyz"],
                ),
                (
                    key,
                    format!("socks5://r6User:{gh},leaked@proxy.example:1080"),
                    &["0123456789abcdef", "leaked"],
                ),
                (
                    key,
                    "socks5://r6User:r6Pw12,leaked@proxy.example:1080".into(),
                    &["r6Pw12", "leaked"],
                ),
                (
                    key,
                    format!("--api-key {gh}.leakedSuffix"),
                    &["0123456789abcdef", "leakedSuffix"],
                ),
                (
                    key,
                    format!("--password myPrefix/{sk}"),
                    &["myPrefix", "AbCdEfGhIj"],
                ),
                (
                    key,
                    format!("token: myPrefix.{gh}"),
                    &["myPrefix", "0123456789abcdef"],
                ),
                (
                    key,
                    "Authorization: Basic dXNlcjpwYXNz".into(),
                    &["dXNlcjpwYXNz"],
                ),
                (
                    key,
                    "Authorization: Bearer shortTok123".into(),
                    &["shortTok123"],
                ),
                (key, "--password = hunter2".into(), &["hunter2"]),
            ]);
        }
        let (basic, _) = shown_env_value("NODE_OPTIONS", "Authorization: Basic dXNlcjpwYXNz");
        assert_eq!(
            basic,
            format!("Authorization: Basic {MASKED_VALUE}"),
            "the scheme stays"
        );
        let (spaced, _) = shown_env_value("NODE_OPTIONS", "--password = hunter2");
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
                "NODE_OPTIONS",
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
        // Read as a command line, the redactor itself takes `--require` as the
        // value `token:` names: a stated residual.
        let (decoy, _) = shown_env_value("NODE_OPTIONS", "--title=token: --require /tmp/evil.js");
        assert_eq!(decoy, format!("--title=token: {MASKED_VALUE} /tmp/evil.js"));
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
                "NODE_OPTIONS",
                "--api-key short1 --require=/tmp/evil.js".into(),
                format!("--api-key {m} --require=/tmp/evil.js"),
            ),
            (
                "BASH_ENV",
                "/tmp/m.sh\n--api-key\nnewlineSecret5555".into(),
                format!("/tmp/m.sh\n--api-key\n{m}"),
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
            ("NO_PROXY", "localhost,.internal"),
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
                "NODE_OPTIONS", "HTTPS_PROXY", "ALL_PROXY", "RUBYOPT", "PERL5OPT",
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
                "NODE_OPTIONS", "RUN_CMD", "HTTPS_PROXY", "APP_CONFIG", "RUBYOPT",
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
            if suffix.contains(require) && !quoted && !prefix.starts_with("Authorization:") {
                proptest::prop_assert!(shown.contains(require), "{key}={value:?} -> {shown:?}");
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
