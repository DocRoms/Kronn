//! Keep literal credentials out of exported JSON bundles.
//!
//! Kronn injects authentication from saved connections, but a header, query
//! value or command argument can still hold a token typed by hand. An export
//! file is meant to travel, so such values are replaced before serialisation
//! and the bundle lists which fields were masked, never their content.
//!
//! A definition is walked as the JSON it is exported as, so every string is
//! read: a rule table says how a field is read (a header map, an argv, a shell
//! line, JSON), a field no rule names is read as free text, and only the
//! identifiers a rule marks `Keep` are never scanned.

use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use regex_lite::Regex;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::core::baseline::export_secrets as baseline;
use crate::core::redact::{
    private_key_scalars, read_json, JsonNode, JsonScalar, JsonText, JsonTree,
};

/// Written in place of a masked value; readable enough to say what to do.
pub const REDACTED: &str = "[redacted by Kronn export: set it again or use a connection]";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RedactedField {
    /// `workflow`, `workflow_step`, `quick_prompt`, `quick_api` or `quick_exec`.
    pub kind: String,
    pub resource_id: String,
    pub name: String,
    /// Dotted location, e.g. `api_headers.Authorization` or `args.3`.
    pub field: String,
}

const SECRET_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "api-key",
    "x-auth-token",
];

/// Words that make a parameter name a secret on their own (`token`, `db_password`).
/// `pwd` is not one: alone it is the shell's working directory (`PWD`).
const SECRET_WORDS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "passphrase",
    "secret",
    "apikey",
    "bearer",
    "credential",
    "credentials",
    "auth",
];

/// What a word of a name ends with to name a secret, wherever it sits:
/// `PGPASSWORD`, `accesstoken`, `clientsecret`, `aws_credentials`,
/// `Set-Cookie`. A word that only starts with one (`tokenizer`, `max_tokens`,
/// `passwordless`) is another word.
const SECRET_STEMS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "secrets",
    "token",
    "apikey",
    "credential",
    "credentials",
    "cookie",
    "cookies",
];

/// Word pairs that name a key (`api_key`, `privateKey`), unlike `sort_key`.
const SECRET_KEY_PREFIXES: &[&str] = &[
    "api",
    "access",
    "private",
    "secret",
    "signing",
    "encryption",
    "client",
];

/// Key systems whose `private` closing a name names a key (`SSH_PRIVATE`,
/// `GPG_PRIVATE`), unlike `is_private`.
const PRIVATE_KEY_SYSTEMS: &[&str] = &["ssh", "gpg", "pgp", "tls", "ssl", "rsa", "jwt"];

/// Last words that make a name ordinary whatever comes before: an
/// `auth_provider`, a `token_type` or a `token_ttl` holds no secret.
const ORDINARY_NOUNS: &[&str] = &[
    "provider", "type", "kind", "mode", "method", "name", "url", "uri", "path", "host", "port",
    "id", "count", "user", "username", "login", "scope", "scopes", "ttl", "timeout", "expiry",
    "expires", "in", "at", "length", "limit", "size", "retries", "version", "min", "max", "agent",
    "domain", "policy", "manager", "region", "arn",
];

/// Keys that hold what a sibling [`NAMERS`] key names: in
/// `{"name": "DB_PASSWORD", "value": "x"}` the value is that secret.
/// Compared lowercase.
const HOLDERS: &[&str] = &[
    "value",
    "values",
    "val",
    "data",
    "content",
    "raw",
    "default",
    "parametervalue",
];

/// Keys that name what a sibling [`HOLDERS`] key holds (`Name`, `Key`,
/// CloudFormation's `ParameterKey`). Compared lowercase.
const NAMERS: &[&str] = &["name", "key", "parameterkey"];

/// Long flags that take no value, shared by most programs: after a secret
/// option they are the next option, not its value.
const KNOWN_FLAGS: &[&str] = &[
    "--http1.0",
    "--http1.1",
    "--http2",
    "--http2-prior-knowledge",
    "--http3",
    "--tlsv1",
    "--tlsv1.0",
    "--tlsv1.1",
    "--tlsv1.2",
    "--tlsv1.3",
    "--ipv4",
    "--ipv6",
    "--insecure",
    "--verbose",
    "--silent",
    "--quiet",
    "--compressed",
    "--location",
    "--fail",
    "--include",
    "--help",
    "--version",
    "--force",
    "--yes",
    "--debug",
    "--dry-run",
    "--json",
    "--no-cache",
    "--rm",
    "--interactive",
    "--tty",
    "--detach",
    "--recursive",
    "--progress",
];

/// Programs whose short option takes a password (`sshpass -p`, `mysql -pX`,
/// `redis-cli -a`). Elsewhere `-p` is a port, a package or a parent dir. A
/// registry `login` (`docker login -p`, `helm registry login -p`) takes one too.
const SHORT_PASSWORD_FLAGS: &[(&str, &str)] = &[
    ("sshpass", "-p"),
    ("mysql", "-p"),
    ("mysqldump", "-p"),
    ("mysqladmin", "-p"),
    ("mysqlimport", "-p"),
    ("mysqlshow", "-p"),
    ("mysqlcheck", "-p"),
    ("mariadb", "-p"),
    ("mariadb-dump", "-p"),
    ("mariadb-admin", "-p"),
    ("redis-cli", "-a"),
];

/// Where a tool's password option holds the password ([`TOOL_PASSWORD_OPTIONS`]).
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    /// Its whole value, glued to the option too (`ldapsearch -wpw`, `zip -Ppw`).
    Value,
    /// Its whole value, a word of its own: openssl's `-kfile` and `-keyout`
    /// are other options.
    Word,
    /// Its whole value glued to the option only: 7z's `-pSECRET`, where a
    /// word of its own is the next operand (`7z a -p x.7z` asks for one).
    Glued,
    /// Its value after this prefix, a word of its own: openssl's `pass:pw`,
    /// where `env:`, `file:`, `fd:` and `stdin` only say where one is.
    Prefix(&'static str),
    /// Its value after this separator, glued to the option too: samba's
    /// `-U user%pw`, `-Uuser%pw`.
    Separator(char),
}

/// r23 (KT-2417): the options other common tools take a password with, armed
/// by their program's name as [`SHORT_PASSWORD_FLAGS`] are, but only on the
/// command that names it (`psql -p 5432` keeps its port, `curl -k` its
/// meaning). htpasswd's comes as an operand ([`Htpasswd`]).
const TOOL_PASSWORD_OPTIONS: &[(&str, &str, Holds)] = &[
    ("ldapsearch", "-w", Holds::Value),
    ("ldapadd", "-w", Holds::Value),
    ("ldapmodify", "-w", Holds::Value),
    ("ldapdelete", "-w", Holds::Value),
    ("ldapmodrdn", "-w", Holds::Value),
    ("ldapcompare", "-w", Holds::Value),
    ("ldapwhoami", "-w", Holds::Value),
    ("ldapexop", "-w", Holds::Value),
    ("ldappasswd", "-w", Holds::Value),
    // ldappasswd's old and new passwords.
    ("ldappasswd", "-a", Holds::Value),
    ("ldappasswd", "-s", Holds::Value),
    ("mongosh", "-p", Holds::Value),
    ("mongo", "-p", Holds::Value),
    ("mongodump", "-p", Holds::Value),
    ("mongorestore", "-p", Holds::Value),
    ("mongoexport", "-p", Holds::Value),
    ("mongoimport", "-p", Holds::Value),
    ("mongostat", "-p", Holds::Value),
    ("mongotop", "-p", Holds::Value),
    ("mongofiles", "-p", Holds::Value),
    ("zip", "-P", Holds::Value),
    ("unzip", "-P", Holds::Value),
    ("openssl", "-k", Holds::Word),
    ("openssl", "-K", Holds::Word),
    ("openssl", "-pass", Holds::Prefix("pass:")),
    ("openssl", "-passin", Holds::Prefix("pass:")),
    ("openssl", "-passout", Holds::Prefix("pass:")),
    ("smbclient", "-U", Holds::Separator('%')),
    ("smbclient", "--user", Holds::Separator('%')),
    ("rpcclient", "-U", Holds::Separator('%')),
    ("rpcclient", "--user", Holds::Separator('%')),
    ("smbcacls", "-U", Holds::Separator('%')),
    ("smbcacls", "--user", Holds::Separator('%')),
    ("smbcquotas", "-U", Holds::Separator('%')),
    ("smbcquotas", "--user", Holds::Separator('%')),
    ("smbtree", "-U", Holds::Separator('%')),
    ("smbtree", "--user", Holds::Separator('%')),
    ("smbget", "-U", Holds::Separator('%')),
    ("smbget", "--user", Holds::Separator('%')),
    ("net", "-U", Holds::Separator('%')),
    ("net", "--user", Holds::Separator('%')),
    ("samba-tool", "-U", Holds::Separator('%')),
    ("samba-tool", "--user", Holds::Separator('%')),
    ("7z", "-p", Holds::Glued),
    ("7za", "-p", Holds::Glued),
    ("7zr", "-p", Holds::Glued),
    ("7zz", "-p", Holds::Glued),
];

/// Whether a parameter, header or flag name designates a credential. Names are
/// compared word by word so `max_tokens` or `tokenizer` stay ordinary.
pub fn secret_name(name: &str) -> bool {
    let words = name_words(name);
    // `auth_provider`, `token_type`: the last word says what the value is.
    if words.len() > 1 && ordinary_last_word(&words) {
        return false;
    }
    let last = words.len().saturating_sub(1);
    words
        .iter()
        .enumerate()
        .any(|(index, word)| secret_word(word, index == last))
        || words.windows(2).any(|pair| {
            matches!(pair[1].as_str(), "key" | "keys")
                && SECRET_KEY_PREFIXES.contains(&pair[0].as_str())
        })
        || matches!(&words[..], [.., system, last]
            if last == "private" && PRIVATE_KEY_SYSTEMS.contains(&system.as_str()))
}

/// A word naming a secret: one of [`SECRET_WORDS`], one ending in a
/// [`SECRET_STEMS`] stem, `pass` closing the name (`DB_PASS`, not
/// `passenger`, `compass` or `bypass_cache`), or a word ending in `pwd`
/// closing it (`PWD`, `MYSQL_PWD`, `DBPWD`, not `PWD_HOME`). `PWD` or
/// `OLDPWD` given a path is a working directory ([`working_directory`]).
fn secret_word(word: &str, last: bool) -> bool {
    SECRET_WORDS.contains(&word)
        || SECRET_STEMS.iter().any(|stem| word.ends_with(stem))
        || (last && word == "pass")
        || (last && word.ends_with("pwd"))
}

/// `PWD` or `OLDPWD` exactly, in any case, as a key, an
/// option or a variable, holds the shell's current or previous directory
/// when its value is a path: it starts with `/`, `~`, `.`, `$` or a drive
/// (`C:\`, `C:/`). Every other value is a password, and so is any value of
/// another name ending in `pwd` (`MYSQL_PWD`, `DBPWD`). One rule for the
/// export and the audit.
pub(crate) fn working_directory(name: &str, value: &str) -> bool {
    working_directory_name(name) && working_directory_value(value)
}

/// `PWD` or `OLDPWD`, any case, dashes before it aside. A long name is no
/// such name and is never scanned (a JSON key read under many values).
fn working_directory_name(name: &str) -> bool {
    name.len() <= 16 && {
        let bare = name.trim_start_matches('-');
        bare.eq_ignore_ascii_case("pwd") || bare.eq_ignore_ascii_case("oldpwd")
    }
}

/// A path as [`working_directory`] reads one.
fn working_directory_value(value: &str) -> bool {
    let value = value.trim().trim_matches(['"', '\'']);
    let drive = value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && (value[1..].starts_with(":\\") || value[1..].starts_with(":/"));
    value.starts_with(['/', '~', '.', '$']) || drive
}

/// `secrets`, `credentials`, `aws_credentials`: a key under which every value
/// is a secret, at any depth and whatever its own key.
/// `secrets_count` ends in an ordinary noun.
fn secret_container(name: &str) -> bool {
    let words = name_words(name);
    !(words.len() > 1 && ordinary_last_word(&words))
        && words
            .iter()
            .any(|word| word.ends_with("secrets") || word.ends_with("credentials"))
}

fn ordinary_last_word(words: &[String]) -> bool {
    words
        .last()
        .is_some_and(|last| ORDINARY_NOUNS.contains(&last.as_str()))
}

/// A field whose own name says what it holds (`type`, `user`, `token_ttl`):
/// under a secret's name it is still no secret.
fn ordinary_field(name: &str) -> bool {
    ordinary_last_word(&name_words(name))
}

/// A JSON key that names a secret: a secret's name or a credential header
/// (`{"Authorization": "Bearer abc"}`).
fn secret_key(key: &str) -> bool {
    // A URL used as a key is text: its own secrets are the URL rules'.
    (!key.contains("://") && secret_name(key))
        || SECRET_HEADERS.contains(&key.to_ascii_lowercase().as_str())
}

/// The name in a name/value pair names a secret: an identifier, never a
/// label (`"name": "Token status"`).
fn named_secret(name: &str) -> bool {
    !name.contains(char::is_whitespace) && secret_key(name)
}

/// Name words under which a value may be `user:password` (`cred…` too).
const USER_WORDS: &[&str] = &[
    "user",
    "users",
    "username",
    "usernames",
    "login",
    "logins",
    "auth",
];

/// The name in a name/value pair names a user (`"name": "auth_user"`).
fn named_user(name: &str) -> bool {
    !name.contains(char::is_whitespace) && user_field(name)
}

/// `--auth-username`, `db_user`, `credentials`: a name whose value may be
/// `user:password`, unless it ends in another ordinary noun (`auth_url`).
fn user_field(name: &str) -> bool {
    let words = name_words(name);
    let user_word = |word: &String| USER_WORDS.contains(&word.as_str());
    words
        .iter()
        .any(|word| user_word(word) || word.starts_with("cred"))
        && !words
            .last()
            .is_some_and(|last| ORDINARY_NOUNS.contains(&last.as_str()) && !user_word(last))
}

/// Where rule C reads a `user:secret` value.
#[derive(Clone, Copy)]
enum UserSite<'a> {
    /// Under a key, or the name of a name/value pair (`auth_user`).
    Key(&'a str),
    /// After `-u`, `--user` or another user option; `container`: the
    /// container program still in context ([`Programs::container`]).
    Option {
        name: &'a str,
        container: Option<&'a str>,
    },
}

/// Programs whose `-u`/`--user` takes a uid:gid or a user:group, and
/// `kubectl`, whose `--user` names a kubeconfig user.
const CONTAINER_PROGRAMS: &[&str] = &[
    "docker",
    "podman",
    "nerdctl",
    "docker-compose",
    "podman-compose",
    "kubectl",
];

/// The one grammar under which a container program stays in context
/// ([`Programs::read`], [`Programs::option`]); anything else ends it:
///
/// ```text
/// container_cmd := PROGRAM global_opt* [MGMT] ACTION action_opt* <first other word ends it>
/// PROGRAM := docker | podman | nerdctl | kubectl | docker-compose | podman-compose
/// MGMT    := container | compose        (docker, podman, nerdctl only; once)
/// ACTION  := run | exec | create | start (once)
/// ```
///
/// An option's value is a value, never MGMT or ACTION; before ACTION, an
/// option outside [`Programs::takes_value`] ends the context (fail closed).
const CONTAINER_ACTIONS: &[&str] = &["run", "exec", "create", "start"];

/// Options of a container program whose next word is their value
/// (`-e FOO=bar`, `-p 8080:80`), not the image. The only list read while a
/// container program is in context: any other option takes no value there.
const CONTAINER_VALUE_OPTIONS: &[&str] = &[
    // r13: the generic value options that take one in docker, compose and
    // kubectl too (not `-P`, `-D`, `-o`, `-S`; `-l`, `-h`, `-H`: see
    // [`Programs::takes_value`]).
    "-u",
    "--user",
    "-v",
    "--volume",
    "-w",
    "--workdir",
    "--name",
    "-f",
    "--file",
    "-n",
    "--namespace",
    "--host",
    "--port",
    "--config",
    "-e",
    "--env",
    "--env-file",
    "-p",
    "--publish",
    "--network",
    "--entrypoint",
    "--mount",
    "--label",
    "--platform",
    "--restart",
    "--hostname",
    "-c",
    "--container",
    "--context",
    // r12: value options of `run`/`exec`/`create`, compose and kubectl; never a
    // flag without a value, which would hide the image's own command.
    "-m",
    "--memory",
    "--cpus",
    "--add-host",
    "--dns",
    "--device",
    "--tmpfs",
    "--log-driver",
    "--log-opt",
    "--cap-add",
    "--cap-drop",
    "--security-opt",
    "--ulimit",
    "--shm-size",
    "--project-name",
    "--profile",
    "--kubeconfig",
    "--cluster",
];

/// A qualified name of three parts or more (`system:serviceaccount:ns:sa`);
/// `slash_last`: the last part may be a path (`arn:…:cluster/prod`).
fn qualified_name(marked: &str, slash_last: bool) -> bool {
    let parts: Vec<&str> = marked.split(':').collect();
    let name_part = |part: &str, slash: bool| {
        !part.is_empty()
            && part.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') || (slash && b == b'/')
            })
    };
    parts.len() >= 3
        && parts
            .iter()
            .enumerate()
            .all(|(index, part)| name_part(part, slash_last && index == parts.len() - 1))
}

/// Rule C: `user:secret` splits at the first colon, as
/// curl does, and the part after it is a secret unless empty or read from the
/// environment (`user:$PASSWORD`). Equal parts or more colons prove nothing.
/// Only these readings are ordinary: a container program's `-u`/`--user`
/// given a uid:gid or user:group while it is in context (`docker run --user
/// node:node`), kubectl's `--user` given a qualified name, a user and its own
/// group or two numbers under the key `user` (`{"User": "1000:1001"}`), and a
/// qualified name under a `username` key (`system:serviceaccount:default:builder`).
fn user_secret(site: UserSite<'_>, marked: &str) -> bool {
    if marked.contains("://") {
        return false;
    }
    let Some((user, secret)) = marked.split_once(':') else {
        return false;
    };
    // Under a key a password may hold a blank (`admin:correct horse`); a
    // blank in the user or right after the colon is prose (`Last login: Mon`).
    let prose = match site {
        UserSite::Key(_) => {
            user.contains(char::is_whitespace) || secret.starts_with(char::is_whitespace)
        }
        UserSite::Option { .. } => marked.contains(char::is_whitespace),
    };
    if prose {
        return false;
    }
    let secret = secret.replace("{{}}", "");
    if secret.is_empty() || env_reference(&secret) {
        return false;
    }
    let name_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    match site {
        UserSite::Option { name, container } => match container {
            Some("kubectl") => !(name == "--user" && qualified_name(marked, true)),
            Some(_) => !(matches!(name, "-u" | "--user") && name_part(user) && name_part(&secret)),
            None => true,
        },
        UserSite::Key(key) => {
            let words = name_words(key);
            let only = |part: &str, byte: fn(&u8) -> bool| {
                !part.is_empty() && part.bytes().all(|b| byte(&b))
            };
            let singular = words == ["user"];
            let own_group = singular && user == secret && only(user, u8::is_ascii_alphanumeric);
            let ids =
                singular && only(user, u8::is_ascii_digit) && only(&secret, u8::is_ascii_digit);
            let qualified = words.last().is_some_and(|word| word == "username")
                && qualified_name(marked, false);
            !own_group && !ids && !qualified
        }
    }
}

/// `db_password`, `apiKey`, `--api-token`, `DBPassword`: lowercase words.
fn name_words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    let chars: Vec<char> = name.trim_start_matches('-').chars().collect();
    for (index, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            words.extend((!current.is_empty()).then(|| std::mem::take(&mut current)));
            previous_lower = false;
            continue;
        }
        // `apiKey`, and the last capital of an acronym before a word (`DBPassword`).
        let acronym_end = ch.is_ascii_uppercase()
            && current.len() > 1
            && chars.get(index + 1).is_some_and(char::is_ascii_lowercase);
        if ch.is_ascii_uppercase() && (previous_lower || acronym_end) && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        previous_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        current.push(ch.to_ascii_lowercase());
    }
    words.extend((!current.is_empty()).then_some(current));
    words
}

/// Words a placeholder asks with (`Your token`, `e.g. staging`).
const ASKING_WORDS: &[&str] = &[
    "your", "enter", "paste", "set", "type", "e.g", "eg", "example", "optional", "the", "a", "an",
];

/// Whether the placeholder of a secret variable is a hint rather than a
/// value: words with no digit or symbol, one of which asks or names what is
/// asked (`Your API token`, `<your-token>`). A credential is one word, holds a
/// digit or a symbol, or asks for nothing (`correct horse battery staple`).
fn hint(placeholder: &str) -> bool {
    let bracketed = placeholder
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'));
    let words: Vec<String> = match bracketed {
        Some(inner) => inner
            .split(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .collect::<Vec<_>>(),
        None => placeholder.split_whitespace().collect(),
    }
    .into_iter()
    .map(|word| {
        word.trim_matches(|c| matches!(c, '.' | ',' | ':' | ';' | '!' | '?' | '(' | ')' | '…'))
            .to_ascii_lowercase()
    })
    .filter(|word| !word.is_empty())
    .collect();
    (bracketed.is_some() || words.len() > 1)
        && words
            .iter()
            .all(|word| word.chars().all(|c| c.is_ascii_alphabetic() || c == '.'))
        && (words
            .iter()
            .any(|word| ASKING_WORDS.contains(&word.as_str()))
            || secret_name(&words.join(" ")))
}

/// The value without its `{{…}}` placeholders: only this part can hold a
/// literal secret, since placeholders are resolved at run time.
fn literal_part(value: &str) -> String {
    let mut literal = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("{{") {
        literal.push_str(&rest[..start]);
        match rest[start..].find("}}") {
            Some(end) => rest = &rest[start + end + 2..],
            None => {
                rest = &rest[start..];
                break;
            }
        }
    }
    literal.push_str(rest);
    literal.trim().to_owned()
}

/// Each `{{…}}` placeholder written `{{}}`, so that splitting the text on
/// whitespace keeps a placeholder in one word.
fn mark_references(value: &str) -> String {
    mark_references_mapped(value).0
}

/// [`mark_references`], with where each byte of the result comes from in
/// `value` (one more entry for its end), to give a range back in `value`.
fn mark_references_mapped(value: &str) -> (String, Vec<usize>) {
    let mut marked = String::with_capacity(value.len());
    let mut map = Vec::with_capacity(value.len() + 1);
    let mut at = 0usize;
    while let Some(start) = value[at..].find("{{").map(|start| at + start) {
        marked.push_str(&value[at..start]);
        map.extend(at..start);
        match value[start..].find("}}") {
            Some(end) => {
                let end = start + end + 2;
                marked.push_str("{{}}");
                map.extend([start, start + 1, end - 2, end - 1]);
                at = end;
            }
            None => {
                at = start;
                break;
            }
        }
    }
    marked.push_str(&value[at..]);
    map.extend(at..=value.len());
    (marked, map)
}

/// An auth scheme keyword alone (`Bearer {{token}}`) carries no secret.
pub(crate) fn only_scheme(literal: &str) -> bool {
    literal.split_whitespace().all(|word| {
        matches!(
            word.to_ascii_lowercase().as_str(),
            "bearer" | "basic" | "token" | "apikey" | "digest"
        )
    })
}

/// Shaped like a secret: a vendor token, a URL's `user:password@`, an assignment.
fn suspicious(context: &str) -> bool {
    crate::core::redact::looks_like_secret(context)
        || crate::core::redact::redact_for_audit_artifact_extended(context).1 > 0
}

/// r22: a program word's name, past its last `/` or `\`, without a `.exe`,
/// `.cmd` or `.bat`; a credential program in any case (`C:\bin\MYSQL.EXE`).
fn basename(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|extension| {
            let at = name.len().checked_sub(extension.len())?;
            let stem = name.get(..at).filter(|stem| !stem.is_empty())?;
            name[at..].eq_ignore_ascii_case(extension).then_some(stem)
        })
        .unwrap_or(name);
    SHORT_PASSWORD_FLAGS
        .iter()
        .map(|(program, _)| *program)
        .chain(TOOL_PASSWORD_OPTIONS.iter().map(|(program, _, _)| *program))
        .chain(["curl", "htpasswd"])
        .find(|program| program.eq_ignore_ascii_case(name))
        .unwrap_or(name)
}

/// The short option through which `program` takes a password, if any.
fn short_password_flag(program: &str) -> Option<&'static str> {
    let program = basename(program);
    SHORT_PASSWORD_FLAGS
        .iter()
        .find(|(name, _)| *name == program)
        .map(|(_, flag)| *flag)
}

/// The tool of [`TOOL_PASSWORD_OPTIONS`] `program` (a basename) is, if any.
fn tool_named(program: &str) -> Option<&'static str> {
    TOOL_PASSWORD_OPTIONS
        .iter()
        .find(|(tool, _, _)| *tool == program)
        .map(|(tool, _, _)| *tool)
}

/// The password option of `tool` that `word` is, ends or starts, where it
/// holds the password, and where in `word` a value glued to it starts: an
/// option itself (`-w`, `-passin`), a cluster ending with one of its letters
/// (`-xw`, `-NU`, the next word is the value), or that letter followed by the
/// value (`-wpw`, `-xwpw`, `-NUuser%pw`, 7z's `-ppw`). An exact option first.
fn tool_option(tool: &str, word: &str) -> Option<(&'static str, Holds, Option<usize>)> {
    let options = || {
        TOOL_PASSWORD_OPTIONS
            .iter()
            .filter(move |(name, _, _)| *name == tool)
            .map(|(_, flag, holds)| (*flag, *holds))
    };
    if let Some((flag, holds)) =
        options().find(|(flag, holds)| *flag == word && *holds != Holds::Glued)
    {
        return Some((flag, holds, None));
    }
    let letters = word
        .strip_prefix('-')
        .filter(|letters| !letters.starts_with('-'))?;
    for (index, letter) in letters.char_indices() {
        let rest = index + 1 + letter.len_utf8();
        let found = options().find(|(flag, holds)| {
            flag.len() == 2
                && flag[1..].starts_with(letter)
                && match holds {
                    Holds::Value | Holds::Separator(_) => true,
                    // 7z's switches are words of their own.
                    Holds::Glued => index == 0,
                    _ => false,
                }
        });
        // A glued-only option never takes the next word: its value starts
        // here, maybe empty (`-p"p w"` in the coarse reader, `-p` alone).
        if let Some((flag, holds)) = found {
            let glued = rest < word.len() || holds == Holds::Glued;
            return Some((flag, holds, glued.then_some(rest)));
        }
        // A non-password option taking a value consumes the rest of the
        // word. In particular there is no -p in mongodump's -hprod.
        let takes_value = match tool {
            "zip" => "binstx".contains(letter),
            "unzip" => letter == 'd',
            name if name.starts_with("mongo") => "hducqof".contains(letter),
            name if name.starts_with("ldap") => "HDYhpbEfyOXRz".contains(letter),
            _ => false,
        };
        if takes_value || !letter.is_ascii_alphanumeric() {
            return None;
        }
    }
    None
}

/// `$TOKEN` or `${TOKEN}`: an environment variable read at run time.
fn env_reference(value: &str) -> bool {
    let name = value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| value.strip_prefix('$'));
    name.is_some_and(env_name)
}

/// The name of an environment variable: `_` or an upper-case letter, then
/// upper-case letters, digits and `_`.
pub fn env_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// The only values kept under a name or an option that
/// names a secret, by the export and the audit alike: nothing, a reference
/// resolved at run time (`{{…}}`, `${…}`, `$VAR`, `secret://NAME`), a
/// bracketed hint (`<…>`),
/// a mask (`***`, `REDACTED`), `changeme`, a filler (`xxxxxxxx`) or an
/// ellipsis (`…`). The whole value must be one: a word that merely contains
/// `todo` or `example`, non-ASCII letters or prose is a value like any other.
pub(crate) fn explicit_placeholder(value: &str) -> bool {
    let value = value.trim();
    let lowered = value.to_ascii_lowercase();
    let bracketed = |open: &str, close: &str| {
        value.len() > open.len() + close.len() && value.starts_with(open) && value.ends_with(close)
    };
    let only = |chars: &[char], least: usize| {
        value.chars().count() >= least && value.chars().all(|c| chars.contains(&c))
    };
    literal_part(value).is_empty()
        || bracketed("${", "}")
        || env_reference(value)
        || secret_reference(value)
        || bracketed("<", ">")
        || only(&['*'], 3)
        || lowered.trim_matches(['*', '[', ']']) == "redacted"
        || value == REDACTED
        || matches!(lowered.as_str(), "changeme" | "change-me" | "change_me")
        || (value.chars().filter(|c| matches!(c, 'x' | 'X')).count() >= 3
            && value
                .chars()
                .all(|c| matches!(c, 'x' | 'X') || !c.is_alphanumeric()))
        || only(&['…'], 1)
        || only(&['.'], 3)
}

/// `secret://NAME`: Kronn's reference to a stored secret, which a run passes
/// through the environment variable `NAME`. A name the audit would mask is
/// someone's secret typed in the place of one, as `repository_resources` reads
/// it too.
fn secret_reference(value: &str) -> bool {
    value.strip_prefix("secret://").is_some_and(|name| {
        env_name(name) && crate::core::redact::redact_for_audit_artifact_extended(name).1 == 0
    })
}

/// Whether the value handed to a secret option is a literal (`marked` comes
/// from [`mark_references`]). In free text an option name may just be quoted
/// in a sentence (`pass --token to the tool`), so a value without a digit or
/// a symbol is taken for a word there.
fn literal_value(marked: &str, strict: bool) -> bool {
    let literal = marked.replace("{{}}", "");
    let literal = literal.trim();
    // `Bearer $TOKEN`: the scheme says how, the variable holds the value.
    let value = literal
        .split_once(char::is_whitespace)
        .filter(|(scheme, _)| only_scheme(scheme))
        .map_or(literal, |(_, rest)| rest.trim());
    if literal.is_empty() || explicit_placeholder(value) || only_scheme(literal) {
        return false;
    }
    strict || literal.chars().any(|c| c.is_ascii_digit() || symbol(c))
}

/// A symbol a word of prose holds no more than a digit: an ASCII one of
/// `!@#$%^&*+/=~`, or a character of any script that is no letter, digit,
/// blank or typographic punctuation (`€`, `£`, `§`).
fn symbol(c: char) -> bool {
    if c.is_ascii() {
        return "!@#$%^&*+/=~".contains(c);
    }
    !c.is_alphanumeric() && !c.is_whitespace() && !"—–…’‘“”«»‹›·•„".contains(c)
}

/// Whether the word after a secret option is the next option rather than its
/// value. Kronn knows no program's option set, and a password may start with
/// dashes (`--password --hunter`), so only a flag of [`KNOWN_FLAGS`] is taken
/// for an option: anything else there is masked, at worst a flag for nothing.
fn known_flag(word: &str) -> bool {
    KNOWN_FLAGS.contains(&word)
}

/// `--password-stdin`, `--no-auth`: the option takes no value.
fn takes_no_value(name: &str) -> bool {
    name.to_ascii_lowercase().contains("stdin") || name.starts_with("--no-")
}

/// Track command positions separately from the conservative scan for legacy
/// flags. An image, a host or an option's value can itself be called "mongo".
#[derive(Clone, Copy, Default)]
enum CommandPosition {
    #[default]
    Start,
    Wrapper(&'static str),
    Container {
        kubectl: bool,
        action: bool,
        value: Option<bool>,
        entry: Option<&'static str>,
    },
    Value(&'static str),
    Shell,
    Script,
    Find,
    Arguments,
    Legacy(&'static str),
    Tool(&'static str),
}

impl CommandPosition {
    fn tool(self) -> Option<&'static str> {
        match self {
            Self::Tool(tool) => Some(tool),
            _ => None,
        }
    }

    /// Return true only at the start of htpasswd's arguments.
    fn read(&mut self, word: &str) -> bool {
        let mut arm = false;
        match self {
            Self::Arguments | Self::Legacy(_) | Self::Tool(_) => return false,
            Self::Find => {
                if matches!(word, "-exec" | "-execdir" | "-ok" | "-okdir") {
                    *self = Self::Start;
                }
                return false;
            }
            Self::Shell => {
                if word.starts_with('-') && word.ends_with('c') {
                    *self = Self::Script;
                }
                return false;
            }
            Self::Container {
                kubectl,
                action,
                value,
                entry,
            } => {
                if let Some(is_entry) = value.take() {
                    if is_entry {
                        *entry = Self::entry(word);
                    }
                } else if *kubectl && word == "--" {
                    *self = Self::Start;
                } else if let Some(value) = word.strip_prefix("--entrypoint=") {
                    *entry = Self::entry(value);
                } else if word.starts_with('-') {
                    if CONTAINER_VALUE_OPTIONS.contains(&word)
                        || matches!(
                            word,
                            "-h" | "-H"
                                | "-l"
                                | "--pull"
                                | "--ipc"
                                | "--link"
                                | "--log-level"
                                | "--project-directory"
                                | "--ansi"
                                | "--progress"
                        )
                    {
                        *value = Some(word == "--entrypoint");
                    }
                } else if !*action {
                    *action = matches!(word, "exec" | "run" | "create");
                } else if !*kubectl {
                    // After the image (run) or container name (exec).
                    *self = match *entry {
                        Some("htpasswd") => {
                            arm = true;
                            Self::Arguments
                        }
                        Some(tool) => Self::Tool(tool),
                        None => Self::Start,
                    };
                }
                return arm;
            }
            Self::Value(wrapper) => {
                *self = Self::Wrapper(wrapper);
                return false;
            }
            Self::Wrapper(wrapper) if word.starts_with('-') => {
                let takes_value = match *wrapper {
                    "sudo" | "doas" => matches!(
                        word,
                        "-u" | "-g" | "-h" | "-p" | "-C" | "-D" | "-R" | "--user" | "--group"
                    ),
                    "ssh" => matches!(
                        word,
                        "-p" | "-i" | "-l" | "-o" | "-F" | "-J" | "-L" | "-R" | "-D" | "-b"
                    ),
                    "sshpass" => matches!(word, "-p" | "-f" | "-d"),
                    "env" => matches!(word, "-u" | "--unset" | "-C" | "--chdir"),
                    "timeout" => matches!(word, "-s" | "--signal" | "-k" | "--kill-after"),
                    "time" => matches!(word, "-f" | "-o" | "--format" | "--output"),
                    "xargs" => matches!(word, "-n" | "-I" | "-P" | "-L" | "-s" | "-d" | "-a"),
                    _ => matches!(word, "-n" | "--interval" | "--adjustment" | "-c" | "-p"),
                };
                if takes_value {
                    *self = Self::Value(wrapper);
                }
                return false;
            }
            Self::Wrapper("ssh" | "timeout") => {
                *self = if matches!(self, Self::Wrapper("ssh")) {
                    Self::Script
                } else {
                    Self::Start
                };
                return false;
            }
            Self::Start | Self::Script | Self::Wrapper(_) => {}
        }
        if word.is_empty()
            || word.contains('=')
            || matches!(
                word,
                "!" | "$"
                    | "-"
                    | ">"
                    | "{"
                    | "if"
                    | "do"
                    | "then"
                    | "else"
                    | "while"
                    | "which"
                    | "command"
                    | "exec"
            )
        {
            return false;
        }
        let name = basename(word.trim_start_matches("$("));
        *self = if let Some(tool) = tool_named(name) {
            Self::Tool(tool)
        } else if let Some(wrapper) = WRAPPERS
            .iter()
            .copied()
            .chain(["ssh", "sshpass"])
            .find(|w| *w == name)
        {
            Self::Wrapper(wrapper)
        } else if CONTAINER_PROGRAMS.contains(&name) {
            Self::Container {
                kubectl: name == "kubectl",
                action: false,
                value: None,
                entry: None,
            }
        } else if let Some(flag) = short_password_flag(name) {
            Self::Legacy(flag)
        } else {
            match name {
                "htpasswd" => {
                    arm = true;
                    Self::Arguments
                }
                "bash" | "sh" | "zsh" | "dash" | "ksh" => Self::Shell,
                "find" => Self::Find,
                // Shell prompts, list markers and common log introductions.
                _ if matches!(self, Self::Start)
                    && (word.ends_with([':', '.'])
                        || matches!(
                            name,
                            "echo" | "Run" | "run" | "Use" | "use" | "I" | "ran"
                        )) =>
                {
                    Self::Start
                }
                _ => Self::Arguments,
            }
        };
        arm
    }

    fn entry(value: &str) -> Option<&'static str> {
        match basename(value) {
            "htpasswd" => Some("htpasswd"),
            name => tool_named(name),
        }
    }
}

/// A quoted shell or ssh script has its own quote rules. Only the &&
/// separates commands in sh -c 'openssl enc -in "a;b" -k pw && ps -p 1234'.
/// Visit disjoint spans once and keep the original quotes for value parsing.
fn operator_quotes(text: &str) -> Vec<bool> {
    let mut quoted = quoted_bytes(text);
    if !text.contains([';', '&', '|', '\n']) || !text.contains(['\'', '"']) {
        return quoted;
    }
    let mut command = CommandPosition::Start;
    let mut end = 0;
    for raw in text.split_whitespace() {
        let start = raw.as_ptr() as usize - text.as_ptr() as usize;
        if start < end {
            continue;
        }
        if matches!(
            command,
            CommandPosition::Script | CommandPosition::Wrapper("watch")
        ) && raw.starts_with(['\'', '"'])
            && !quoted[start]
        {
            let from = start + 1;
            end = from + quoted[from..].iter().take_while(|&&q| q).count();
            quoted[from..end].copy_from_slice(&quoted_bytes(&text[from..end]));
            command = CommandPosition::Arguments;
        } else if let Some(tail) = unquoted_tail(raw, &quoted[start..]) {
            command = CommandPosition::Start;
            command.read(tail.trim_matches(WORD_EDGES));
        } else {
            command.read(raw.trim_matches(WORD_EDGES));
        }
    }
    quoted
}

// File descriptor redirection (2>&1) stays in the same command.
fn command_operator(text: &str, index: usize, c: char) -> bool {
    matches!(c, ';' | '|' | '\n') || (c == '&' && !text[..index].ends_with(['>', '<']))
}

/// The password options a command line has armed so far: once a password
/// program (`mysql`, `sshpass`, as the basename of any word) or a registry
/// `login` has appeared, its short option takes a password wherever it comes,
/// with no reading of operands. The nearest known program before an option
/// decides first ([`Programs::password`]).
#[derive(Clone, Default)]
struct Programs {
    flags: Vec<&'static str>,
    command: CommandPosition,
    /// The last known program word read (a basename, or `login`).
    nearest: Option<String>,
    /// The last word read as a program, known or not (a basename).
    last: Option<String>,
    /// The container program in context: read last, or followed only by its
    /// options and subcommands (B1: `docker exec c curl -u …` leaves it).
    container: Option<&'static str>,
    /// The container subcommand read last (`run`, `exec`…), if any.
    subcommand: Option<&'static str>,
    /// The container program is a compose form (`docker compose`, `podman-compose`).
    compose: bool,
    /// `curl` was read on this command: its short flags cluster (`-su user:pw`).
    curl: bool,
}

/// curl's short options that take a value: in a cluster (`-sSo out`) the rest
/// of the word or the next word is theirs, so a later `u` is no user option.
const CURL_VALUE_FLAGS: &str = "AbcCdDeEFHKmoPQrtTUwxXyYz";

/// In a cluster of curl's short flags (`-su`, `-fsSuadmin:pw`, r18: `-kE
/// c.pem:pw`), the `u` or `E` that ends it and where its value starts: the
/// rest of the word, or the next word.
fn curl_cluster(word: &str) -> Option<(char, usize)> {
    let flags = word
        .strip_prefix('-')
        .filter(|flags| flags.len() > 1 && !flags.starts_with('-'))?;
    for (index, flag) in flags.char_indices() {
        if matches!(flag, 'u' | 'E') {
            return Some((flag, index + 2));
        }
        // `-#` is curl's progress bar, a flag without a value.
        if (!flag.is_ascii_alphanumeric() && flag != '#') || CURL_VALUE_FLAGS.contains(flag) {
            return None;
        }
    }
    None
}

/// Programs that run the command after their own options (`sudo -S mysql`):
/// the value of one of those options may be that command.
const WRAPPERS: &[&str] = &[
    "sudo", "doas", "time", "env", "nice", "ionice", "watch", "timeout", "nohup", "xargs",
];

/// Programs whose `-p` takes a port (`psql -p 5432`, `docker run -p 8080:80`).
const PORT_PROGRAMS: &[&str] = &[
    "psql",
    "pg_dump",
    "pg_dumpall",
    "pg_restore",
    "pg_isready",
    "createdb",
    "dropdb",
    "ssh",
    "scp",
    "sftp",
    "docker",
    "podman",
    "nerdctl",
    "docker-compose",
    "podman-compose",
    "kubectl",
    "redis-cli",
];

impl Programs {
    fn new(program: Option<&str>) -> Self {
        let mut programs = Programs::default();
        if let Some(program) = program {
            programs.command.read(program);
            programs.read(program);
        }
        programs
    }

    /// Reads a word of the line.
    fn read(&mut self, word: &str) {
        let flag = if word == "login" {
            Some("-p")
        } else {
            short_password_flag(word)
        };
        let program = basename(word);
        let tool = tool_named(program);
        if flag.is_some() || tool.is_some() || PORT_PROGRAMS.contains(&program) || program == "curl"
        {
            self.nearest = Some(program.to_owned());
        }
        if let Some(flag) = flag.filter(|flag| !self.flags.contains(flag)) {
            self.flags.push(flag);
        }
        let known = CONTAINER_PROGRAMS
            .iter()
            .copied()
            .find(|known| *known == program);
        self.subcommand = match (known, self.container) {
            (None, Some(container)) => self.next_stage(container, word),
            _ => None,
        };
        self.compose = match known {
            Some(known) => known.ends_with("-compose"),
            None => self.compose || self.subcommand == Some("compose"),
        };
        self.container = known.or(self.container.filter(|_| self.subcommand.is_some()));
        self.curl |= program == "curl";
        self.last = Some(program.to_owned());
    }

    /// Ends the container context: what follows is no longer its arguments.
    fn leave(&mut self) {
        (self.container, self.subcommand) = (None, None);
    }

    /// curl's `-su admin:pw`, `-fsSuadmin:pw`: where the user value starts in
    /// a cluster of short flags (the rest of the word, or the next word if empty).
    fn clustered_user(&self, word: &str) -> Option<usize> {
        curl_cluster(word)
            .filter(|&(flag, _)| self.curl && flag == 'u')
            .map(|(_, start)| start)
    }

    /// A global option of the container program that takes no value (r14, from
    /// `docker --help` and `docker compose --help`): it keeps the context.
    fn switch(&self, name: &str) -> bool {
        match (self.container, self.subcommand) {
            (Some("docker"), None) => matches!(name, "--tls" | "--tlsverify" | "-D" | "--debug"),
            (Some("docker"), Some("compose")) | (Some("docker-compose"), None) => {
                name == "--dry-run"
            }
            _ => false,
        }
    }

    /// The grammar of [`CONTAINER_ACTIONS`]: the stage `word` moves the
    /// container command to, or `None` when it ends the context.
    fn next_stage(&self, container: &'static str, word: &str) -> Option<&'static str> {
        let management = matches!(container, "docker" | "podman" | "nerdctl");
        match self.subcommand {
            None if management && matches!(word, "container" | "compose") => {
                ["container", "compose"]
                    .into_iter()
                    .find(|mgmt| *mgmt == word)
            }
            None | Some("container" | "compose") => CONTAINER_ACTIONS
                .iter()
                .copied()
                .find(|action| *action == word),
            _ => None,
        }
    }

    /// An option word (not a value) read before the action: one that takes no
    /// value there is unknown, and ends the context rather than guess.
    fn option(&mut self, name: &str) {
        let acting = self
            .subcommand
            .is_some_and(|stage| CONTAINER_ACTIONS.contains(&stage));
        if name.starts_with('-')
            && self.container.is_some()
            && !acting
            && !self.takes_value(name)
            && !self.switch(name)
        {
            self.leave();
        }
    }

    /// `name` takes the next word as its value, which then is no program.
    /// Under a container program only its own list counts (r13: `-P`, podman
    /// exec's `-l` and `-h` take none and would hide the image's command).
    fn takes_value(&self, name: &str) -> bool {
        match self.container {
            Some(program) => {
                let creates = matches!(self.subcommand, Some("run" | "create"));
                CONTAINER_VALUE_OPTIONS.contains(&name)
                    || (name == "-l" && creates)
                    // `--hostname` of docker/podman run and create only; help elsewhere.
                    || (name == "-h"
                        && creates
                        && !self.compose
                        && matches!(program, "docker" | "podman" | "nerdctl"))
                    // docker's global `--host` and `--log-level`, before any subcommand.
                    || (matches!(name, "-H" | "-l" | "--log-level")
                        && self.subcommand.is_none()
                        && program == "docker")
                    // r14: compose's global value options (`docker compose --help`).
                    || (matches!(name, "--project-directory" | "--ansi" | "--progress")
                        && matches!(
                            (program, self.subcommand),
                            ("docker", Some("compose")) | ("docker-compose", None)
                        ))
            }
            None => VALUE_OPTIONS.contains(&name),
        }
    }

    /// Whether a word of the line is read as a program. An option never is.
    /// An option's value (`--name mysql`, `-h docker`) is only when nothing
    /// was read before it on this command or a wrapper was (`sudo -S mysql`,
    /// `time -v mysql`): after `docker run` it names a container (Y-A).
    fn reads(&self, word: &str, option_value: bool) -> bool {
        !word.starts_with('-')
            && (!option_value
                || self
                    .last
                    .as_deref()
                    .is_none_or(|last| WRAPPERS.contains(&last)))
    }

    /// The container program in context, if any.
    fn container(&self) -> Option<&'static str> {
        self.container
    }

    /// The armed password option `name` is, and whether it is the current
    /// tool's: the tool's own (`-w`) or a cluster ending with it (`-xw`) first.
    fn armed(&self, name: &str) -> Option<(&'static str, bool)> {
        let tool = self
            .command
            .tool()
            .and_then(|tool| tool_option(tool, name))
            .filter(|(_, holds, glued)| {
                glued.is_none() && matches!(holds, Holds::Value | Holds::Word)
            })
            .map(|(flag, _, _)| (flag, true));
        tool.or_else(|| {
            self.flags
                .iter()
                .find(|flag| **flag == name)
                .map(|flag| (*flag, false))
        })
    }

    /// `-pSECRET`: an armed option, the value glued to it, and whether it is
    /// the current tool's (`-wpw`, `-xwpw`, 7z's `-ppw`).
    fn glued<'a>(&self, word: &'a str) -> Option<(&'static str, bool, &'a str)> {
        if word.starts_with("--") {
            return None;
        }
        let tool = self
            .command
            .tool()
            .and_then(|tool| tool_option(tool, word))
            .filter(|(_, holds, _)| matches!(holds, Holds::Value | Holds::Glued))
            .and_then(|(flag, _, at)| Some((flag, true, &word[at?..])));
        tool.or_else(|| {
            self.flags.iter().find_map(|flag| {
                word.strip_prefix(flag)
                    .filter(|glued| !glued.is_empty())
                    .map(|glued| (*flag, false, glued))
            })
        })
    }

    /// The current tool's option `name` is or ends that holds its password
    /// inside its value (`-passin pass:pw`, `-U user%pw`), and where it does.
    fn inner(&self, name: &str) -> Option<Holds> {
        self.command
            .tool()
            .and_then(|tool| tool_option(tool, name))
            .filter(|(_, holds, glued)| {
                glued.is_none() && matches!(holds, Holds::Prefix(_) | Holds::Separator(_))
            })
            .map(|(_, holds, _)| holds)
    }

    /// Whether `value`, handed to the armed option `flag`, is a password. The
    /// nearest known program before it decides: a password program's or a
    /// `login`'s is one whatever it looks like (`mysql -p12345`), a port
    /// program's is a port when shaped like one (`psql -p 5432`). Otherwise
    /// any but a port is. A tool's option ([`Programs::armed`]) always is.
    fn password(&self, flag: &str, value: &str) -> bool {
        if matches!(self.command, CommandPosition::Legacy(active) if active == flag) {
            return true;
        }
        match self.nearest.as_deref() {
            Some(program)
                if short_password_flag(program) == Some(flag)
                    || (program == "login" && flag == "-p") =>
            {
                true
            }
            _ => self.flags.contains(&flag) && !port(value),
        }
    }
}

/// A port, never a password: `5432`, `3306:3306`, `127.0.0.1:8080:80/tcp`.
/// A number above 65535 is no port.
fn port(value: &str) -> bool {
    static PORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[0-9.]+:)?([0-9]{1,5})(?:-[0-9]{1,5})?(?::([0-9]{1,5})(?:-[0-9]{1,5})?)?(?:/(?:tcp|udp|sctp))?$")
            .expect("a valid pattern")
    });
    let under = |number: Option<regex_lite::Match<'_>>| {
        number.is_none_or(|number| number.as_str().parse::<u32>().is_ok_and(|n| n <= 65535))
    };
    PORT.captures(value)
        .is_some_and(|port| under(port.get(1)) && under(port.get(2)))
}

/// `$name` or `${name}`: a shell variable, whatever its case.
fn shell_reference(value: &str) -> bool {
    let name = value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| value.strip_prefix('$'));
    name.is_some_and(|name| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// A shell line without its variables (`$TOKEN`, `${token}`), which the shell
/// expands at run time: only the rest can hold a literal.
fn without_shell_variables(line: &str) -> String {
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\$(?:\{[A-Za-z_][A-Za-z0-9_]*\}|[A-Za-z_][A-Za-z0-9_]*)")
            .expect("a valid pattern")
    });
    VARIABLE.replace_all(line, "").into_owned()
}

/// `-HX-Api-Key: abc`, `-H"Cookie: sid=abc"`: a header attached to `-H`.
fn attached_header(word: &str) -> Option<&str> {
    word.strip_prefix("-H")
        .filter(|rest| !rest.is_empty())
        .map(|rest| rest.trim_matches(|c| matches!(c, '"' | '\'')))
}

/// A header handed on a command line, `Name: value`: a secret when its name
/// is one, as in an API call's header map.
fn header_secret(marked: &str, strict: bool) -> bool {
    marked.split_once(':').is_some_and(|(name, value)| {
        let name = name.trim();
        (SECRET_HEADERS.contains(&name.to_ascii_lowercase().as_str()) || secret_name(name))
            && literal_value(value.trim(), strict)
    })
}

/// `-H "X-Api-Key: abc"`, `-H"Cookie: sid=abc"`, `--header='Cookie: sid=abc'`
/// inside a line: where each secret header's value is.
fn header_values(marked: &str, strict: bool) -> Vec<Range<usize>> {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?:^|\s)(?:-H\s*|--header(?:\s+|=))(?:"([^"]*)"|'([^']*)'|([^\s"']+:\s*[^\s"']*))"#,
        )
        .expect("a valid pattern")
    });
    HEADER
        .captures_iter(marked)
        .filter_map(|header| {
            let text = header.get(1).or(header.get(2)).or(header.get(3))?;
            let (name, _) = text.as_str().split_once(':')?;
            header_secret(text.as_str(), strict).then(|| {
                let start = text.start() + name.len() + 1;
                let value = &marked[start..text.end()];
                start + value.len() - value.trim_start().len()..text.end()
            })
        })
        .collect()
}

/// `Cookie: sid=abc`, `Set-Cookie: …`, `Authorization: …` written as a line of
/// its own, as a request or a response prints it: where its value is.
fn header_line(line: &str, strict: bool) -> Option<Range<usize>> {
    let start = line.len() - line.trim_start().len();
    let (name, value) = line[start..].split_once(':')?;
    let name = name.trim_end();
    if name.is_empty()
        || name.contains(char::is_whitespace)
        || !SECRET_HEADERS.contains(&name.to_ascii_lowercase().as_str())
    {
        return None;
    }
    let trimmed = value.trim();
    if !literal_value(trimmed, strict) {
        return None;
    }
    let value_start = line.len() - value.len();
    let lead = value.len() - value.trim_start().len();
    Some(value_start + lead..value_start + lead + trimmed.len())
}

/// `"auth": "abc"` written inside a line that is not JSON itself
/// (`curl -d '{"auth": "abc"}'`): a JSON pair under a secret's name, read as
/// JSON only. A quoted key after `{`, `,` or `[`, and a scalar value: a quoted
/// string, a number, or an array of them. An object, a jq path
/// (`.access_token`) or a variable (`$t`, `"${token}"`) is no literal. JSON
/// escaped inside a shell word (`"{\"auth\": …}"`) is read unescaped too; its
/// objects only so, since an escaped quote does not open a string. Where each
/// such value is in `marked`: the export masks the field, the audit the value.
fn keyed_pair(marked: &str, strict: bool) -> Vec<Range<usize>> {
    let mut found = single_quoted_pairs(marked);
    let (unescaped, map) = unescape_quotes_mapped(marked);
    if unescaped.len() == marked.len() {
        found.extend(keyed_pairs(marked, strict, true));
        return found;
    }
    found.extend(keyed_pairs(marked, strict, false));
    // A value holds no backslash: its bytes are consecutive in `marked`.
    found.extend(
        keyed_pairs(&unescaped, strict, true)
            .into_iter()
            .filter(|range| !range.is_empty())
            .map(|range| map[range.start]..map[range.end]),
    );
    found
}

/// A dict as Python's `repr` or Node's `util.inspect` prints it (`{'Name':
/// '/prod/db/password', 'Value': 'x'}`, `{ Name: 'DB_PASSWORD', Value: 'x' }`)
/// or a YAML flow mapping (`- {name: DB_PASSWORD, value: x}`): its pairs read
/// as JSON pairs. A printed dict is structure, not prose: any literal under a
/// secret's name counts. Two readings, both kept: quotes swapped in place, and
/// [`printed_as_json`].
fn single_quoted_pairs(marked: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    if marked.contains('\'') {
        let swapped: String = marked
            .chars()
            .map(|c| match c {
                '\'' => '"',
                '"' => '\'',
                c => c,
            })
            .collect();
        found = keyed_pairs(&swapped, true, true);
    }
    if let Some((json, map)) = printed_as_json(marked) {
        found.extend(
            keyed_pairs(&json, true, true)
                .into_iter()
                .filter(|range| !range.is_empty())
                .map(|range| map[range.start]..map[range.end]),
        );
    }
    found
}

/// A printed dict written as JSON, and where each byte comes from in `text`
/// (`None` when nothing changes or no brace opens): a single-quoted string
/// double-quoted (`'it"s'` as `"it\"s"`), a bare key quoted (`{ Name: …`),
/// and in a mapping opening its line, after `- `, a key or `[`, a bare value
/// too (`{name: x, value: y}`). `None`, `null`, booleans and numbers stay as
/// written. A string ends with its line, and an apostrophe between two
/// letters opens none (`Here's {…}`). One pass.
fn printed_as_json(text: &str) -> Option<(String, Vec<usize>)> {
    if !text.contains('{') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut map: Vec<usize> = Vec::with_capacity(text.len());
    let mut changed = false;
    // The quote of the string being read, and whether each open brace reads
    // bare values.
    let mut string: Option<u8> = None;
    let mut flows: Vec<bool> = Vec::new();
    let last_mark = |out: &str| out.trim_end().bytes().last();
    let push = |out: &mut String, map: &mut Vec<usize>, piece: &str, from: usize| {
        out.push_str(piece);
        map.extend(std::iter::repeat_n(from, piece.len()));
    };
    // A piece of `text` as it is, each byte mapped to itself.
    let copy = |out: &mut String, map: &mut Vec<usize>, range: Range<usize>| {
        out.push_str(&text[range.clone()]);
        map.extend(range);
    };
    let mut index = 0usize;
    while index < text.len() {
        let c = text[index..].chars().next().unwrap_or(' ');
        let width = c.len_utf8();
        if c == '\n' {
            string = None;
        }
        match (string, c) {
            (Some(_), '\\') if index + 1 < text.len() => {
                let next = bytes[index + 1];
                if string == Some(b'\'') && next == b'\'' {
                    push(&mut out, &mut map, "'", index);
                    changed = true;
                } else if next.is_ascii() {
                    out.push('\\');
                    map.push(index);
                    out.push(next as char);
                    map.push(index + 1);
                } else {
                    out.push('\\');
                    map.push(index);
                    index += 1;
                    continue;
                }
                index += 2;
                continue;
            }
            (Some(b'\''), '\'') => {
                push(&mut out, &mut map, "\"", index);
                string = None;
                changed = true;
            }
            (Some(b'\''), '"') => {
                push(&mut out, &mut map, "\\\"", index);
                changed = true;
            }
            (Some(b'"'), '"') => {
                push(&mut out, &mut map, "\"", index);
                string = None;
            }
            (Some(_), _) => copy(&mut out, &mut map, index..index + width),
            (None, '\'')
                if text[..index].ends_with(|c: char| c.is_alphabetic())
                    && text[index + 1..].starts_with(|c: char| c.is_alphabetic()) =>
            {
                push(&mut out, &mut map, "'", index);
            }
            (None, '\'') => {
                push(&mut out, &mut map, "\"", index);
                string = Some(b'\'');
                changed = true;
            }
            (None, '"') => {
                push(&mut out, &mut map, "\"", index);
                string = Some(b'"');
            }
            (None, '{') => {
                // What its line holds before it, read back over blanks only.
                let lead = out.trim_end_matches([' ', '\t']);
                let last = lead.chars().last();
                let item = last == Some('-') && {
                    let before = lead[..lead.len() - 1].trim_end_matches([' ', '\t']);
                    before.is_empty() || before.ends_with('\n')
                };
                let flow = flows.last().copied().unwrap_or(false)
                    || item
                    || matches!(last, None | Some('\n' | ':' | '[' | ','));
                flows.push(flow);
                push(&mut out, &mut map, "{", index);
            }
            (None, '}') => {
                flows.pop();
                push(&mut out, &mut map, "}", index);
            }
            (None, c)
                if (c.is_ascii_alphabetic() || c == '_' || c == '$')
                    && matches!(last_mark(&out), Some(b'{' | b',')) =>
            {
                let end = text[index..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                    .map_or(text.len(), |end| index + end);
                let after = text[end..].trim_start_matches([' ', '\t']);
                let key = after.starts_with(':') && !after.starts_with("::");
                if key {
                    push(&mut out, &mut map, "\"", index);
                    changed = true;
                }
                copy(&mut out, &mut map, index..end);
                if key {
                    push(&mut out, &mut map, "\"", end);
                }
                index = end;
                continue;
            }
            (None, ':') if flows.last() == Some(&true) && last_mark(&out) == Some(b'"') => {
                push(&mut out, &mut map, ":", index);
                let rest = &text[index + 1..];
                let blank = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                let value_at = index + 1 + blank;
                let starts_bare =
                    text[value_at..].starts_with(|c: char| !"'\"{}[],\n\r.$&*|>%`".contains(c));
                // A path, a reference, an alias or a tag is no literal (`{"token":
                // .access_token}`). Read up to what ends a flow scalar, once:
                // the value is consumed whole when bare.
                let value_end = if starts_bare {
                    text[value_at..]
                        .find([',', '}', '{', '[', ']', '\n'])
                        .map_or(text.len(), |end| value_at + end)
                } else {
                    value_at
                };
                let value = text[value_at..value_end].trim_end();
                let bare = !value.is_empty()
                    && !json_number(value)
                    && !matches!(
                        value,
                        "None" | "null" | "undefined" | "true" | "false" | "True" | "False" | "~"
                    );
                if bare {
                    copy(&mut out, &mut map, index + 1..value_at);
                    push(&mut out, &mut map, "\"", value_at);
                    for (at, c) in value.char_indices() {
                        if matches!(c, '"' | '\\') {
                            push(&mut out, &mut map, "\\", value_at + at);
                        }
                        let at = value_at + at;
                        copy(&mut out, &mut map, at..at + c.len_utf8());
                    }
                    push(&mut out, &mut map, "\"", value_at + value.len());
                    changed = true;
                    index = value_at + value.len();
                    continue;
                }
            }
            _ => copy(&mut out, &mut map, index..index + width),
        }
        index += width;
    }
    map.push(text.len());
    changed.then_some((out, map))
}

/// Whether `value` is a JSON number whole (`3306`, `-1.5e3`), not a word a
/// digit starts (`8f3a…`).
fn json_number(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        && value.parse::<f64>().is_ok()
}

/// A YAML mapping that pairs a name with its value over several lines, as a
/// Kubernetes `env:` list writes it (`- name: DB_PASSWORD⏎  value: hunter2`):
/// a [`HOLDERS`] key beside a [`NAMERS`] key naming a secret or a user is read
/// under that name, as in JSON. Siblings are the keys of one indentation
/// inside one list item; `valueFrom` and nested mappings are other keys. A
/// block scalar (`value: |`) runs over the lines indented past its key. One
/// pass over the lines.
fn yaml_named_values(marked: &str) -> Vec<Range<usize>> {
    struct Block {
        column: usize,
        secret: Option<String>,
        user: Option<String>,
        holders: Vec<Range<usize>>,
    }
    let finish = |block: Block, marked: &str, found: &mut Vec<Range<usize>>| {
        for holder in block.holders {
            let value = &marked[holder.clone()];
            if value.trim().is_empty() {
                continue;
            }
            let masked = match (&block.secret, &block.user) {
                (Some(name), _) => {
                    !shell_reference(value.trim())
                        && literal_value(value, true)
                        && !working_directory(name, value)
                }
                (None, Some(name)) => user_secret(UserSite::Key(name), value.trim()),
                (None, None) => false,
            };
            if masked {
                found.push(holder);
            }
        }
    };
    let (mut stack, mut found): (Vec<Block>, Vec<Range<usize>>) = (Vec::new(), Vec::new());
    // The scalar being read over the lines after its key, and the column of
    // its key.
    #[derive(Clone, Copy)]
    enum Scalar {
        /// `value:⏎  hunter2`: a key, an item or a comment ends it.
        Plain,
        /// `value: |`: every deeper line is its text, `#…` too.
        Block,
        /// `value: "a⏎  b"`: it runs to its closing quote.
        Quoted(u8),
    }
    let mut scalar: Option<(usize, Scalar)> = None;
    let mut at = 0usize;
    for line in marked.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let rest = body.trim_start_matches(' ');
        let indent = body.len() - rest.len();
        if rest.trim().is_empty() {
            continue;
        }
        if let Some((column, kind)) = scalar {
            let new_item = rest.starts_with("- ") || rest == "-" || yaml_key(rest).is_some();
            if let Scalar::Quoted(quote) = kind {
                // Inside its quotes a value runs to the closing one, over keys
                // and items deeper than its own; an item or a key at or left
                // of its key ends it unclosed (`"C:\build\"`).
                if indent > column || !new_item {
                    let close = closing_quote(rest, quote);
                    if let Some(holder) = stack.last_mut().and_then(|top| top.holders.last_mut()) {
                        holder.end = start + close.map_or(body.len(), |close| indent + close);
                    }
                    if close.is_some() {
                        scalar = None;
                    }
                    continue;
                }
                scalar = None;
            }
            // A tab-indented line is deeper than any key, as a reader sees it.
            let deeper = indent > column || rest.starts_with('\t');
            let text_at = body.len() - rest.trim_start().len();
            // A comment line is no text, at any indent, and ends nothing; a
            // block scalar's deeper `#…` line is its text.
            if rest.trim_start().starts_with('#') && (!deeper || matches!(kind, Scalar::Plain)) {
                continue;
            }
            let text = matches!(kind, Scalar::Block) || !new_item;
            if deeper && text {
                if let Some(holder) = stack.last_mut().and_then(|top| top.holders.last_mut()) {
                    if holder.start == holder.end {
                        holder.start = start + text_at;
                    }
                    holder.end = start + body.len();
                }
                continue;
            }
            scalar = None;
        }
        if rest.starts_with('#') {
            continue;
        }
        let (column, rest, item) = match rest.strip_prefix('-') {
            Some(after) if after.is_empty() || after.starts_with(' ') => {
                let key = after.trim_start_matches(' ');
                (indent + 1 + after.len() - key.len(), key, true)
            }
            _ => (indent, rest, false),
        };
        let key = yaml_key(rest);
        // A line at a column ends the deeper mappings, and an item or a line
        // that is no key also ends the one at its own column.
        while let Some(top) = stack.pop() {
            if top.column > column || (top.column == column && (item || key.is_none())) {
                finish(top, marked, &mut found);
            } else {
                stack.push(top);
                break;
            }
        }
        let Some((key, value_at)) = key else {
            continue;
        };
        if stack.last().is_none_or(|top| top.column != column) {
            stack.push(Block {
                column,
                secret: None,
                user: None,
                holders: Vec::new(),
            });
        }
        let Some(block) = stack.last_mut() else {
            continue;
        };
        let offset = start + body.len() - rest.len() + value_at;
        let raw = &rest[value_at..];
        let lead = raw.len() - raw.trim_start().len();
        let (value, closed) = yaml_scalar(raw.trim_start(), offset + lead);
        let lowered = key.to_ascii_lowercase();
        if NAMERS.contains(&lowered.as_str()) {
            let name = &marked[value.clone()];
            if block.secret.is_none() && named_secret(name) {
                block.secret = Some(name.to_owned());
            } else if block.user.is_none() && named_user(name) {
                block.user = Some(name.to_owned());
            }
        } else if holds_its_parent(key) {
            let text = &marked[value.clone()];
            let folded = text.starts_with(['|', '>'])
                && text[1..]
                    .bytes()
                    .all(|b| matches!(b, b'-' | b'+' | b'0'..=b'9'));
            let quote = raw
                .trim_start()
                .bytes()
                .next()
                .filter(|b| matches!(b, b'"' | b'\''));
            if folded || (text.is_empty() && quote.is_none()) {
                let kind = if folded { Scalar::Block } else { Scalar::Plain };
                scalar = Some((column, kind));
                block.holders.push(start + body.len()..start + body.len());
            } else {
                if let (Some(quote), false) = (quote, closed) {
                    scalar = Some((column, Scalar::Quoted(quote)));
                }
                block.holders.push(value);
            }
        }
    }
    while let Some(top) = stack.pop() {
        finish(top, marked, &mut found);
    }
    found
}

/// `key: value` or `"key": value` opening a YAML line: the key, and where its
/// value starts in `line`.
fn yaml_key(line: &str) -> Option<(&str, usize)> {
    let (key, after) = match line.as_bytes().first() {
        Some(&quote @ (b'"' | b'\'')) => {
            let close = line[1..].find(quote as char)? + 1;
            (&line[1..close], close + 1)
        }
        _ => {
            let end = line
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
                .unwrap_or(line.len());
            (&line[..end], end)
        }
    };
    let rest = line[after..].strip_prefix(':')?;
    (!key.is_empty() && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then_some((key, after + 1))
}

/// Where the scalar `raw` (starting at `offset`) holds its value, and whether
/// it ends on its line: inside its quotes, to its first closing one (`'…'`
/// doubles a quote, `"…"` escapes one), to the end of the line when none
/// closes them; else before a ` #` comment.
fn yaml_scalar(raw: &str, offset: usize) -> (Range<usize>, bool) {
    match raw.as_bytes().first() {
        Some(&quote @ (b'"' | b'\'')) => {
            let inner = &raw[1..];
            match closing_quote(inner, quote) {
                Some(end) => (offset + 1..offset + 1 + end, true),
                None => (offset + 1..offset + 1 + inner.trim_end().len(), false),
            }
        }
        _ => {
            let end = raw.find(" #").unwrap_or(raw.len());
            (offset..offset + raw[..end].trim_end().len(), true)
        }
    }
}

/// Where the quote closing a YAML scalar opened before `text` sits in it.
fn closing_quote(text: &str, quote: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if quote == b'"' => index += 1,
            b'\'' if quote == b'\'' && bytes.get(index + 1) == Some(&b'\'') => index += 1,
            byte if byte == quote => return Some(index),
            _ => {}
        }
        index += 1;
    }
    None
}

/// The values the readers of a whole text find over its lines, which a
/// reading line by line misses: YAML name/value pairs and printed dicts
/// split over lines. For the audit and stored agent output.
pub(crate) fn text_secret_values(text: &str) -> Vec<Range<usize>> {
    if !text.contains(':') {
        return Vec::new();
    }
    let (marked, map) = mark_references_mapped(text);
    let mut found = yaml_named_values(&marked);
    found.extend(single_quoted_pairs(&marked));
    found
        .into_iter()
        .filter(|range| !range.is_empty())
        .map(|range| map[range.start]..map[range.end])
        .collect()
}

/// `text` with each `\"` read as `"`, and where each byte of the result comes
/// from in `text` (an escape: where it starts), one more for the end.
fn unescape_quotes_mapped(text: &str) -> (String, Vec<usize>) {
    let mut unescaped = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len());
    if !text.contains("\\\"") {
        return (text.to_owned(), (0..=text.len()).collect());
    }
    // Escaped JSON: `\\` is a backslash as `\"` a quote, read left to right
    // (`\"p@ss\\\"word\"` holds the JSON string `"p@ss\"word"`).
    let mut at = 0usize;
    while let Some(found) = text[at..].find('\\').map(|found| at + found) {
        unescaped.push_str(&text[at..found]);
        map.extend(at..found);
        match text.as_bytes().get(found + 1) {
            Some(&escaped @ (b'"' | b'\\')) => {
                unescaped.push(escaped as char);
                map.push(found);
                at = found + 2;
            }
            _ => {
                unescaped.push('\\');
                map.push(found);
                at = found + 1;
            }
        }
    }
    unescaped.push_str(&text[at..]);
    map.extend(at..=text.len());
    (unescaped, map)
}

/// [`keyed_pair`] on `text`, as ranges of `text`; `objects`: read the objects
/// under a secret's name and the name/value pairs too.
fn keyed_pairs(text: &str, strict: bool, objects: bool) -> Vec<Range<usize>> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"[{,\[]\s*\\?"([A-Za-z_][A-Za-z0-9_.\-]*)\\?"\s*:\s*"#,
            r#"(?:\\?"([^"\\]*)\\?"|(-?[0-9][0-9.eE+\-]*)|\[([^\]]*)\])"#,
        ))
        .expect("a valid pattern")
    });
    // Read as JSON, a value runs over its escapes (`"p@ss\"word"`).
    static JSON_PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"[{,\[]\s*\\?"([A-Za-z_][A-Za-z0-9_.\-]*)\\?"\s*:\s*"#,
            r#"(?:"((?:[^"\\]|\\.)*)"|(-?[0-9][0-9.eE+\-]*)|\[([^\]]*)\])"#,
        ))
        .expect("a valid pattern")
    });
    static ITEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\\?"([^"\\]*)\\?"|(-?[0-9][0-9.eE+\-]*)"#).expect("a valid pattern")
    });
    // An object under a key: `{"secret": {"value": "abc"}}`.
    static OBJECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\\?"([A-Za-z_][A-Za-z0-9_.\-]*)\\?"\s*:\s*\{"#).expect("a valid pattern")
    });
    // `{"Name": "DB_PASSWORD", "Value": "abc"}`: a name/value pair.
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\\?"(?i:name|key|parameterkey)\\?"\s*:\s*\\?"([^"\\]*)\\?""#)
            .expect("a valid pattern")
    });
    let literal = |value: &str| !shell_reference(value) && literal_value(value, strict);
    let holds_a_literal =
        |pair: &regex_lite::Captures<'_>| match (pair.get(2).or(pair.get(3)), pair.get(4)) {
            (Some(value), _) => literal(value.as_str()),
            (None, Some(items)) => ITEM.captures_iter(items.as_str()).any(|item| {
                item.get(1)
                    .or(item.get(2))
                    .is_some_and(|item| literal(item.as_str()))
            }),
            (None, None) => false,
        };
    let user_value = |name: &str, pair: &regex_lite::Captures<'_>| {
        pair.get(2)
            .is_some_and(|value| user_secret(UserSite::Key(name), value.as_str()))
    };
    let value_of = |pair: &regex_lite::Captures<'_>| {
        pair.get(2)
            .or(pair.get(3))
            .or(pair.get(4))
            .map(|value| value.range())
    };
    let pair = if objects { &*JSON_PAIR } else { &*PAIR };
    let pairs: Vec<regex_lite::Captures<'_>> = pair.captures_iter(text).collect();
    // A pair under a secret's own name, or `user:password` under a user's.
    let mut found: Vec<Range<usize>> = pairs
        .iter()
        .filter(|pair| {
            (secret_key(&pair[1])
                && holds_a_literal(pair)
                && !pair
                    .get(2)
                    .is_some_and(|value| working_directory(&pair[1], value.as_str())))
                || (user_field(&pair[1]) && user_value(&pair[1], pair))
        })
        .filter_map(value_of)
        .collect();
    if !objects {
        return found;
    }
    // Every object of the text, read once (Y9: one walk per object was
    // quadratic on a line of unclosed braces).
    let mut braces = braces(text);
    for object in OBJECT.captures_iter(text) {
        let open = object.get(0).map_or(0, |all| all.end() - 1);
        if let Ok(at) = braces.binary_search_by_key(&open, |brace| brace.open) {
            braces[at].key = Some(object[1].to_owned());
        }
    }
    // The objects holding a `name`/`key` naming a secret or a user.
    let names: Vec<regex_lite::Captures<'_>> = NAMED.captures_iter(text).collect();
    let owners = enclosing(
        &braces,
        names
            .iter()
            .map(|named| named.get(0).map_or(0, |all| all.start())),
    );
    let mut names_secret: Vec<Option<&str>> = vec![None; braces.len()];
    let mut names_user: Vec<Option<&str>> = vec![None; braces.len()];
    for (named, owner) in names.iter().zip(owners) {
        if let Some(owner) = owner {
            let name = named.get(1).map_or("", |name| name.as_str());
            // Another secret's name wins over `PWD`, whose path is no secret.
            if named_secret(name)
                && names_secret[owner].is_none_or(|known| working_directory(known, "/"))
            {
                names_secret[owner] = Some(name);
            }
            if names_user[owner].is_none() && named_user(name) {
                names_user[owner] = Some(name);
            }
        }
    }
    // Parents come first: what an object inherits is known when it is read.
    // `reach`: its pairs are a secret's, but an ordinary field's (`{"secret":
    // {"value": "abc"}}`, `{"name": "DB_PASSWORD", "value": {"plain": "abc"}}`).
    let mut under_secret: Vec<Option<&str>> = vec![None; braces.len()];
    let mut under_user: Vec<Option<&str>> = vec![None; braces.len()];
    let mut reach = vec![false; braces.len()];
    for index in 0..braces.len() {
        let parent = braces[index].parent;
        let inherited = |flags: &[bool]| parent.is_some_and(|parent| flags[parent]);
        let key = braces[index].key.as_deref();
        under_secret[index] =
            names_secret[index].or(parent.and_then(|parent| under_secret[parent]));
        under_user[index] = names_user[index].or(parent.and_then(|parent| under_user[parent]));
        reach[index] = key.is_some_and(secret_key)
            || (key.is_some_and(holds_its_parent)
                && parent.is_some_and(|parent| under_secret[parent].is_some()))
            || (inherited(&reach) && !key.is_some_and(ordinary_field));
    }
    let owners = enclosing(
        &braces,
        pairs
            .iter()
            .map(|pair| pair.get(0).map_or(0, |all| all.start())),
    );
    for (pair, owner) in pairs.iter().zip(owners) {
        let Some(owner) = owner else {
            continue;
        };
        let key = &pair[1];
        if (reach[owner] && !ordinary_field(key) && holds_a_literal(pair))
            || (holds_its_parent(key)
                && (under_secret[owner].is_some_and(|name| {
                    holds_a_literal(pair)
                        && !pair
                            .get(2)
                            .is_some_and(|value| working_directory(name, value.as_str()))
                }) || under_user[owner].is_some_and(|name| user_value(name, pair))))
        {
            found.extend(value_of(pair));
        }
    }
    found
}

/// An object of a text read by [`keyed_pairs`]: where it opens and closes (or
/// the end of the text), the object around it, the key it is the value of.
struct Brace {
    open: usize,
    close: usize,
    parent: Option<usize>,
    key: Option<String>,
}

/// The objects of `text`, in the order they open, in one pass. A brace inside
/// a JSON string (`"pa}ss"`) is text; an object never closed runs to the end.
fn braces(text: &str) -> Vec<Brace> {
    let (mut braces, mut stack): (Vec<Brace>, Vec<usize>) = (Vec::new(), Vec::new());
    let (mut string, mut escaped) = (false, false);
    for (index, byte) in text.bytes().enumerate() {
        if string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' if !stack.is_empty() => string = true,
            b'{' => {
                braces.push(Brace {
                    open: index,
                    close: text.len(),
                    parent: stack.last().copied(),
                    key: None,
                });
                stack.push(braces.len() - 1);
            }
            b'}' => {
                if let Some(top) = stack.pop() {
                    braces[top].close = index + 1;
                }
            }
            _ => {}
        }
    }
    braces
}

/// For each position (in increasing order), the innermost object around it.
fn enclosing(braces: &[Brace], positions: impl Iterator<Item = usize>) -> Vec<Option<usize>> {
    let (mut stack, mut next): (Vec<usize>, usize) = (Vec::new(), 0);
    positions
        .map(|at| {
            while next < braces.len() && braces[next].open <= at {
                while stack
                    .last()
                    .is_some_and(|&top| braces[top].close <= braces[next].open)
                {
                    stack.pop();
                }
                stack.push(next);
                next += 1;
            }
            while stack.last().is_some_and(|&top| braces[top].close <= at) {
                stack.pop();
            }
            stack.last().copied()
        })
        .collect()
}

/// A key that names no content of its own ([`HOLDERS`]).
fn holds_its_parent(key: &str) -> bool {
    HOLDERS.contains(&key.to_ascii_lowercase().as_str())
}

/// Whether a command line, read word by word, hands a literal to an option or
/// a variable that names a secret: `--token abc`, `--password=abc`,
/// `DB_PASSWORD=abc`, `curl -u user:pass`, `sshpass -p abc`, `mysql -pabc`.
/// `program` is the binary the line is handed to, when it is not in the line.
fn secret_flag(line: &str, program: Option<&str>, strict: bool) -> bool {
    secret_flag_after(line, Programs::new(program), strict)
}

/// [`secret_flag`], with the password options armed before the line.
fn secret_flag_after(line: &str, armed: Programs, strict: bool) -> bool {
    let marked = mark_references(line);
    !keyed_pair(&marked, strict).is_empty()
        || !yaml_named_values(&marked).is_empty()
        || !header_values(&marked, strict).is_empty()
        || marked
            .split('\n')
            .any(|line| header_line(line, strict).is_some())
        || !word_values(&marked, armed, strict, !strict).is_empty()
}

/// The byte ranges of `line` its reader takes for a secret value
/// (rules B and C, a secret option or `NAME=value`, a secret header, a JSON
/// pair under a secret's name, escaped in a shell word too), sorted and apart:
/// the audit masks these, where the export masks the field holding one
/// ([`secret_flag`], read as free text). One reader for both sides.
pub(crate) fn line_secret_values(line: &str) -> Vec<Range<usize>> {
    let mut apart: Vec<Range<usize>> = Vec::new();
    for range in line_secret_ranges(line) {
        match apart.last_mut() {
            Some(last) if range.start < last.end => last.end = last.end.max(range.end),
            _ => apart.push(range),
        }
    }
    apart
}

/// [`line_secret_values`] each as its reader found it, sorted by start and
/// possibly overlapping (r16: the audit merge reads each on its own).
pub(crate) fn line_secret_ranges(line: &str) -> Vec<Range<usize>> {
    tagged_line_secret_ranges(line)
        .into_iter()
        .map(|(range, _)| range)
        .collect()
}

/// [`line_secret_ranges`], each saying whether a word reader found it (r17):
/// a word or option value is its own whole, which no quote in it ends.
pub(crate) fn tagged_line_secret_ranges(line: &str) -> Vec<(Range<usize>, bool)> {
    if line.trim().is_empty() {
        return Vec::new();
    }
    let (marked, map) = mark_references_mapped(line);
    let mut ranges: Vec<(Range<usize>, bool)> = keyed_pair(&marked, false)
        .into_iter()
        .map(|range| (range, false))
        .collect();
    let words = word_values(&marked, Programs::new(None), false, false);
    ranges.extend(words.into_iter().map(|range| (range, true)));
    let headers = header_values(&marked, false).into_iter();
    ranges.extend(
        headers
            .chain(header_line(&marked, false))
            .map(|range| (range, false)),
    );
    let mut ranges: Vec<(Range<usize>, bool)> = ranges
        .into_iter()
        .map(|(range, word)| (map[range.start]..map[range.end], word))
        .collect();
    ranges.sort_by_key(|(range, _)| range.start);
    ranges
}

/// r17 — the coarse reader over lines a trailing `\` or an open quote joins
/// (`mysql -h db \⏎ -phunter2`): the per-line readers read them apart.
pub(crate) fn joined_line_values(text: &str) -> Vec<Range<usize>> {
    let (marked, map) = mark_references_mapped(text);
    credential_values(&marked, &Programs::default(), false)
        .into_iter()
        .map(|range| map[range.start]..map[range.end])
        .collect()
}

/// What a shell writes around a word: quotes, a subshell's parentheses, `;`,
/// and the backslash of a quote escaped inside a `-c "…"` string (Y3: `sh -c
/// "sh -c \"mysql -p…\""`).
const WORD_EDGES: &[char] = &['"', '\'', '`', '(', ')', ';', '\\'];

/// Options whose next word is their value (a host, a user, a file, a name):
/// that word is no program ([`Programs::reads`]; Y2: `mysql -h docker -p…`,
/// Y-A: `docker run --name mysql -p 3306:3306`). `-e` is left out:
/// a flag of its own for `sshpass -e ssh -p 2222`, `bash -e`, `echo -e`.
const VALUE_OPTIONS: &[&str] = &[
    "-h",
    "--host",
    "-l",
    "-u",
    "--user",
    "-P",
    "--port",
    "--name",
    "-f",
    "--file",
    "-w",
    "--workdir",
    "-v",
    "--volume",
    "-o",
    "-n",
    "--namespace",
    "-D",
    "--database",
    "-S",
    "--socket",
    "--config",
];

/// The values a command line, read word by word, hands to an option or a
/// variable that names a secret, as byte ranges of `marked`: `--token abc`,
/// `--password=abc`, `DB_PASSWORD=abc`, `curl -u user:pass`, `sshpass -p abc`,
/// `mysql -pabc`. `free_text`: a field of free text, where a bare word after
/// a password option is its value only on a line that reads as a command.
fn word_values(marked: &str, armed: Programs, strict: bool, free_text: bool) -> Vec<Range<usize>> {
    // Each word, without what the shell writes around it, and where it starts.
    let words: Vec<(&str, &str, usize)> = marked
        .split_whitespace()
        .map(|raw| {
            let at = raw.as_ptr() as usize - marked.as_ptr() as usize;
            let text = raw.trim_start_matches(WORD_EDGES);
            (
                raw,
                text.trim_end_matches(WORD_EDGES),
                at + raw.len() - text.len(),
            )
        })
        .collect();
    let mut found = Vec::new();
    // r16: the coarse reader's values, unioned with this one's.
    let coarse = credential_values(marked, &armed, strict);
    let mut programs = armed;
    let mut option_value = false;
    // The commands a `$(…)`, `<(…)` or backtick substitution interrupted.
    let mut outer: Vec<(Programs, bool)> = Vec::new();
    // r15: once a substitution reads ambiguously, nothing closes any more.
    let mut frozen = false;
    // r17: an operator inside quotes is text (`-H "X: a | b"`).
    let quoted = operator_quotes(marked);
    let commands: std::cell::OnceCell<Vec<bool>> = std::cell::OnceCell::new();
    let command_at = |at: usize| !free_text || commands.get_or_init(|| command_bytes(marked))[at];
    for (index, &(raw, word, at)) in words.iter().enumerate() {
        let start = raw.as_ptr() as usize - marked.as_ptr() as usize;
        // `a && b`, `a; b`, `a | b`, `a & b`: a new command, with options of its own.
        if matches!(raw, "&&" | "||" | "|" | ";" | "&") && !quoted[start] {
            programs = Programs::new(None);
            option_value = false;
            continue;
        }
        if word.is_empty() {
            // A lone backtick or `)` still opens or closes a substitution.
            substitutions(
                raw,
                &mut programs,
                &mut outer,
                &mut option_value,
                &mut frozen,
            );
            continue;
        }
        let in_container = programs.container().is_some();
        let ends_command = raw.ends_with(';') && !quoted[start + raw.len() - 1];
        let pick = |index: usize| {
            words
                .get(index)
                .filter(|(raw, next, _)| {
                    !ends_command
                        && !next.is_empty()
                        && !known_flag(next)
                        && !matches!(*raw, "&&" | "||" | "|" | ";")
                })
                .map(|&(_, next, at)| (next, at..at + next.len()))
        };
        // `--password = hunter2`: a lone `=` or `:` sets the value apart; with
        // no literal after it, it is read as the value.
        let next = match words.get(index + 1) {
            Some((_, "=" | ":", _)) => pick(index + 2)
                .filter(|(value, _)| literal_value(value, strict))
                .or_else(|| pick(index + 1)),
            _ => pick(index + 1),
        };
        let (name, inline) = match word.split_once('=') {
            // `--token="{{x}}"`: the quotes are the shell's.
            Some((name, value)) => {
                let trimmed = value.trim_start_matches(['"', '\'']);
                let start = at + name.len() + 1 + value.len() - trimmed.len();
                let trimmed = trimmed.trim_end_matches(['"', '\'']);
                (name, Some((trimmed, start..start + trimmed.len())))
            }
            None => (word, None),
        };
        let value = if takes_no_value(name) {
            inline.clone()
        } else {
            inline.clone().or(next.clone())
        };
        let literal = |value: &str| literal_value(value, strict);
        let inline_value = inline.is_some();
        let hit = if word.starts_with('-') {
            let short_value = if let Some((flag, tool)) = programs.armed(name) {
                value
                    .clone()
                    .map(|(value, range)| (flag, tool, value, range))
            } else {
                programs.glued(word).map(|(flag, tool, glued)| {
                    // r17: `-p'pw'`, the quote is the shell's.
                    let glued = glued.trim_start_matches(['"', '\'']);
                    (
                        flag,
                        tool,
                        glued,
                        at + word.len() - glued.len()..at + word.len(),
                    )
                })
            };
            if secret_name(name)
                && value.as_ref().is_some_and(|(value, _)| {
                    (literal(value) || (password_word(name, value) && command_at(at)))
                        && !working_directory(name, value)
                })
            {
                value.map(|(_, range)| range)
            } else if let Some((_, _, _, range)) = short_value.filter(|(flag, tool, value, _)| {
                // r23: a tool's option takes a password whatever its shape.
                literal(value)
                    && match tool {
                        true => value.chars().any(char::is_alphanumeric),
                        false => programs.password(flag, value),
                    }
            }) {
                Some(range)
            } else if (matches!(name, "-u" | "--user") || user_field(name))
                && value.as_ref().is_some_and(|(value, _)| {
                    let container = programs.container();
                    user_secret(UserSite::Option { name, container }, value)
                })
            {
                value.map(|(_, range)| range)
            } else if !inline_value
                && word.len() > 2
                && !word.starts_with("--")
                && word.strip_prefix("-u").is_some_and(|glued| {
                    let container = programs.container();
                    // `-u):$(id` closes `$(id -u)`: shell syntax, no glued user.
                    !glued.starts_with(')')
                        && user_secret(
                            UserSite::Option {
                                name: "-u",
                                container,
                            },
                            glued,
                        )
                })
            {
                Some(at + 2..at + word.len())
            } else if let Some((_, range)) = programs
                .clustered_user(word)
                .and_then(|start| match &word[start..] {
                    "" => next.clone(),
                    glued => Some((glued, at + start..at + word.len())),
                })
                .filter(|(value, _)| {
                    let container = programs.container();
                    user_secret(
                        UserSite::Option {
                            name: "-u",
                            container,
                        },
                        value,
                    )
                })
            {
                Some(range)
            } else {
                attached_header(word)
                    .filter(|header| header_secret(header, strict))
                    .and_then(|_| word.find(':'))
                    .map(|colon| at + colon + 1..at + word.len())
            }
        } else {
            // `DB_PASSWORD=value command`; a `{{…}}` in the name is resolved
            // at run time and leaves its secret word.
            let assigned = |name: &str, value: &str| {
                let name = name.replace("{{}}", "");
                name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && secret_name(&name)
                    && literal_value(value, strict)
                    && !working_directory(&name, value)
            };
            match inline.filter(|(value, _)| assigned(name, value)) {
                Some((_, range)) => Some(range),
                // A form body or a query (`log=admin&pwd=hunter2`): its later pairs.
                None => {
                    // r17: `N=$(DBPWD=hunter2 mysql …`, an assignment opening a
                    // substitution.
                    found.extend(word.rfind(['(', '`']).and_then(|open| {
                        let (name, value) = word[open + 1..].split_once('=')?;
                        let start = at + open + 1 + name.len() + 1;
                        assigned(name, value).then_some(start..at + word.len())
                    }));
                    None
                }
            }
        };
        found.extend(hit);
        found.extend(form_pairs(word, at, strict));
        // r14: a container option's value is its value even shaped like an
        // option (`-e -h curlimages/curl`): pflag takes the next word.
        let value_word = option_value && in_container;
        if !option_value {
            programs.option(name);
        }
        programs.command.read(word);
        if programs.reads(word, option_value) {
            programs.read(word);
        }
        option_value = !value_word && !inline_value && programs.takes_value(name);
        substitutions(
            raw,
            &mut programs,
            &mut outer,
            &mut option_value,
            &mut frozen,
        );
        if ends_command {
            programs = Programs::new(None);
        } else if let Some(tail) = unquoted_tail(raw, &quoted[start..]) {
            // `-e A=1&&curl -u …`, `-e "A=1"&&curl`, `$(echo a)&&curl` (its close
            // resumed the container), r23 `-nodes&&curl -k`: the operator
            // starts a new command.
            programs = Programs::new(program_word(tail.trim_matches(WORD_EDGES)));
            option_value = false;
        }
    }
    found.extend(coarse);
    found
}

/// A form body or a query inside one word, as byte ranges from `at`: each
/// `name=value` after a `?` or a `&` (`url?password=x`, `log=a&pwd=x`), and
/// the first one an option is handed in the same word (`--data='pwd=x'`,
/// `-d'a=1&pwd=x'`), when its name is a secret's.
fn form_pairs(word: &str, at: usize, strict: bool) -> Vec<Range<usize>> {
    let opening = word
        .strip_prefix('-')
        .and_then(|_| word.find(['=', '\'', '"']))
        .map(|open| open + 1);
    let mut found = Vec::new();
    let mut offset = 0usize;
    for piece in word.split(['&', '?']) {
        let start = offset;
        offset += piece.len() + 1;
        let skip = match (start, opening) {
            (0, Some(open)) if open <= piece.len() => open,
            (0, _) => continue,
            _ => 0,
        };
        let pair = piece[skip..].trim_start_matches(['\'', '"']);
        let skip = piece.len() - pair.len();
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let bare = name.replace("{{}}", "");
        if bare.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && bare.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && secret_name(&bare)
            && literal_value(value, strict)
            && !working_directory(&bare, value)
        {
            let value_start = at + start + skip + name.len() + 1;
            found.push(value_start..at + start + piece.len());
        }
    }
    found
}

/// Words a sentence puts after an option it names (`set --password to …`):
/// after a password option, any other word is its value.
const PROSE_AFTER_OPTION: &[&str] = &[
    "to",
    "and",
    "or",
    "the",
    "a",
    "an",
    "is",
    "are",
    "as",
    "in",
    "on",
    "for",
    "with",
    "of",
    "option",
    "flag",
    "argument",
    "parameter",
    "if",
    "when",
    "then",
    "instead",
    "here",
    "it",
    "this",
    "that",
    "you",
    "your",
    "only",
    "first",
    "again",
    "prompt",
    "prompts",
];

/// A word handed to an option that names a password (`--password hunter`,
/// `--db-passwd=letmein`): its value even in free text, unless a word a
/// sentence puts there.
fn password_word(name: &str, value: &str) -> bool {
    name.starts_with("--")
        && name_words(name).last().is_some_and(|last| {
            matches!(
                last.as_str(),
                "password" | "passwd" | "passphrase" | "pass" | "pwd"
            )
        })
        && literal_value(value, true)
        && !PROSE_AFTER_OPTION
            .contains(&value.to_lowercase().trim_end_matches(['.', ',', ':', ';']))
}

/// `text` with each bare word a password option takes in a sentence written
/// `to` (`Run mysqldump with --password never inline`): the free-text reader
/// reads it as no value, and the other readers of a field of free text must
/// not either. A word on a line that reads as a command is kept.
fn without_prose_password_words(text: &str) -> std::borrow::Cow<'_, str> {
    let prose = prose_password_words(text);
    if prose.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }
    let (mut out, mut at) = (String::with_capacity(text.len()), 0usize);
    for range in prose {
        out.push_str(&text[at..range.start]);
        out.push_str("to");
        at = range.end;
    }
    out.push_str(&text[at..]);
    std::borrow::Cow::Owned(out)
}

/// The words after a password option in a sentence, in order, apart
/// ([`without_prose_password_words`]).
fn prose_password_words(text: &str) -> Vec<Range<usize>> {
    if !text.contains("--") {
        return Vec::new();
    }
    let (marked, map) = mark_references_mapped(text);
    let commands: std::collections::HashSet<(usize, usize)> =
        word_values(&marked, Programs::new(None), false, true)
            .into_iter()
            .map(|range| (range.start, range.end))
            .collect();
    let mut prose: Vec<Range<usize>> = word_values(&marked, Programs::new(None), false, false)
        .into_iter()
        .filter(|range| !commands.contains(&(range.start, range.end)))
        .map(|range| map[range.start]..map[range.end])
        // A word with a secret's own shape stays (`sk-proj-…`, `xoxb-…`), and
        // so does a key (`--password password = hunter2`, `password: x`).
        .filter(|range| !suspicious(&text[range.clone()]))
        .filter(|range| {
            !(text[range.clone()].ends_with(['=', ':'])
                || text[range.end..]
                    .trim_start_matches([' ', '\t'])
                    .starts_with(['=', ':']))
        })
        .collect();
    prose.sort_by_key(|range| range.start);
    let mut at = 0;
    prose.retain(|range| {
        let apart = range.start >= at;
        if apart {
            at = range.end;
        }
        apart
    });
    prose
}

/// Whether the audit reading of `text` masks more than its prose password
/// words: what the rewrite hides must not hide a secret's own shape around
/// them (`Use --password⏎-----BEGIN RSA PRIVATE KEY…`). Unaligned, it
/// does (fail closed).
fn masks_beyond_prose_words(text: &str) -> bool {
    let prose = prose_password_words(text);
    if prose.is_empty() {
        return false;
    }
    let (out, count) = crate::core::redact::redact_for_audit_artifact_extended(text);
    if count == 0 {
        return false;
    }
    crate::core::redact::masked_spans(text, &out).is_none_or(|spans| outside_words(&spans, &prose))
}

/// Whether a span lies outside every word; both lists are in order, so one
/// pass over them.
fn outside_words(spans: &[Range<usize>], words: &[Range<usize>]) -> bool {
    let mut words = words.iter().peekable();
    spans.iter().any(|span| {
        while words.next_if(|word| word.end < span.end).is_some() {}
        words
            .peek()
            .is_none_or(|word| !(word.start <= span.start && span.end <= word.end))
    })
}

/// Whether each byte of `text` sits where a command is written, not prose: on
/// a line starting with a program (`mysqldump …`, `$ mysqldump …`, after
/// `NAME=value` words or a list marker), inside backticks, or in a fenced code
/// block. A sentence starts with a capital (`Run mysqldump with --password
/// never inline`). One pass.
fn command_bytes(text: &str) -> Vec<bool> {
    let mut command = vec![false; text.len()];
    let (mut fenced, mut at) = (false, 0usize);
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            command[start..at].fill(true);
            continue;
        }
        if fenced || starts_with_a_program(trimmed) {
            command[start..at].fill(true);
            continue;
        }
        let mut ticked = false;
        for (index, byte) in line.bytes().enumerate() {
            if byte == b'`' {
                ticked = !ticked;
            }
            command[start + index] = ticked;
        }
    }
    command
}

/// Whether a line (its indent trimmed) starts with a program: a lowercase
/// name or a path, after a `$ ` or `> ` prompt, a list marker and `NAME=value`
/// words.
fn starts_with_a_program(line: &str) -> bool {
    let line = line
        .strip_prefix("$ ")
        .or_else(|| line.strip_prefix("> "))
        .unwrap_or(line);
    let line = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
        .unwrap_or(line);
    let mut words = line.split_whitespace().skip_while(|word| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    });
    words.next().is_some_and(|program| {
        program.starts_with(|c: char| c.is_ascii_lowercase() || matches!(c, '.' | '/' | '~'))
            && program.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'.' | b'/' | b'~' | b'_' | b'-' | b'+')
            })
    })
}

/// What follows the last `;`, `&` or `|` of `raw` outside quotes, if any;
/// `quoted` is [`quoted_bytes`] of the line from `raw` on (r17: a quote opened
/// in an earlier word).
fn unquoted_tail<'a>(raw: &'a str, quoted: &[bool]) -> Option<&'a str> {
    raw.char_indices()
        .rfind(|&(index, c)| command_operator(raw, index, c) && !quoted[index])
        .map(|(index, _)| &raw[index + 1..])
}

/// `word` as a program to read, unless empty or an option.
fn program_word(word: &str) -> Option<&str> {
    Some(word).filter(|word| !word.is_empty() && !word.starts_with('-'))
}

/// Whether each byte of `text` is quoted or escaped: a `;`, `&` or `|` there
/// is text, not the shell's (r17: `-H "Accept: text/html; q=0.9" -su …`).
/// r18: a quote open at a line break carries over only when the text since
/// the last unquoted break names a credential program, inside the quote too
/// (r20: `docker exec c curl -d '{⏎}'`, `sh -c "mysql -e 'a⏎b'"`); a prose
/// apostrophe naming none ends at its line. `\r\n` is one break.
pub(crate) fn quoted_bytes(text: &str) -> Vec<bool> {
    quoted_bytes_reading(text, false)
}

/// Whether each line break of `text` joins its line to the next: a break
/// [`quoted_bytes`] quotes, or one it would quote if an apostrophe between two
/// letters (`Let's`, `don't`) were prose rather than a quote. Either reading
/// joins, so a flipped quote parity never splits a command.
pub(crate) fn joining_breaks(text: &str) -> Vec<bool> {
    let mut joins = quoted_bytes_reading(text, false);
    if text.contains('\'') {
        let prose = quoted_bytes_reading(text, true);
        for (join, prose) in joins.iter_mut().zip(prose) {
            *join |= prose;
        }
    }
    joins
}

/// Whether each quote of `text` closes the quote of its own kind opened
/// before it, however an apostrophe between two letters is read (`curl -d
/// 'a=1&password=' x`: the quote after `=` closes the shell word); a quote of
/// the other kind inside one closes nothing (`sh -c "export X='abc`).
pub(crate) fn closing_quotes(text: &str) -> Vec<bool> {
    let mut closing = vec![false; text.len()];
    quote_reading(text, false, Some(&mut closing));
    let mut prose = vec![false; text.len()];
    quote_reading(text, true, Some(&mut prose));
    for (closes, prose) in closing.iter_mut().zip(prose) {
        *closes &= prose;
    }
    closing
}

/// [`quoted_bytes`]; `prose`: an apostrophe between two letters opens no
/// quote.
fn quoted_bytes_reading(text: &str, prose: bool) -> Vec<bool> {
    quote_reading(text, prose, None)
}

/// [`quoted_bytes_reading`], marking in `closes` each quote that closes one.
fn quote_reading(text: &str, prose: bool, mut closes: Option<&mut Vec<bool>>) -> Vec<bool> {
    let mut quoted = vec![false; text.len()];
    let (mut quote, mut escaped) = (None, false);
    // Where the lines being read together start, and whether they name a
    // credential program (each byte is checked once).
    let (mut span, mut armed) = (0, false);
    for (index, c) in text.char_indices() {
        if c == '\n' && quote.is_some() && !escaped {
            armed = armed || names_credential_program(&text[span..index]);
            if !armed {
                quote = None;
            }
        }
        quoted[index..index + c.len_utf8()].fill(escaped || quote.is_some());
        match (quote, c) {
            _ if escaped => escaped = c == '\r' && text[index + 1..].starts_with('\n'),
            (Some('\''), '\'') | (Some('"'), '"') => {
                quote = None;
                if let Some(closes) = closes.as_deref_mut() {
                    closes[index] = true;
                }
            }
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (None, '\'')
                if prose
                    && text[..index].ends_with(|c: char| c.is_alphabetic())
                    && text[index + 1..].starts_with(|c: char| c.is_alphabetic()) => {}
            (None, '"' | '\'') => quote = Some(c),
            _ => {}
        }
        if c == '\n' && !quoted[index] {
            (span, armed) = (index + 1, false);
        }
    }
    quoted
}

/// Whether `text` names a credential program the coarse reader arms
/// ([`credential_values`]), in any position.
fn names_credential_program(text: &str) -> bool {
    program_names(text).any(|program| {
        matches!(program, "curl" | "login" | "htpasswd")
            || short_password_flag(program).is_some()
            || tool_named(program).is_some()
    })
}

/// r21: the program names `text` holds, glued to anything that cannot be part
/// of one (`!mysql`, `--entrypoint=mysql`, `${CMD:-mysql}`, `mysql<in`); an
/// image tag names none (`mysql:8`).
fn program_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '+' | ':')))
        .map(|name| {
            let name = name.rsplit(':').next().unwrap_or(name);
            basename(name.trim_start_matches(['-', '+']))
        })
}

/// The pieces of a line the coarse reader reads ([`credential_values`]): split
/// at blanks, quotes, `;`, `&`, `|`, parentheses, backticks and backslashes,
/// whatever quotes them; each says whether an unquoted operator or line break
/// stands between it and the piece before.
fn fragments(marked: &str) -> Vec<(Range<usize>, bool)> {
    let split = |c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '|' | '(' | ')' | '`' | '\\')
    };
    let quoted = operator_quotes(marked);
    let (mut pieces, mut start, mut operator) = (Vec::new(), None, false);
    for (index, c) in marked.char_indices() {
        if split(c) {
            if let Some(from) = start.take() {
                pieces.push((from..index, operator));
                operator = false;
            }
            operator |= !quoted[index] && command_operator(marked, index, c);
        } else if start.is_none() {
            start = Some(index);
        }
    }
    pieces.extend(start.map(|from| (from..marked.len(), operator)));
    pieces
}

/// The coarse reader, unioned with the shell reader on every
/// surface. From a fragment naming a credential program (`curl`,
/// `curlimages/curl`, `mysql`, `sshpass`, `redis-cli`, a registry `login`) to
/// the end of the line, the values of its credential options: curl's
/// `-u`/`--user`, `-U`/`--proxy-user` and clusters, the password program's
/// short option. No container exemption and no shell grammar (fail closed);
/// a password option's value is no port or path here (`--name mysql -p
/// 3306:3306`), and an operator ends what an option takes.
fn credential_values(marked: &str, armed: &Programs, strict: bool) -> Vec<Range<usize>> {
    credential_values_reading(marked, armed, strict, true)
}

/// [`credential_values`]; `operands`: htpasswd's operands too (an argv reads
/// them on its own elements, r23).
fn credential_values_reading(
    marked: &str,
    armed: &Programs,
    strict: bool,
    operands: bool,
) -> Vec<Range<usize>> {
    let pieces = fragments(marked);
    let quoted = quoted_bytes(marked);
    let (mut curl, mut flags) = (armed.curl, armed.flags.clone());
    // A cluster is curl's only in its own command (`; ls -lu a:b`, `; chown -Ru`).
    let mut in_curl = armed.curl;
    // r17: `login` is a registry's only after docker, npm and the like in its
    // own command, not after `run` (`Please login -p first.`, `npm run login`).
    let mut login_host = false;
    let mut command = armed.command;
    let mut htpasswd = Htpasswd::default();
    // r19: a letter or a digit in any script (`管理:秘密`, `é:€`).
    let user = |value: &str| {
        value.chars().any(char::is_alphanumeric)
            && user_secret(
                UserSite::Option {
                    name: "-u",
                    container: None,
                },
                value,
            )
    };
    let password = |value: &str| {
        value.chars().any(char::is_alphanumeric)
            && literal_value(value, strict)
            && !port(value)
            && !value.starts_with(['/', '.', '~'])
    };
    let mut found = Vec::new();
    for (index, (piece, operator)) in pieces.iter().enumerate() {
        let fragment = &marked[piece.clone()];
        in_curl &= !operator;
        login_host &= !operator;
        if *operator {
            (command, htpasswd) = (CommandPosition::default(), Htpasswd::default());
        }
        // The next fragment holding a letter or a digit, before any operator.
        let next = || {
            pieces[index + 1..]
                .iter()
                .take_while(|(_, operator)| !operator)
                .map(|(next, _)| next)
                .find(|next| marked[(*next).clone()].chars().any(char::is_alphanumeric))
                .filter(|next| !known_flag(&marked[(*next).clone()]))
                .cloned()
        };
        let (name, inline) = match fragment.split_once('=') {
            Some((name, _)) if fragment.starts_with('-') => {
                (name, Some(piece.start + name.len() + 1..piece.end))
            }
            _ => (fragment, None),
        };
        let candidate = if curl && matches!(name, "-u" | "--user" | "-U" | "--proxy-user") {
            inline.or_else(next).map(|range| (range, Takes::User))
        } else if fragment.len() > 2 && curl && fragment.starts_with("-U") {
            // r17: `-Uproxy:pw`, the whole rest whatever `=` it holds.
            Some((piece.start + 2..piece.end, Takes::User))
        } else if in_curl && matches!(name, "-E" | "--cert" | "--proxy-cert") {
            inline
                .or_else(next)
                .map(|range| (range, Takes::Certificate))
        } else if let Some((flag, start)) = curl_cluster(fragment).filter(|_| in_curl) {
            match start < fragment.len() {
                true => Some(piece.start + start..piece.end),
                false => next(),
            }
            .map(|range| match flag {
                'E' => (range, Takes::Certificate),
                _ => (range, Takes::User),
            })
        } else {
            let flag = flags
                .iter()
                .copied()
                .find(|flag| fragment.starts_with(flag));
            match flag.map(|flag| (flag, fragment.len() == flag.len())) {
                Some((_, true)) => next(),
                Some((flag, false)) if !fragment.starts_with("--") => {
                    Some(piece.start + flag.len()..piece.end)
                }
                _ => None,
            }
            .map(|range| (range, Takes::Password))
        };
        if let Some((range, kind)) = candidate {
            let range = value_word(marked, &quoted, range, piece.end);
            // Judged without the shell's quotes and escapes.
            let text: String = marked[range.clone()]
                .chars()
                .filter(|c| !matches!(c, '"' | '\'' | '\\'))
                .collect();
            match kind {
                // A quoted `user:pass word` is judged by its first word.
                Takes::User if text.split_whitespace().next().is_some_and(user) => {
                    found.push(range)
                }
                Takes::Password if password(&text) => found.push(range),
                Takes::Certificate => found.extend(certificate_password(marked, range)),
                _ => {}
            }
        }
        // The argv reader handles these on exact elements. Flattening
        // them would lose operators inside a shell's script argument.
        if operands {
            if let Some(tool) = command.tool() {
                found.extend(tool_password(marked, &quoted, piece, tool, next, |value| {
                    value.chars().any(char::is_alphanumeric) && literal_value(value, strict)
                }));
            }
            found.extend(htpasswd.read(marked, &quoted, piece, strict));
            // The coarse split also separates backslashes and blanks in
            // executable paths. Read a quoted program as one word.
            let executable = if matches!(command, CommandPosition::Start)
                && piece.start > 0
                && !quoted[piece.start - 1]
                && marked[..piece.start].ends_with(['\'', '"'])
            {
                let range = value_word(marked, &quoted, piece.clone(), piece.start - 1);
                let path = &marked[range];
                if path.contains(['/', '\\']) {
                    path
                } else {
                    fragment
                }
            } else {
                fragment
            };
            if command.read(executable) {
                htpasswd.arm();
            }
        }
        for program in program_names(fragment) {
            curl |= program == "curl";
            in_curl |= program == "curl";
            login_host = (login_host && !matches!(program, "run" | "exec"))
                || LOGIN_HOSTS.contains(&program);
            let flag = if program == "login" && login_host {
                Some("-p")
            } else {
                short_password_flag(program)
            };
            if let Some(flag) = flag.filter(|flag| !flags.contains(flag)) {
                flags.push(flag);
            }
        }
    }
    found
}

/// r23 — the password a fragment of the coarse reader hands an option of the
/// command's tool ([`TOOL_PASSWORD_OPTIONS`]), if any: a whole value as `value`
/// judges it, a prefixed or separated one whatever its shape.
fn tool_password(
    marked: &str,
    quoted: &[bool],
    piece: &Range<usize>,
    tool: &str,
    next: impl FnOnce() -> Option<Range<usize>>,
    value: impl Fn(&str) -> bool,
) -> Option<Range<usize>> {
    let fragment = &marked[piece.clone()];
    let (name, inline) = match fragment.split_once('=') {
        Some((name, _)) if fragment.starts_with('-') => (name, true),
        _ => (fragment, false),
    };
    let (holds, start) = match tool_option(tool, name) {
        Some((_, holds, None)) if inline => (holds, piece.start + name.len() + 1),
        // `-P "" out.zip`: an empty value, not the next word.
        Some((_, _, None)) if empty_quotes(&marked[piece.end..]) => return None,
        Some((_, holds, None)) => (holds, next()?.start),
        _ => match tool_option(tool, fragment)? {
            (_, holds, Some(at)) => (holds, piece.start + at),
            _ => return None,
        },
    };
    let range = opening_word(marked, quoted, start, piece.end);
    let text = &marked[range.clone()];
    let from = match holds {
        Holds::Value | Holds::Word | Holds::Glued => {
            return value(&unquoted(text)).then_some(range);
        }
        Holds::Prefix(prefix) => text
            .strip_prefix(prefix)
            .map(|_| range.start + prefix.len())?,
        Holds::Separator(separator) => range.start + text.find(separator)? + separator.len_utf8(),
    };
    // `user%"p w"`, `pass:'p w'`: the quote is the password's.
    let secret = match marked[from..].starts_with(['"', '\'']) {
        true => opening_word(marked, quoted, from, from),
        false => from..range.end,
    };
    literal_value(&unquoted(&marked[secret.clone()]), true).then_some(secret)
}

/// Whether `rest` opens with an empty quoted word (`""`, `''`) after blanks.
fn empty_quotes(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t']);
    (rest.starts_with("\"\"") || rest.starts_with("''"))
        && rest[2..]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '&' | '|'))
}

/// [`value_word`] from `start`, where a quote opening the value right after
/// `=`, `pass:` or `%` (`--user="a%b"`, `pass:'p w'`) is the value's own,
/// inside an enclosing string too (`bash -c '… -U a%"p w"'`).
fn opening_word(marked: &str, quoted: &[bool], start: usize, option_end: usize) -> Range<usize> {
    match marked[start..].starts_with(['"', '\'']) {
        true => value_word(marked, quoted, start + 1..start + 1, start),
        false => value_word(marked, quoted, start..start, option_end),
    }
}

/// `text` without the shell's quotes and escapes, as a value is judged.
fn unquoted(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect()
}

/// r23 — whether an argument, the value of an option holding its password
/// after a prefix or a separator (`pass:pw`, `user%pw`), holds one.
fn inner_password(holds: Holds, value: &str) -> bool {
    let secret = match holds {
        Holds::Prefix(prefix) => value.strip_prefix(prefix),
        Holds::Separator(separator) => value.split_once(separator).map(|(_, secret)| secret),
        _ => None,
    };
    secret.is_some_and(|secret| literal_value(&unquoted(secret), true))
}

/// htpasswd's option letters (2.4), and those taking the next word (`-C 12`).
const HTPASSWD_OPTIONS: &str = "cnm25BbCrdspDvi";

/// KT-2417: a reading of htpasswd's options and operands. In batch
/// mode (`-b`) the password is the last operand, after the file and the user
/// (the user alone with `-n`).
#[derive(Clone, Copy, Default, PartialEq)]
struct HtpasswdReading {
    batch: bool,
    no_file: bool,
    operands: u8,
    /// An operand or `--` ended the options.
    options_done: bool,
    /// A cluster ended with `-C` or `-r`: the next word is its number.
    option_value: bool,
}

impl HtpasswdReading {
    /// Reads a cluster of options (without its `-`).
    fn options(&mut self, cluster: &str) {
        for (index, option) in cluster.char_indices() {
            match option {
                'b' => self.batch = true,
                'n' => self.no_file = true,
                // `-C 12` or `-C12`: the next word or the rest of the cluster.
                'C' | 'r' => {
                    self.option_value = index + 1 == cluster.len();
                    break;
                }
                _ => {}
            }
        }
    }

    /// The operand that is the password.
    fn last(&self) -> u8 {
        if self.no_file {
            2
        } else {
            3
        }
    }
}

/// Start counting at the command or at the image following an explicit
/// entrypoint. A later operand can itself be named htpasswd or look like -b.
#[derive(Default)]
struct Htpasswd {
    reading: Option<HtpasswdReading>,
    word_end: usize,
}

impl Htpasswd {
    fn arm(&mut self) {
        self.reading = Some(HtpasswdReading::default());
    }

    fn word(&mut self, word: &str) -> bool {
        let Some(reading) = &mut self.reading else {
            return false;
        };
        if std::mem::take(&mut reading.option_value) {
            return false;
        }
        if !reading.options_done {
            if word == "--" {
                reading.options_done = true;
                return false;
            }
            if let Some(cluster) = word.strip_prefix('-') {
                // Preserve an ASCII batch flag even with a non-ASCII suffix.
                let cluster = cluster
                    .split_once(|c: char| !c.is_ascii())
                    .map_or(cluster, |(prefix, _)| prefix);
                let (letters, number) = cluster.split_once(['C', 'r']).unwrap_or((cluster, ""));
                if !cluster.is_empty()
                    && letters.chars().all(|c| HTPASSWD_OPTIONS.contains(c))
                    && number.bytes().all(|c| c.is_ascii_digit())
                {
                    reading.options(cluster);
                    return false;
                }
            }
        }
        reading.options_done = true;
        reading.operands = reading.operands.saturating_add(1);
        reading.batch && reading.operands == reading.last()
    }

    /// Reads the coarse reader's fragment at `piece`: the password, when it
    /// starts a word a reading takes for one.
    fn read(
        &mut self,
        marked: &str,
        quoted: &[bool],
        piece: &Range<usize>,
        strict: bool,
    ) -> Option<Range<usize>> {
        if self.reading.is_none() || piece.start < self.word_end {
            return None;
        }
        let word = value_word(marked, quoted, piece.clone(), piece.start);
        self.word_end = word.end;
        let text = unquoted(&marked[word.clone()]);
        (self.word(&text)
            && text.chars().any(char::is_alphanumeric)
            && literal_value(&text, strict))
        .then_some(word)
    }
}

/// The programs whose `login` subcommand takes a password option.
const LOGIN_HOSTS: &[&str] = &[
    "docker", "podman", "nerdctl", "helm", "npm", "gh", "az", "oras", "skopeo",
];

/// What a coarse reader's option takes ([`credential_values`]).
enum Takes {
    User,
    Password,
    /// curl's `-E file:password`.
    Certificate,
}

/// r17 — `value` run to the end of its shell word: a quote the value opens
/// (`-p'hun ter2'`, after `option_end` or a blank) is followed to its close,
/// and so is a later one (`-p"AKIA…"tail2`); a blank, an operator, or a quote
/// closing an enclosing string (`sh -c "curl -u a:b"`) ends it. A closing
/// quote is the shell's.
fn value_word(
    marked: &str,
    quoted: &[bool],
    value: Range<usize>,
    option_end: usize,
) -> Range<usize> {
    // r18: inside quotes, `\"` opens the inner shell's quote; r19: the value
    // follows it to the end of its word (`sh -c "mysql -p\"a b\"c"`, `-u a\"b c\"`).
    let escaped_quote = |at: usize| {
        marked
            .get(at..at + 2)
            .filter(|pair| matches!(*pair, "\\\"" | "\\'") && quoted[at])
    };
    let (start, mut inner) = match escaped_quote(value.start) {
        Some(pair) => (value.start + 2, Some(pair)),
        None => {
            let pair = value.start.checked_sub(2).and_then(|at| {
                let pair = escaped_quote(at)?;
                (at == option_end
                    || marked[..at].ends_with(|c: char| c.is_whitespace() || c == '='))
                .then_some(pair)
            });
            (value.start, pair)
        }
    };
    let before = marked[..start].chars().next_back();
    let own = before.filter(|quote| {
        let at = start - 1;
        inner.is_none()
            && matches!(quote, '"' | '\'')
            && (at == option_end || marked[..at].ends_with(|c: char| c.is_whitespace() || c == '='))
    });
    let (mut quote, mut escaped, mut end) = (own, false, marked.len());
    for (offset, c) in marked[start..].char_indices() {
        let at = start + offset;
        if let Some(pair) = escaped_quote(at).filter(|_| quote.is_none() && !escaped) {
            inner = match inner {
                None => Some(pair),
                Some(open) if open == pair => None,
                other => other,
            };
            escaped = true;
            continue;
        }
        match (quote, c) {
            _ if escaped => escaped = false,
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (None, '"' | '\'') if quoted[at] => {
                end = at;
                break;
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, c)
                if inner.is_none()
                    && (c.is_whitespace()
                        || matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '<' | '>')) =>
            {
                end = at;
                break;
            }
            _ => {}
        }
    }
    if inner.is_none() && quote.is_none() {
        if end >= start + 2 && escaped_quote(end - 2).is_some() {
            end -= 2;
        } else if end > start && marked[..end].ends_with(['"', '\'']) {
            end -= 1;
        }
    }
    start..end.max(start)
}

/// The password of curl's `-E file:password`, whatever its shape: after the
/// first `:` past a drive letter (`C:\c.pem:pw`), or a PKCS#11 URI's PIN.
fn certificate_password(marked: &str, value: Range<usize>) -> Option<Range<usize>> {
    let text = &marked[value.clone()];
    let name = text.trim_start_matches(['"', '\'']);
    let lead = text.len() - name.len();
    if let Some(uri) = name.strip_prefix("pkcs11:") {
        // r18: a PKCS#11 URI's secret is its `pin-value`.
        let at = uri.find("pin-value=")? + "pin-value=".len();
        let pin = uri[at..].split(['&', ';', '"', '\'']).next()?;
        let start = value.start + lead + "pkcs11:".len() + at;
        return (!pin.is_empty() && !env_reference(pin)).then(|| start..start + pin.len());
    }
    let drive = name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && (name[1..].starts_with(":\\") || name[1..].starts_with(":/"));
    let skip = if drive { 2 } else { 0 };
    let colon = lead + skip + name[skip..].find(':')?;
    let password = text[colon + 1..].trim_end_matches(['"', '\'']);
    (!password.is_empty() && !env_reference(password))
        .then(|| value.start + colon + 1..value.start + colon + 1 + password.len())
}

/// Follows the `$(…)`, `<(…)`, `>(…)` and backtick substitutions `raw` opens
/// or closes: one opened under a container program is a command of its own
/// (`docker run --name $(curl -u …)`), and the container's resumes after it.
/// A word inside one that a split on blanks cannot follow (a quote before its
/// close, a bare `(`, `$((`, `case`) freezes it: nothing closes any more, so
/// the rest of the line stays in the innermost command (fail closed).
fn substitutions(
    raw: &str,
    programs: &mut Programs,
    outer: &mut Vec<(Programs, bool)>,
    option_value: &mut bool,
    frozen: &mut bool,
) {
    let bytes = raw.as_bytes();
    let bare = bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'(' && (index == 0 || !matches!(bytes[index - 1], b'$' | b'<' | b'>'))
    });
    let nested = bare || raw.contains("$((");
    if !outer.is_empty() && !*frozen {
        let first_close = raw.find([')', '`']).unwrap_or(raw.len());
        let quoted = raw[..first_close].contains(['"', '\'']);
        // `\)` and `${x%)}` close nothing.
        let brace_paren = raw.match_indices("${").any(|(at, _)| {
            let rest = &raw[at + 2..];
            rest.find(')')
                .is_some_and(|paren| rest.find('}').is_none_or(|close| paren < close))
        });
        *frozen = quoted
            || nested
            || raw.contains('\\')
            || brace_paren
            || raw.trim_matches(WORD_EDGES) == "case";
    }
    for (index, &byte) in bytes.iter().enumerate() {
        let opens = match byte {
            b'(' => index > 0 && matches!(bytes[index - 1], b'$' | b'<' | b'>'),
            b'`' => !outer.last().is_some_and(|(_, tick)| *tick),
            _ => false,
        };
        let closes = match byte {
            b')' => !*frozen && outer.last().is_some_and(|(_, tick)| !tick),
            b'`' => !*frozen && outer.last().is_some_and(|(_, tick)| *tick),
            _ => false,
        };
        if opens && (programs.container().is_some() || !outer.is_empty()) {
            // `$("curl" …`: the program inside its quotes.
            let tail = raw[index + 1..]
                .trim_start_matches(['"', '\'', '('])
                .split([')', '`', '(', '"', '\''])
                .next()
                .and_then(program_word);
            outer.push((
                std::mem::replace(programs, Programs::new(tail)),
                byte == b'`',
            ));
            *option_value = false;
        } else if closes {
            if let Some((resumed, _)) = outer.pop() {
                *programs = resumed;
                *option_value = false;
            }
        }
    }
    // r16: so does a bare `(` or `$((` in the word that opened it (`($(curl`).
    if !outer.is_empty() {
        *frozen |= nested;
    }
}

/// How the string fields of an exported definition are read. A field no rule
/// names is free text ([`Scope::free_text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    /// An id, an enum tag, a date, an agent, model or tier: never typed as a
    /// credential, and masking one would break the import.
    Keep,
    /// A webhook URL: a credential by itself, always masked.
    Mask,
    /// Header name → value.
    Headers,
    /// Parameter name → value.
    Pairs,
    /// One argv element per item; names the sibling field holding the binary.
    Args(&'static str),
    /// A shell line, or the name of a binary.
    Command,
    /// What a command reads on stdin; names the sibling command and argv.
    Stdin(&'static [&'static str]),
    /// A JSON literal, read leaf by leaf with its keys.
    Json,
    /// Free text masked whole, in a repository render too.
    Text,
}

/// The rules of the fields of one object: field name (`*`: any key or index).
type Fields = &'static [(&'static str, Rule)];

#[derive(Clone, Copy)]
enum Rule {
    Leaf(Policy),
    /// An object or array whose children have rules of their own.
    Node(&'static [Fields]),
    /// The steps of a workflow, each reported under its own name.
    Steps,
    /// A variable; one named like a secret is read by [`Scope::secret_variable`].
    Variable,
}

use Policy::{Args, Command, Headers, Json, Mask, Pairs, Stdin, Text};
use Rule::{Leaf, Node};

const KEEP: Rule = Leaf(Policy::Keep);
/// A list of ids.
const IDS: Rule = Node(&[&[("*", KEEP)]]);
/// An internally tagged enum whose other strings are free text.
const TAGGED: Rule = Node(&[&[("type", KEEP)]]);

/// `ShadowAgent`: the agent a shadow or a merge runs on.
const SHADOW_AGENT: Rule = Node(&[&[
    ("agent", KEEP),
    ("model", KEEP),
    ("connection_id", KEEP),
    ("reasoning_effort", KEEP),
]]);
/// `DelegateWorker`.
const WORKER: Rule = Node(&[&[("agent", KEEP), ("tier", KEEP), ("model", KEEP)]]);
const AGENT_SETTINGS: Rule = Node(&[&[
    ("model", KEEP),
    ("tier", KEEP),
    ("connection_id", KEEP),
    ("reasoning_effort", KEEP),
    ("tools", Node(&[&[("cli", IDS), ("kronn_internal", IDS)]])),
    (
        "fallback",
        Node(&[&[(
            "*",
            Node(&[&[("agent", KEEP), ("model", KEEP), ("mode", KEEP)]]),
        )]]),
    ),
]]);

const VARIABLES: Rule = Node(&[&[("*", Rule::Variable)]]);
const VARIABLE: Fields = &[("name", KEEP), ("source", KEEP), ("control", TAGGED)];
/// The request of an API call: a step, a Quick API, a watch trigger.
const API: Fields = &[
    ("api_plugin_slug", KEEP),
    ("api_config_id", KEEP),
    ("api_method", KEEP),
    ("api_headers", Leaf(Headers)),
    ("api_query", Leaf(Pairs)),
    ("api_path_params", Leaf(Pairs)),
    ("api_body", Leaf(Json)),
    ("api_extract", Node(&[&[("fallback", Leaf(Json))]])),
    ("api_pagination", TAGGED),
];

const GOTO: Rule = Node(&[&[("type", KEEP), ("step_name", KEEP)]]);

const STEP: Fields = &[
    ("id", KEEP),
    ("name", KEEP),
    ("step_type", TAGGED),
    ("agent", KEEP),
    ("mode", TAGGED),
    (
        "output_format",
        // A JSON Schema is structure: read as free text string by string, never
        // by its keys (`"token": {"type": "string"}` holds no token).
        Node(&[&[("type", KEEP), ("schema", Node(&[])), ("on_invalid", KEEP)]]),
    ),
    ("mcp_config_ids", IDS),
    ("agent_settings", AGENT_SETTINGS),
    ("on_result", Node(&[&[("*", Node(&[&[("action", GOTO)]]))]])),
    ("on_timeout", GOTO),
    ("skill_ids", IDS),
    ("profile_ids", IDS),
    ("directive_ids", IDS),
    (
        "shadows",
        Node(&[&[(
            "*",
            Node(&[&[
                ("id", KEEP),
                ("project_ids", IDS),
                ("agent", SHADOW_AGENT),
                ("prompt", Node(&[&[("type", KEEP), ("id", KEEP)]])),
                ("skills", IDS),
            ]]),
        )]]),
    ),
    (
        "shadow_merge",
        Node(&[&[("shadows", IDS), ("agent", SHADOW_AGENT)]]),
    ),
    ("batch_quick_prompt_id", KEEP),
    ("batch_chain_prompt_ids", IDS),
    ("quick_api_id", KEEP),
    ("quick_prompt_id", KEEP),
    ("quick_prompt_variables", Leaf(Pairs)),
    (
        "notify_config",
        Node(&[&[
            ("url", Leaf(Mask)),
            ("method", KEEP),
            ("headers", Leaf(Headers)),
            ("body_template", Leaf(Text)),
        ]]),
    ),
    ("api_endpoint_path", Leaf(Text)),
    ("gate_request_changes_target", KEEP),
    ("gate_notify_url", Leaf(Mask)),
    ("exec_command", Leaf(Command)),
    ("exec_args", Leaf(Args("exec_command"))),
    ("exec_setup_command", Leaf(Command)),
    ("exec_setup_args", Leaf(Args("exec_setup_command"))),
    ("exec_stdin", Leaf(Stdin(&["exec_command", "exec_args"]))),
    (
        "exec_script_files",
        Node(&[&[("*", Node(&[&[("sha256", KEEP)]]))]]),
    ),
    ("json_data_payload", Leaf(Json)),
    (
        "collect_api_data",
        Node(&[&[(
            "sources",
            Node(&[&[(
                "*",
                Node(&[&[
                    ("quick_api_id", KEEP),
                    ("quick_exec_id", KEEP),
                    (
                        "quick_exec",
                        Node(&[&[
                            ("command", Leaf(Command)),
                            ("args", Leaf(Args("command"))),
                            ("output_format", KEEP),
                        ]]),
                    ),
                    ("variables", Leaf(Pairs)),
                ]]),
            )]]),
        )]]),
    ),
    (
        "transform_data",
        Node(&[&[(
            "fields",
            Node(&[&[(
                "*",
                Node(&[&[
                    ("operation", KEEP),
                    ("value_type", KEEP),
                    ("fallback", Leaf(Json)),
                ]]),
            )]]),
        )]]),
    ),
    (
        "page_publish",
        Node(&[&[
            ("page_id", KEEP),
            ("writes", Node(&[&[("*", Node(&[&[("operation", KEEP)]]))]])),
        ]]),
    ),
    ("task_board", Node(&[&[("operation", KEEP)]])),
    (
        "decide",
        Node(&[&[
            ("model", KEEP),
            ("connection_id", KEEP),
            (
                "questions",
                Node(&[&[("*", Node(&[&[("id", KEEP), ("kind", KEEP)]]))]]),
            ),
        ]]),
    ),
    ("sub_workflow_id", KEEP),
    ("sub_workflow_variables", Leaf(Pairs)),
    (
        "multi_agent_review",
        Node(&[&[("reviewer_agent", KEEP), ("reviewer_tier", KEEP)]]),
    ),
    (
        "delegate_subtasks",
        Node(&[&[
            ("worker_map", Node(&[&[("*", WORKER)]])),
            ("default_worker", WORKER),
            (
                "validations",
                Node(&[&[(
                    "*",
                    Node(&[&[("command", Leaf(Command)), ("quick_exec_id", KEEP)]]),
                )]]),
            ),
        ]]),
    ),
    ("api_response", TAGGED),
];

/// A step: its own fields and, for an API call, a request.
const STEP_TABLES: &[Fields] = &[STEP, API];

const WORKFLOW: Fields = &[
    ("id", KEEP),
    ("name", KEEP),
    ("project_id", KEEP),
    (
        "trigger",
        Node(&[&[
            ("type", KEEP),
            ("schedule", KEEP),
            ("timezone", KEEP),
            ("interval", KEEP),
            (
                "source",
                Node(&[&[("type", KEEP), ("owner", KEEP), ("repo", KEEP)]]),
            ),
            ("quick_api_id", KEEP),
            ("api_plugin_slug", KEEP),
            ("api_config_id", KEEP),
            ("api_query", Leaf(Pairs)),
            ("detection", TAGGED),
        ]]),
    ),
    ("steps", Rule::Steps),
    ("on_failure", Rule::Steps),
    ("actions", Node(&[&[("*", TAGGED)]])),
    (
        "workspace_config",
        Node(&[&[("hooks", Node(&[&[("*", Leaf(Command))]]))]]),
    ),
    ("variables", VARIABLES),
    (
        "project_scope",
        Node(&[&[("type", KEEP), ("project_ids", IDS)]]),
    ),
    (
        "refs",
        Node(&[&[("*", Node(&[&[("kind", KEEP), ("id", KEEP)]]))]]),
    ),
    ("created_at", KEEP),
    ("updated_at", KEEP),
];

const QUICK_PROMPT: Fields = &[
    ("id", KEEP),
    ("name", KEEP),
    ("project_id", KEEP),
    ("agent", KEEP),
    ("connection_id", KEEP),
    ("tier", KEEP),
    ("agent_settings", AGENT_SETTINGS),
    ("skill_ids", IDS),
    ("profile_ids", IDS),
    ("directive_ids", IDS),
    ("variables", VARIABLES),
    ("created_at", KEEP),
    ("updated_at", KEEP),
];

const QUICK_API_OWN: Fields = &[
    ("id", KEEP),
    ("name", KEEP),
    ("project_id", KEEP),
    ("variables", VARIABLES),
    ("profile_ids", IDS),
    ("directive_ids", IDS),
    ("created_at", KEEP),
    ("updated_at", KEEP),
];

const QUICK_API: &[Fields] = &[QUICK_API_OWN, API];

const QUICK_EXEC: Fields = &[
    ("id", KEEP),
    ("name", KEEP),
    ("project_id", KEEP),
    ("command", Leaf(Command)),
    ("args", Leaf(Args("command"))),
    ("output_format", KEEP),
    ("variables", VARIABLES),
    ("created_at", KEEP),
    ("updated_at", KEEP),
];

/// The rule of the child `key` (`*` for an index).
fn lookup(tables: &[Fields], key: &str) -> Option<Rule> {
    let find = |wanted: &str| {
        tables
            .iter()
            .flat_map(|fields| fields.iter())
            .find(|(name, _)| *name == wanted)
            .map(|(_, rule)| *rule)
    };
    find(key).or_else(|| find("*"))
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

struct Scope<'a> {
    kind: &'static str,
    resource_id: &'a str,
    name: &'a str,
    found: &'a mut Vec<RedactedField>,
    /// A repository render: see [`Scope::free_text`].
    repository: bool,
    /// JSON read inside a line or an argument: `"$TOKEN"` there is read at
    /// run time, as everywhere else in that line.
    references: bool,
}

impl Scope<'_> {
    fn mask(&mut self, value: &mut String, field: String) {
        *value = REDACTED.to_owned();
        self.found.push(RedactedField {
            kind: self.kind.to_owned(),
            resource_id: self.resource_id.to_owned(),
            name: self.name.to_owned(),
            field,
        });
    }

    /// Every child of `value` read by its rule in `tables`; a string no rule
    /// reaches is free text.
    fn walk(&mut self, path: &str, tables: &[Fields], value: &mut Value) {
        match value {
            Value::Object(map) => {
                // Args and stdin are read with a sibling field, as typed.
                let siblings: Map<String, Value> = tables
                    .iter()
                    .flat_map(|fields| fields.iter())
                    .flat_map(|(_, rule)| match rule {
                        Leaf(Args(sibling)) => std::slice::from_ref(sibling),
                        Leaf(Stdin(siblings)) => *siblings,
                        _ => &[],
                    })
                    .filter_map(|sibling| Some((sibling.to_string(), map.get(*sibling)?.clone())))
                    .collect();
                // Fields in table order, then the rest: the masked list reads
                // as it always has.
                let mut keys: Vec<String> = Vec::with_capacity(map.len());
                let ruled = tables
                    .iter()
                    .flat_map(|fields| fields.iter())
                    .map(|(key, _)| *key);
                for key in ruled.chain(map.keys().map(String::as_str)) {
                    if map.contains_key(key) && !keys.iter().any(|seen| seen == key) {
                        keys.push(key.to_owned());
                    }
                }
                for key in keys {
                    if let Some(child) = map.get_mut(&key) {
                        self.apply(&join(path, &key), lookup(tables, &key), child, &siblings);
                    }
                }
            }
            Value::Array(items) => {
                let rule = lookup(tables, "*");
                for (index, item) in items.iter_mut().enumerate() {
                    self.apply(&join(path, &index.to_string()), rule, item, &Map::new());
                }
            }
            Value::String(text) => self.free_text(path, text),
            _ => {}
        }
    }

    fn apply(
        &mut self,
        path: &str,
        rule: Option<Rule>,
        value: &mut Value,
        siblings: &Map<String, Value>,
    ) {
        match rule {
            None => self.walk(path, &[], value),
            Some(Node(tables)) => self.walk(path, tables, value),
            Some(Rule::Steps) => self.steps(path, value),
            Some(Rule::Variable) => {
                let secret = value
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(secret_name);
                if secret {
                    self.secret_variable(path, value);
                }
                self.walk(path, &[VARIABLE], value)
            }
            Some(Leaf(policy)) => self.leaf(path, policy, value, siblings),
        }
    }

    fn steps(&mut self, path: &str, value: &mut Value) {
        let Value::Array(steps) = value else {
            return self.walk(path, &[], value);
        };
        for step in steps {
            let name = format!(
                "{} › {}",
                self.name,
                step.get("name").and_then(Value::as_str).unwrap_or_default()
            );
            Scope {
                kind: "workflow_step",
                resource_id: self.resource_id,
                name: &name,
                found: &mut *self.found,
                repository: self.repository,
                references: self.references,
            }
            .walk("", STEP_TABLES, step);
        }
    }

    fn leaf(
        &mut self,
        path: &str,
        policy: Policy,
        value: &mut Value,
        siblings: &Map<String, Value>,
    ) {
        let sibling = |name: &str| siblings.get(name);
        match (policy, value) {
            (Policy::Keep, _) => {}
            (Mask, Value::String(text)) => self.mask(text, path.to_owned()),
            (Headers, Value::Object(map)) => self.headers(path, map),
            (Pairs, Value::Object(map)) => self.pairs(path, map),
            (Args(program), Value::Array(items)) => {
                let program = sibling(program).and_then(Value::as_str);
                self.args(path, program, items);
            }
            (Command, Value::String(text)) => self.command(path, text),
            (Stdin(names), Value::String(text)) => {
                // `--password-stdin`, in the command or its argv: what the
                // command reads there is the secret, whatever it looks like.
                let lines: Vec<&str> = names
                    .iter()
                    .filter_map(|name| sibling(name))
                    .flat_map(|value| match value {
                        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
                        other => other.as_str().into_iter().collect::<Vec<_>>(),
                    })
                    .collect();
                let secret_on_stdin = lines
                    .iter()
                    .flat_map(|line| line.split_whitespace())
                    .any(|word| word.starts_with('-') && takes_no_value(word) && secret_name(word));
                if secret_on_stdin && !literal_part(text).is_empty() {
                    self.mask(text, path.to_owned());
                } else {
                    self.command(path, text);
                }
            }
            (Json, value) => self.json_document(path.to_owned(), value),
            (Text, Value::String(text)) => self.text(path, text),
            // A shape the rule does not expect: every string below is free text.
            (_, value) => self.walk(path, &[], value),
        }
    }

    /// A variable named like a secret (`api_token`): its default is one,
    /// whatever its length, unless it is one of its own options; an option
    /// is a choice offered to whoever runs it, kept unless shaped like a
    /// secret. Its placeholder is masked unless a [`hint`]. The rest of the
    /// variable is read as any other.
    fn secret_variable(&mut self, path: &str, variable: &mut Value) {
        if let Some(Value::String(placeholder)) = variable.get_mut("placeholder") {
            let literal = literal_part(placeholder);
            if !literal.is_empty() && !env_reference(&literal) && !hint(&literal) {
                self.mask(placeholder, join(path, "placeholder"));
            }
        }
        let Some(control) = variable.get_mut("control").and_then(Value::as_object_mut) else {
            return;
        };
        let mut offered = Vec::new();
        if let Some(Value::Array(options)) = control.get_mut("options") {
            for (index, option) in options.iter_mut().enumerate() {
                let Some(Value::String(value)) = option.get_mut("value") else {
                    continue;
                };
                if suspicious(&literal_part(value)) {
                    self.mask(value, join(path, &format!("control.options.{index}.value")));
                } else {
                    offered.push(value.clone());
                }
            }
        }
        if let Some(Value::String(default)) = control.get_mut("default_value") {
            let literal = literal_part(default);
            if !literal.is_empty() && !env_reference(&literal) && !offered.contains(default) {
                self.mask(default, join(path, "control.default_value"));
            }
        }
    }

    fn headers(&mut self, prefix: &str, headers: &mut Map<String, Value>) {
        for (key, value) in headers.iter_mut() {
            let Value::String(value) = value else {
                self.walk(&join(prefix, key), &[], value);
                continue;
            };
            let literal = literal_part(value);
            if literal.is_empty() {
                continue;
            }
            if ((SECRET_HEADERS.contains(&key.to_ascii_lowercase().as_str()) || secret_name(key))
                && !only_scheme(&literal))
                || suspicious(&format!("{key}: {literal}"))
            {
                self.mask(value, join(prefix, key));
            }
        }
    }

    fn pairs(&mut self, prefix: &str, pairs: &mut Map<String, Value>) {
        for (key, value) in pairs.iter_mut() {
            let Value::String(value) = value else {
                self.walk(&join(prefix, key), &[], value);
                continue;
            };
            let literal = literal_part(value);
            if literal.is_empty() {
                continue;
            }
            if (secret_name(key) && !only_scheme(&literal) && !working_directory(key, &literal))
                || suspicious(&format!("{key}={literal}"))
                || suspicious(&literal)
                || secret_flag(value, None, false)
            {
                self.mask(value, join(prefix, key));
            }
        }
    }

    /// A command's arguments: the value after a secret flag, an inline
    /// `--token=value` or `TOKEN=value`, a header after `-H`, a shell line or
    /// a JSON body held in one argument, and anything shaped like a secret.
    /// A program named in the argv (`sudo mysql -p …`) is the one read.
    fn args(&mut self, prefix: &str, program: Option<&str>, args: &mut [Value]) {
        // r16: the coarse reader over the whole argv, the program first, read
        // before any argument is masked (a masked `TOKEN=$(curl` hides curl).
        let mut line = program
            .map(|program| format!("{program} "))
            .unwrap_or_default();
        let mut spans = Vec::with_capacity(args.len());
        for arg in args.iter() {
            let start = line.len();
            if let Value::String(arg) = arg {
                // r20: no line break or operator in an argument ends the command
                // (`-d "{⏎}" -E c.pem:pw`); r21: its words still read (fail closed).
                let marked = mark_references(arg);
                line.push_str(&marked.replace(['\n', '\r', ';', '&', '|'], " "));
                // `-P ""`: an empty value, not the next argument.
                if marked.is_empty() {
                    line.push_str("''");
                }
            }
            spans.push(start..line.len());
            line.push(' ');
        }
        // r23: htpasswd's operands are its elements (`-b "/a b/.htpasswd" alice pw`).
        let mut values = credential_values_reading(&line, &Programs::default(), true, false);
        values.sort_by_key(|value| value.start);
        // Rule A: the argv is one container (R4: `printf "%s\n" BEGIN … END`).
        let tree = JsonTree::from_value(&Value::Array(args.to_vec()));
        let keys = private_key_scalars(&tree);
        if let JsonNode::Array(items, _) = &tree.root {
            for (index, (arg, node)) in args.iter_mut().zip(items).enumerate() {
                if let (Value::String(text), JsonNode::Scalar(scalar)) = (arg, node) {
                    if keys.masked[*scalar] {
                        self.mask(text, join(prefix, &index.to_string()));
                    }
                }
            }
        }
        let mut programs = Programs::new(program);
        let mut option_value = false;
        // Count htpasswd operands over the original elements, one word each.
        let mut htpasswd = Htpasswd::default();
        if program.is_some_and(|program| basename(program) == "htpasswd") {
            htpasswd.arm();
        }
        // The secret option the previous argument was, if any.
        let (mut after_secret_flag, mut after_password_option) = (None::<String>, None);
        // r23: the tool option holding its password inside the next argument.
        let mut after_inner_option = None::<Holds>;
        // The user option the previous argument was, and whether it was `-H`.
        let (mut after_user_flag, mut after_header_flag) = (None::<String>, false);
        for (index, arg) in args.iter_mut().enumerate() {
            let Value::String(arg) = arg else {
                (after_secret_flag, after_password_option) = (None, None);
                (after_user_flag, after_header_flag) = (None, false);
                after_inner_option = None;
                continue;
            };
            let marked = mark_references(arg);
            let flag_value = !known_flag(arg)
                && literal_value(&marked, true)
                && (after_secret_flag
                    .as_deref()
                    .is_some_and(|flag| !working_directory(flag, &marked))
                    || after_password_option
                        .is_some_and(|(flag, tool)| tool || programs.password(flag, &marked)));
            let inner_value =
                after_inner_option.is_some_and(|holds| inner_password(holds, &marked));
            let operand = htpasswd.word(&marked)
                && marked.chars().any(char::is_alphanumeric)
                && literal_value(&marked, true);
            let container = programs.container();
            let user_value = after_user_flag
                .as_deref()
                .is_some_and(|name| user_secret(UserSite::Option { name, container }, &marked));
            let header_value = after_header_flag && header_secret(&marked, true);
            // `--token=value` and `TOKEN=value` carry the value in the same argument.
            let (name, value) = match marked.split_once('=') {
                Some((name, value)) if !name.is_empty() && !name.contains(char::is_whitespace) => {
                    (name, Some(value.trim_matches(|c| matches!(c, '"' | '\''))))
                }
                _ => (marked.as_str(), None),
            };
            let option = name.starts_with('-') && value.is_none() && !takes_no_value(name);
            after_secret_flag = (option && secret_name(name)).then(|| name.to_owned());
            after_password_option = programs.armed(name).filter(|_| option);
            after_inner_option = programs.inner(name).filter(|_| option);
            // `--user=alice%pw`, `-Ualice%pw`: the value in the same argument.
            // Look at the whole element before treating '=' or blanks as
            // separators. Both are legal data in a glued password.
            let inner_inline = value.is_some_and(|value| {
                programs
                    .inner(name)
                    .is_some_and(|holds| inner_password(holds, value))
            }) || programs
                .command
                .tool()
                .and_then(|tool| tool_option(tool, &marked))
                .and_then(|(_, holds, at)| Some((holds, &marked[at?..])))
                .is_some_and(|(holds, value)| match holds {
                    Holds::Separator(_) => inner_password(holds, value),
                    Holds::Value | Holds::Glued => {
                        value.chars().any(char::is_alphanumeric) && literal_value(value, true)
                    }
                    _ => false,
                });
            let user_option =
                matches!(name, "-u" | "--user") || (name.starts_with('-') && user_field(name));
            // curl's `-su` before its user, `-fsSuadmin:pw` with it.
            let clustered = programs.clustered_user(&marked);
            after_user_flag = if value.is_none() && user_option {
                Some(name.to_owned())
            } else {
                (clustered == Some(marked.len())).then(|| "-u".to_owned())
            };
            let user_inline = (user_option
                && value
                    .is_some_and(|value| user_secret(UserSite::Option { name, container }, value)))
                || clustered.is_some_and(|start| {
                    let name = "-u";
                    start < marked.len()
                        && user_secret(UserSite::Option { name, container }, &marked[start..])
                });
            // B2: `--user=node:node` its container program exempts is no
            // assignment for the shape rules either.
            let user_exempt = user_option
                && !user_inline
                && value.is_some_and(|value| {
                    user_secret(
                        UserSite::Option {
                            name,
                            container: None,
                        },
                        value,
                    )
                });
            after_header_flag = value.is_none() && matches!(name, "-H" | "--header");
            let named = value.is_some_and(|value| {
                secret_name(name) && literal_value(value, true) && !working_directory(name, value)
            });
            // The whole argument is the header: `--header=Authorization: Bearer
            // abc`, `-HX-Api-Key: abc`.
            let header = match (name, value) {
                ("--header", Some(_)) => marked.split_once('=').map(|(_, header)| header),
                _ => attached_header(&marked).filter(|_| !marked.starts_with("--")),
            }
            .is_some_and(|header| {
                header_secret(header.trim_matches(|c| matches!(c, '"' | '\'')), true)
            });
            // `--token=${TOKEN}`: no literal to read past the name.
            let shape = match value {
                Some(value) if !literal_value(value, true) => name.to_owned(),
                // r12: an exempted user value is still read for a vendor token.
                Some(value) if user_exempt => value.to_owned(),
                _ => literal_part(&without_shell_variables(arg)),
            };
            // r14: as on a line, a container option's value may start with `-`.
            let value_word = option_value && container.is_some();
            if !option_value {
                programs.option(name);
            }
            let context = programs.clone();
            if programs.command.read(&marked) {
                htpasswd.arm();
            }
            if programs.reads(name, option_value) {
                programs.read(name);
            }
            option_value = !value_word && value.is_none() && programs.takes_value(name);
            if literal_part(arg).is_empty() || arg == REDACTED {
                continue;
            }
            if flag_value
                || inner_value
                || inner_inline
                || operand
                || user_value
                || user_inline
                || header_value
                || header
                || named
                || suspicious(&shape)
                || secret_flag_after(arg, context, true)
                || self.keyed_json_secret(arg)
            {
                self.mask(arg, join(prefix, &index.to_string()));
            }
        }
        let mut next = 0;
        for (index, (arg, span)) in args.iter_mut().zip(spans).enumerate() {
            // Spans and values in order, each walked once.
            while values
                .get(next)
                .is_some_and(|value| value.end <= span.start)
            {
                next += 1;
            }
            let hit = values.get(next).is_some_and(|value| value.start < span.end);
            match arg {
                Value::String(arg) if hit && arg != REDACTED => {
                    self.mask(arg, join(prefix, &index.to_string()));
                }
                _ => {}
            }
        }
    }

    /// A shell line or a binary: free text, and a literal handed to a secret
    /// option, whatever it looks like.
    fn command(&mut self, field: &str, value: &mut String) {
        if secret_flag(value, None, true)
            || suspicious(&literal_part(&without_shell_variables(value)))
            || self.keyed_json_secret(value)
        {
            self.mask(value, field.to_owned());
        }
    }

    /// A field no rule names (a prompt, a description, a label). A repository
    /// render replaces a secret inside such a text by a named reference itself
    /// (`secret://NAME`) and keeps the rest; only a secret that replacement
    /// leaves, such as the value of a `--token` option, is masked here.
    fn free_text(&mut self, field: &str, value: &mut String) {
        if self.repository {
            let (replaced, count) = crate::core::redact::redact_for_audit_artifact_extended(value);
            if count > 0 {
                // What the render names reads as a reference to the option
                // checks; any other secret is one the render missed, such as
                // one a `{{…}}` splits.
                let rest = replaced.replace("***REDACTED***", "{{secret}}");
                if suspicious(&literal_part(&replaced))
                    || secret_flag(&rest, None, false)
                    || self.keyed_json_secret(&rest)
                {
                    self.mask(value, field.to_owned());
                }
                return;
            }
        }
        self.text(field, value);
    }

    /// Free text (a prompt, a description, a body template): masked whole when
    /// its literal part holds something shaped like a secret.
    fn text(&mut self, field: &str, value: &mut String) {
        if suspicious(&literal_part(&without_prose_password_words(value)))
            || masks_beyond_prose_words(value)
            || secret_flag(value, None, false)
            || self.keyed_json_secret(value)
        {
            self.mask(value, field.to_owned());
        }
    }

    /// The text is JSON and one of its values sits under a secret's name:
    /// `{"api_key": "abc123"}` has no shape a secret is known by. Every
    /// occurrence of a key counts. JSON nested deeper than a parse reads is
    /// taken for a secret: none of its values can be read.
    fn keyed_json_secret(&self, text: &str) -> bool {
        match read_json(text) {
            JsonText::NotJson => false,
            JsonText::TooDeep => true,
            JsonText::Document(tree, _) => {
                private_key_scalars(&tree).masked.contains(&true)
                    || tree
                        .scalars
                        .iter()
                        .zip(readings(&tree))
                        .any(|(scalar, reading)| self.leaf_secret(&reading, scalar, true))
            }
        }
    }

    /// A JSON value: rule A over its strings ([`private_key_scalars`]), then
    /// leaf by leaf, each read under the name [`readings`] gives it.
    fn json_document(&mut self, path: String, value: &mut Value) {
        let tree = JsonTree::from_value(value);
        let keys = private_key_scalars(&tree);
        let readings = readings(&tree);
        let mut index = 0usize;
        each_leaf(value, &path, &mut |field, leaf| {
            let at = index;
            index += 1;
            match leaf {
                Value::String(text) if keys.masked[at] => self.mask(text, field),
                leaf => self.json_leaf(field, &readings[at], leaf),
            }
        });
    }

    fn json_leaf(&mut self, path: String, reading: &Reading, value: &mut Value) {
        let scalar = match &*value {
            Value::String(text) => JsonScalar::Str(text.clone()),
            Value::Number(number) => JsonScalar::Number(number.to_string()),
            _ => return,
        };
        if !self.leaf_secret(reading, &scalar, self.references) {
            return;
        }
        match value {
            Value::String(text) => self.mask(text, path),
            // `{"password": 123456}`: a number typed under a secret's name.
            other => {
                let mut text = String::new();
                self.mask(&mut text, path);
                *other = Value::String(text);
            }
        }
    }

    /// Whether a leaf read as `reading` holds a secret: by its name, inside a
    /// secrets container, or by its shape. `references`: JSON read inside a
    /// line, where `$TOKEN` is read at run time.
    fn leaf_secret(&self, reading: &Reading, scalar: &JsonScalar, references: bool) -> bool {
        let key = reading.key.as_deref();
        match scalar {
            JsonScalar::Str(text) if text == REDACTED => false,
            JsonScalar::Str(text) => {
                let literal = literal_part(text);
                if literal.is_empty() {
                    return false;
                }
                let reference = references && !literal_value(&literal, true);
                let keyed = !reference
                    && (reading.container
                        || key.is_some_and(|key| {
                            key.keyed(&literal) || key.named_by_patterns(&literal)
                        }));
                keyed || suspicious(&literal) || secret_flag(text, None, false)
            }
            JsonScalar::Number(_) => reading.container || key.is_some_and(|key| key.secret),
            JsonScalar::Other => false,
        }
    }
}

/// A scope that records what it masks and keeps nothing else: the launch
/// readers below ask only which fields it masked.
fn reading_scope(found: &mut Vec<RedactedField>) -> Scope<'_> {
    Scope {
        kind: "launch",
        resource_id: "",
        name: "",
        found,
        repository: false,
        references: false,
    }
}

/// KT-2343 — which of a launch's `args` the export masks, read as the export
/// reads an argv ([`Scope::args`]): `program` first, then every argument.
pub fn secret_argv_positions(program: Option<&str>, args: &[String]) -> Vec<bool> {
    let mut found = Vec::new();
    let mut items: Vec<Value> = args.iter().cloned().map(Value::String).collect();
    reading_scope(&mut found).args("", program, &mut items);
    let mut secret = vec![false; args.len()];
    for field in &found {
        if let Some(flag) = field
            .field
            .parse::<usize>()
            .ok()
            .and_then(|index| secret.get_mut(index))
        {
            *flag = true;
        }
    }
    secret
}

/// KT-2343 — whether the export masks a launch's program, read as a command field.
pub fn secret_command(command: &str) -> bool {
    let mut found = Vec::new();
    reading_scope(&mut found).command("", &mut command.to_owned());
    !found.is_empty()
}

/// Parts the import preview masked a name on, matched anywhere in it.
const LAUNCH_SECRET_PARTS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "apikey",
    "api-key",
    "api_key",
    "auth",
    "bearer",
    "credential",
    "cookie",
];

/// KT-2343 — a launch argument's name (`--api-key`, `DB_PASS`, `X-Auth`) that
/// the plugin masker takes for a secret's: [`secret_name`], a part of
/// [`LAUNCH_SECRET_PARTS`], or a word ending in `key`, `pass`, `pwd` or `pw`.
/// Wider than the export on purpose: over-masking costs a display only.
pub fn launch_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    secret_name(name)
        || LAUNCH_SECRET_PARTS.iter().any(|part| lower.contains(part))
        || name_words(name).iter().any(|word| {
            ["key", "pass", "pwd", "pw"]
                .iter()
                .any(|end| word.ends_with(end))
        })
}

/// Each leaf of a JSON value (not an object or an array), in the order
/// [`JsonTree::from_value`] numbers them, with its dotted path.
fn each_leaf(value: &mut Value, path: &str, visit: &mut dyn FnMut(String, &mut Value)) {
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                each_leaf(item, &leaf_path(path, &index.to_string()), visit);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                each_leaf(item, &leaf_path(path, key), visit);
            }
        }
        leaf => visit(path.to_owned(), leaf),
    }
}

/// [`join`], cut to a length no real path reaches: a long key over many
/// leaves would otherwise be copied into the path of each.
fn leaf_path(path: &str, key: &str) -> String {
    const LONGEST: usize = 256;
    let mut joined = join(path, key);
    if joined.len() > LONGEST {
        let mut cut = LONGEST;
        while !joined.is_char_boundary(cut) {
            cut -= 1;
        }
        joined.truncate(cut);
        joined.push('…');
    }
    joined
}

/// How a JSON leaf is read: the key it is read under, and whether it sits in
/// a secrets container ([`secret_container`]).
#[derive(Clone, Default)]
pub(crate) struct Reading {
    pub(crate) key: Option<Rc<ReadKey>>,
    pub(crate) container: bool,
}

/// A name JSON scalars are read under, shared by every scalar below it, with
/// what the name says read once: a long key over many values costs its
/// length once, not once per value.
pub(crate) struct ReadKey {
    name: Box<str>,
    secret: bool,
    container: bool,
    user: bool,
    working_directory: bool,
    /// A name with the two properties [`user_secret`] reads from a key.
    user_site: &'static str,
    /// [`ReadKey::named_by_patterns`] of a long name, judged once.
    named: std::cell::OnceCell<bool>,
}

impl ReadKey {
    fn new(name: &str) -> Rc<Self> {
        let words = name_words(name);
        let user_site = if words == ["user"] {
            "user"
        } else if words.last().is_some_and(|last| last == "username") {
            "username"
        } else {
            "login"
        };
        Rc::new(ReadKey {
            name: name.into(),
            secret: secret_key(name),
            container: secret_container(name),
            user: user_field(name),
            working_directory: working_directory_name(name),
            user_site,
            named: std::cell::OnceCell::new(),
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// A literal read under this name is a secret by the name alone: a
    /// secret's name or a credential header (unless only a scheme keyword), or
    /// `user:password` under a user's name.
    fn keyed(&self, literal: &str) -> bool {
        (self.secret
            && !only_scheme(literal)
            && !(self.working_directory && working_directory_value(literal)))
            || (self.user && user_secret(UserSite::Key(self.user_site), literal))
    }

    /// The text patterns read `"name": "literal"` as a secret. A name longer
    /// than any real one is judged once, with a stand-in value.
    fn named_by_patterns(&self, literal: &str) -> bool {
        const LONGEST: usize = 256;
        if self.name.len() <= LONGEST {
            return suspicious(&format!("\"{}\": \"{literal}\"", self.name));
        }
        *self
            .named
            .get_or_init(|| suspicious(&format!("\"{}\": \"x\"", self.name)))
    }
}

/// How each scalar of a JSON value is read, by index. Its name is its own key,
/// but under a secret's name that name, through objects and arrays, unless its
/// own key names something ordinary (`type`, `user`, `scopes`, `token_ttl`);
/// beside a `name` or `key` naming a secret or a user, that name (`{"name":
/// "DB_PASSWORD", "value": "abc"}`), whichever occurrence of the key names it;
/// the second item of a pair whose first names a secret (`["Authorization",
/// "Bearer abc"]`) is read under it. Shared by the export and the audit
/// redactor.
pub(crate) fn readings(tree: &JsonTree) -> Vec<Reading> {
    let mut out = vec![Reading::default(); tree.scalars.len()];
    read_node(&tree.root, None, false, &tree.scalars, &mut out);
    out
}

/// OAuth words whose values are grant names (`password`, `refresh_token`),
/// not secrets: a closed list, so no other name earns the exception. A name
/// ending in one counts ([`grant_key`]).
const GRANT_WORDS: &[&str] = &[
    "grant_type",
    "grant_types",
    "response_type",
    "response_types",
    "scope",
    "scopes",
    "token_type",
    "token_endpoint_auth_method",
];

/// A name whose last words are a [`GRANT_WORDS`] one, in any spelling
/// (Y1: `grantTypes`, `authorized_grant_types`, `supported_response_types`).
fn grant_key(name: &str) -> bool {
    let words = name_words(name);
    GRANT_WORDS
        .iter()
        .any(|grant| words.ends_with(&name_words(grant)))
}

fn read_node(
    node: &JsonNode,
    key: Option<&Rc<ReadKey>>,
    container: bool,
    scalars: &[JsonScalar],
    out: &mut [Reading],
) {
    let text = |node: &JsonNode| match node {
        JsonNode::Scalar(index) => match &scalars[*index] {
            JsonScalar::Str(text) => Some(text.as_str()),
            _ => None,
        },
        _ => None,
    };
    match node {
        JsonNode::Scalar(index) => {
            out[*index] = Reading {
                key: key.cloned(),
                container,
            };
        }
        JsonNode::Array(items, _) => {
            // A name's value is its value whatever it reads like
            // (`["db_password", "supersecret"]`, Y-B); only a pair led by an
            // OAuth grant word is a list.
            if let [first, second] = items.as_slice() {
                if let (Some(name), Some(value)) = (text(first), text(second)) {
                    let grant_list = grant_key(name) && named_secret(value);
                    if named_secret(name) && !grant_list {
                        read_node(first, key, container, scalars, out);
                        read_node(second, Some(&ReadKey::new(name)), container, scalars, out);
                        return;
                    }
                }
            }
            for item in items {
                read_node(item, key, container, scalars, out);
            }
        }
        JsonNode::Object(members, _) => {
            let container = container || key.is_some_and(|key| key.container);
            let secret = key.filter(|key| key.secret);
            let names = || {
                members
                    .iter()
                    .filter(|(field, _)| NAMERS.contains(&field.to_ascii_lowercase().as_str()))
                    .filter_map(|(_, node)| text(node))
            };
            let named = names()
                .find(|name| named_secret(name))
                .or_else(|| names().find(|name| named_user(name)))
                .map(ReadKey::new);
            for (child, item) in members {
                let key = match (secret, &named) {
                    (Some(secret), _) if !ordinary_field(child) => secret.clone(),
                    (_, Some(name)) if holds_its_parent(child) => name.clone(),
                    _ => ReadKey::new(child),
                };
                // The array a grant word holds lists grants, `password` among them.
                match item {
                    JsonNode::Array(grants, _) if grant_key(child) => {
                        for grant in grants {
                            read_node(grant, Some(&key), container, scalars, out);
                        }
                    }
                    _ => read_node(item, Some(&key), container, scalars, out),
                }
            }
        }
    }
}

/// The scalars of a JSON value that are a secret by the name they
/// are read under ([`readings`], [`ReadKey::keyed`], a secrets container), by
/// index, with that name: the audit redactor masks what the export masks.
pub(crate) fn keyed_secrets(tree: &JsonTree) -> Vec<Option<Rc<ReadKey>>> {
    readings(tree)
        .into_iter()
        .zip(&tree.scalars)
        .map(|(reading, scalar)| {
            let key = reading.key.as_deref();
            let secret = match scalar {
                JsonScalar::Str(text) => {
                    let literal = literal_part(text);
                    !literal.is_empty()
                        && (reading.container || key.is_some_and(|key| key.keyed(&literal)))
                }
                JsonScalar::Number(_) => reading.container || key.is_some_and(|key| key.secret),
                JsonScalar::Other => false,
            };
            secret.then(|| reading.key.unwrap_or_else(|| ReadKey::new("")))
        })
        .collect()
}

/// A definition the export could not mask: it is not exported at all.
#[derive(Debug)]
pub struct RedactionError {
    kind: &'static str,
    name: String,
    error: serde_json::Error,
}

impl std::fmt::Display for RedactionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the {} \"{}\" could not be prepared for export without its secrets: {}",
            self.kind, self.name, self.error
        )
    }
}

impl std::error::Error for RedactionError {}

/// Reads `item` as the JSON it is exported as, by the rules of `tables`, and
/// takes back what was masked. A field that cannot hold the marker (a typed
/// value a rule does not keep) is an error, never a panic.
fn redact_as<T: Serialize + DeserializeOwned>(
    item: &mut T,
    kind: &'static str,
    (resource_id, name): (&str, &str),
    tables: &'static [Fields],
    repository: bool,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError> {
    let failed = |error| RedactionError {
        kind,
        name: name.to_owned(),
        error,
    };
    let before = found.len();
    let mut value = serde_json::to_value(&*item).map_err(failed)?;
    Scope {
        kind,
        resource_id,
        name,
        found: &mut *found,
        repository,
        references: false,
    }
    .walk("", tables, &mut value);
    if found.len() > before {
        // Nothing is listed for an export that failed.
        *item = serde_json::from_value(value).map_err(|error| {
            found.truncate(before);
            failed(error)
        })?;
    }
    Ok(())
}

/// An item the export reads, of a kind (a [`kind`]): its serialized form,
/// and the id and name its findings are listed under.
pub trait Resource<K>: Serialize + DeserializeOwned + Clone {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
}

/// The kinds of [`Resource`]: one per model the export reads.
pub mod kind {
    pub enum Workflow {}
    pub enum QuickPrompt {}
    pub enum QuickApi {}
    pub enum QuickExec {}
}

pub fn redact_workflow<W: Resource<kind::Workflow>>(
    workflow: &mut W,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError> {
    let (id, name) = (workflow.id().to_owned(), workflow.name().to_owned());
    with_baseline(
        workflow,
        ("workflow", &name),
        found,
        |item, found| redact_as(item, "workflow", (&id, &name), &[WORKFLOW], false, found),
        baseline::redact_workflow,
    )
}

pub fn redact_quick_prompt<P: Resource<kind::QuickPrompt>>(
    prompt: &mut P,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError> {
    let (id, name) = (prompt.id().to_owned(), prompt.name().to_owned());
    with_baseline(
        prompt,
        ("quick_prompt", &name),
        found,
        |item, found| {
            let tables = &[QUICK_PROMPT];
            redact_as(item, "quick_prompt", (&id, &name), tables, false, found)
        },
        baseline::redact_quick_prompt,
    )
}

pub fn redact_quick_api<A: Resource<kind::QuickApi>>(
    api: &mut A,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError> {
    let (id, name) = (api.id().to_owned(), api.name().to_owned());
    with_baseline(
        api,
        ("quick_api", &name),
        found,
        |item, found| redact_as(item, "quick_api", (&id, &name), QUICK_API, false, found),
        baseline::redact_quick_api,
    )
}

pub fn redact_quick_exec<E: Resource<kind::QuickExec>>(
    exec: &mut E,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError> {
    let (id, name) = (exec.id().to_owned(), exec.name().to_owned());
    with_baseline(
        exec,
        ("quick_exec", &name),
        found,
        |item, found| {
            let tables = &[QUICK_EXEC];
            redact_as(item, "quick_exec", (&id, &name), tables, false, found)
        },
        baseline::redact_quick_exec,
    )
}

pub enum RepositoryResource<'a, W, P, A, E> {
    Workflow(&'a mut W),
    QuickPrompt(&'a mut P),
    QuickApi(&'a mut A),
    QuickExec(&'a mut E),
}

pub fn redact_for_repository<W, P, A, E>(
    resource: RepositoryResource<'_, W, P, A, E>,
    found: &mut Vec<RedactedField>,
) -> Result<(), RedactionError>
where
    W: Resource<kind::Workflow>,
    P: Resource<kind::QuickPrompt>,
    A: Resource<kind::QuickApi>,
    E: Resource<kind::QuickExec>,
{
    type Base<'a, W, P, A, E> = baseline::RepositoryResource<'a, W, P, A, E>;
    match resource {
        RepositoryResource::Workflow(item) => {
            let (id, name) = (item.id().to_owned(), item.name().to_owned());
            with_baseline(
                item,
                ("workflow", &name),
                found,
                |item, found| redact_as(item, "workflow", (&id, &name), &[WORKFLOW], true, found),
                |item, found| {
                    baseline::redact_for_repository(Base::<W, P, A, E>::Workflow(item), found)
                },
            )
        }
        RepositoryResource::QuickPrompt(item) => {
            let (id, name) = (item.id().to_owned(), item.name().to_owned());
            with_baseline(
                item,
                ("quick_prompt", &name),
                found,
                |item, found| {
                    let tables = &[QUICK_PROMPT];
                    redact_as(item, "quick_prompt", (&id, &name), tables, true, found)
                },
                |item, found| {
                    baseline::redact_for_repository(Base::<W, P, A, E>::QuickPrompt(item), found)
                },
            )
        }
        RepositoryResource::QuickApi(item) => {
            let (id, name) = (item.id().to_owned(), item.name().to_owned());
            with_baseline(
                item,
                ("quick_api", &name),
                found,
                |item, found| redact_as(item, "quick_api", (&id, &name), QUICK_API, true, found),
                |item, found| {
                    baseline::redact_for_repository(Base::<W, P, A, E>::QuickApi(item), found)
                },
            )
        }
        RepositoryResource::QuickExec(item) => {
            let (id, name) = (item.id().to_owned(), item.name().to_owned());
            with_baseline(
                item,
                ("quick_exec", &name),
                found,
                |item, found| {
                    let tables = &[QUICK_EXEC];
                    redact_as(item, "quick_exec", (&id, &name), tables, true, found)
                },
                |item, found| {
                    baseline::redact_for_repository(Base::<W, P, A, E>::QuickExec(item), found)
                },
            )
        }
    }
}

/// `extended` (these readers) on `item`, joined with the baseline readers
/// ([`crate::core::baseline`]) on a copy of it: a field either replaces is
/// replaced, so no reading here masks less than they did.
fn with_baseline<T: Serialize + DeserializeOwned + Clone>(
    item: &mut T,
    (kind, name): (&'static str, &str),
    found: &mut Vec<RedactedField>,
    extended: impl FnOnce(&mut T, &mut Vec<RedactedField>) -> Result<(), RedactionError>,
    base: impl FnOnce(&mut T, &mut Vec<baseline::RedactedField>) -> Result<(), baseline::RedactionError>,
) -> Result<(), RedactionError> {
    let failed = |error| RedactionError {
        kind,
        name: name.to_owned(),
        error,
    };
    let mut copy = item.clone();
    let mut base_found = Vec::new();
    base(&mut copy, &mut base_found)
        .map_err(|error| failed(serde::de::Error::custom(error.to_string())))?;
    let original = (!base_found.is_empty())
        .then(|| serde_json::to_value(&*item))
        .transpose()
        .map_err(failed)?;
    let before = found.len();
    extended(item, found)?;
    let Some(original) = original else {
        return Ok(());
    };
    let based = serde_json::to_value(&copy).map_err(failed)?;
    let mut value = serde_json::to_value(&*item).map_err(failed)?;
    unite_fields(&original, &mut value, &based);
    *item = serde_json::from_value(value).map_err(|error| {
        found.truncate(before);
        failed(error)
    })?;
    join_found(found, before, base_found);
    Ok(())
}

/// `found` with each field of `base_found` it does not list after `before`.
fn join_found(
    found: &mut Vec<RedactedField>,
    before: usize,
    base_found: Vec<baseline::RedactedField>,
) {
    let mut listed: std::collections::HashSet<RedactedField> =
        found[before..].iter().cloned().collect();
    for field in base_found {
        let field = RedactedField {
            kind: field.kind,
            resource_id: field.resource_id,
            name: field.name,
            field: field.field,
        };
        if listed.insert(field.clone()) {
            found.push(field);
        }
    }
}

/// `value` (what these readers wrote of `original`) with what `based` (the
/// baseline's) changed and it left: a field both changed differently is
/// replaced whole. Subtrees of the same shape are walked, and compared only
/// where they differ in shape or at a leaf, so each node is compared once.
fn unite_fields(original: &Value, value: &mut Value, based: &Value) {
    match (original, &mut *value, based) {
        (Value::Object(original), Value::Object(fields), Value::Object(based)) => {
            for (key, field) in fields.iter_mut() {
                if let (Some(original), Some(based)) = (original.get(key), based.get(key)) {
                    unite_fields(original, field, based);
                }
            }
        }
        (Value::Array(original), Value::Array(items), Value::Array(based))
            if original.len() == items.len() && original.len() == based.len() =>
        {
            for ((original, item), based) in original.iter().zip(items.iter_mut()).zip(based) {
                unite_fields(original, item, based);
            }
        }
        (_, item, _) if based == original || *item == *based => {}
        (_, item, _) if *item == *original => *item = based.clone(),
        (_, item, _) => *item = Value::String(REDACTED.to_owned()),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "export_secrets_test.rs"]
mod tests;
