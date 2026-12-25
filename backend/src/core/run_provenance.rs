//! What an audit run can prove it read (KT-1308): the dependency watch it was
//! handed and the URLs its agent fetched. The documentary check holds the
//! `[src: deps: …]` and `[src: url: …]` citations of a written doc against
//! them whatever the anti-hallucination mode: a version "read" from a source
//! the run never opened is invented, and is refused in favour of
//! `not verified: no source`.

use std::collections::{BTreeMap, BTreeSet};

use crate::core::anti_halluc::{
    api_reference, blank_code, extract_source_markers, markers_at, url_reference,
};
use crate::core::version_sources::{verify_dep_marker, DependencySnapshot};

/// A normalized address with the parameters of its query in one order.
fn page_key(address: &str) -> String {
    let Some((page, query)) = address.split_once('?') else {
        return address.to_owned();
    };
    let mut params: Vec<&str> = query.split('&').collect();
    params.sort_unstable();
    format!("{page}?{}", params.join("&"))
}

/// The citation check of one audit run.
#[derive(Debug, Clone, Default)]
pub struct RunProvenance {
    /// The dependency watch injected into the run; `None` when it had none, in
    /// which case no `deps:` citation can be backed.
    pub deps: Option<DependencySnapshot>,
    /// The watches injected into this run and the runs it resumes: a step
    /// carried over cites the one it was handed.
    pub earlier: Vec<DependencySnapshot>,
    /// The URLs the agent fetched, normalized; `None` when the run's agent does
    /// not report its tool inputs (the fetches cannot be told apart, so a
    /// `url:` citation is left unchecked rather than refused).
    pub fetched: Option<BTreeSet<String>>,
}

impl RunProvenance {
    /// What the run holds so far: its dependency watch and the pages its agent
    /// fetched up to now.
    pub fn of(deps: &Option<DependencySnapshot>, tracker: &FetchTracker) -> Self {
        Self {
            deps: deps.clone(),
            earlier: tracker.watches.clone(),
            fetched: tracker.fetched(),
        }
    }

    /// Why the run cannot back the marker `[src: raw]`; `None` when it can, or
    /// when the marker is not one a run is held to.
    fn problem(&self, raw: &str) -> Option<String> {
        if let Some((status, detail)) = verify_dep_marker(raw, self.deps.as_ref()) {
            let held = |watch: &DependencySnapshot| {
                verify_dep_marker(raw, Some(watch)).is_some_and(|(s, _)| !s.is_fabricated())
            };
            return (status.is_fabricated() && !self.earlier.iter().any(held)).then(|| {
                format!(
                    "`[src: {raw}]` is not backed by this run: {detail}. Write \
                     `not verified: no source` instead of a version the dependency watch \
                     does not hold"
                )
            });
        }
        let fetched = self.fetched.as_ref()?;
        let url = normalize_url(&url_reference(raw).or_else(|| api_reference(raw))?);
        let cited = page_key(&url);
        let held = fetched.iter().any(|read| page_key(read) == cited);
        (!held).then(|| {
            format!(
                "`[src: {raw}]` was never fetched in this run. Fetch that page and read it, \
                 or write `not verified: no source` instead of a version or date taken from \
                 memory"
            )
        })
    }

    /// `text` with every marker the run cannot back replaced by
    /// `not verified: no source`; `None` when there is none. Quoted examples are
    /// left as they are, like in [`Self::problems`].
    pub fn without_unbacked(&self, text: &str) -> Option<String> {
        let mut chars: Vec<char> = text.chars().collect();
        let mut changed = false;
        for (at, raw) in markers_at(&blank_code(text)).into_iter().rev() {
            if self.problem(&raw).is_none() {
                continue;
            }
            let mut depth = 0i32;
            let closing = chars[at..].iter().position(|c| {
                depth += i32::from(*c == '[') - i32::from(*c == ']');
                depth == 0
            });
            let Some(length) = closing else {
                continue;
            };
            chars.splice(at..=at + length, "not verified: no source".chars());
            changed = true;
        }
        changed.then(|| chars.into_iter().collect())
    }

    /// One message per `deps:` / `url:` citation of `content` the run cannot
    /// back. Quoted examples (fences, inline code) are not citations.
    pub fn problems(&self, content: &str) -> Vec<String> {
        extract_source_markers(content)
            .iter()
            .filter_map(|raw| self.problem(raw))
            .collect()
    }
}

/// The one safe, canonical form of a page address, used on the stored side
/// (what a run fetched) and on the cited side (what a doc cites): scheme,
/// userinfo, host case, a leading `www.`, fragment and trailing `/` removed,
/// the value of a credential-style query parameter masked as `name=***` (the
/// name is judged after percent-decoding, so `%73ig` is `sig`), and vendor
/// token shapes redacted. Non-secret parameters are kept as written. Two
/// spellings of one page compare equal, nothing stored holds a secret, and the
/// form is idempotent: a stored URL normalizes to itself.
pub fn normalize_url(url: &str) -> String {
    let url = url.trim().split('#').next().unwrap_or("");
    let lower = url.to_ascii_lowercase();
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|scheme| lower.starts_with(scheme).then(|| &url[scheme.len()..]))
        .unwrap_or(url);
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let (path, query) = match tail.split_once('?') {
        Some((path, query)) => (path, Some(mask_credential_params(query))),
        None => (tail, None),
    };
    let path = path.trim_start_matches('/').trim_end_matches('/');
    let mut out = host.to_owned();
    if !path.is_empty() {
        out.push('/');
        out.push_str(path);
    }
    if let Some(query) = query.filter(|q| !q.is_empty()) {
        out.push('?');
        out.push_str(&query);
    }
    crate::core::redact::redact_secrets(&out)
}

/// A query string whose credential-style values (signatures, tokens, keys,
/// passwords) are replaced by `***`: `sig`, `X-Amz-Signature`, `access_token`…
/// A parameter is read after percent-decoding, so an encoded name or an
/// encoded `=` hides nothing; the masked parameter is written decoded.
fn mask_credential_params(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut start = 0;
    for (index, ch) in query.char_indices() {
        if ch == '&' || ch == ';' {
            out.push_str(&mask_param(&query[start..index]));
            out.push(ch);
            start = index + 1;
        }
    }
    out.push_str(&mask_param(&query[start..]));
    out
}

fn mask_param(pair: &str) -> String {
    let decoded = percent_decode(pair);
    match decoded.split_once('=') {
        Some((key, _)) if is_credential_param(key) => format!("{}=***", key.trim()),
        _ => pair.to_owned(),
    }
}

/// `%XX` and `+` decoded, repeatedly (`%2573` is `%73` is `s`): a name hidden
/// behind two layers of encoding is still read.
fn percent_decode(text: &str) -> String {
    let mut current = text.to_owned();
    for _ in 0..3 {
        let bytes = current.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
            match bytes[index] {
                b'%' if hex(index + 1).is_some() && hex(index + 2).is_some() => {
                    let high = hex(index + 1).unwrap_or(0);
                    let low = hex(index + 2).unwrap_or(0);
                    out.push((high * 16 + low) as u8);
                    index += 3;
                }
                b'+' => {
                    out.push(b' ');
                    index += 1;
                }
                byte => {
                    out.push(byte);
                    index += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn is_credential_param(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['_', '-', ' '], "");
    matches!(key.as_str(), "sig" | "key" | "code" | "sas" | "auth")
        || [
            "signature",
            "token",
            "secret",
            "password",
            "passwd",
            "apikey",
            "credential",
            "authorization",
        ]
        .iter()
        .any(|word| key.contains(word))
}

/// Whether a tool, by the name its runtime reports, opens a page by the `url`
/// it is given: Claude's `WebFetch`, Kronn's `web_fetch`, an MCP fetch tool, a
/// browser's `browser_navigate` / `navigate_page` / `new_page`.
pub(crate) fn opens_url(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "fetch", "navigate", "new_page", "browse", "goto", "scrape", "crawl",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// Whether a tool is a documentation lookup whose RESULT names the pages it
/// read (Context7): the agent then cites a URL it was handed, not one it sent.
pub(crate) fn returns_urls(name: &str) -> bool {
    name.to_ascii_lowercase().contains("context7")
}

/// A sub-agent runs its own tools; whether their calls surface in the parent's
/// stream is not something Kronn can rely on.
fn is_subagent(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "task" | "agent")
}

/// One simple command of a shell script: its words, and whether the lexer
/// could not read it with certainty (a heredoc, a quote left open).
struct Segment {
    words: Vec<String>,
    opaque: bool,
    /// Follows a `||`: it runs only when what precedes failed.
    fallback: bool,
    /// Follows a `&&` whose left side may fail.
    gated: bool,
    /// Its output feeds a pipe: its own failure does not show.
    piped: bool,
    /// The `;`-separated list it belongs to, and how deep in parentheses.
    list: usize,
    depth: usize,
}

/// A command that does not fail in practice, so what follows its `&&` runs.
fn hardly_fails(words: &[String]) -> bool {
    let command = words.iter().find(|word| !is_assignment(word));
    command.is_none_or(|name| {
        matches!(
            name.rsplit('/').next().unwrap_or(name),
            "cd" | "pushd"
                | "popd"
                | "pwd"
                | "mkdir"
                | "touch"
                | "rm"
                | "echo"
                | "printf"
                | "export"
                | "set"
                | "true"
                | ":"
                | "sleep"
                | "date"
                | "cat"
                | "head"
                | "tail"
                | "sort"
                | "tee"
                | "wc"
                | "curl"
                | "wget"
        )
    })
}

/// `NAME=value` before a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(key, _)| {
        !key.is_empty() && key.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

/// What is known of the commands being read, saved and restored around a
/// parenthesis.
#[derive(Clone, Copy, Default)]
struct Branch {
    fallback: bool,
    gated: bool,
    /// A command of the current list may have failed.
    doubtful: bool,
}

/// Accumulates the words and commands of a shell script.
#[derive(Default)]
struct Lexer {
    commands: Vec<Segment>,
    words: Vec<String>,
    word: String,
    in_word: bool,
    opaque: bool,
    branch: Branch,
    /// The branch each open parenthesis was met in.
    groups: Vec<Branch>,
    list: usize,
    /// Lists whose success does not say that every command ran.
    unsettled: BTreeSet<usize>,
    /// An `&&`, `||` or `|` waits for its right side.
    joining: bool,
    /// Set right after `<<`: the next word is the heredoc delimiter
    /// (`true` when the operator was `<<-`, which strips leading tabs).
    delimiter: Option<bool>,
    /// Heredocs whose body starts on the next line.
    bodies: Vec<(String, bool)>,
}

impl Lexer {
    fn end_word(&mut self) {
        if !self.in_word {
            return;
        }
        self.in_word = false;
        let word = std::mem::take(&mut self.word);
        if let Some(strip) = self.delimiter.take() {
            self.bodies.push((word.clone(), strip));
        }
        self.words.push(word);
    }

    fn end_command(&mut self) {
        self.end_word();
        if !self.words.is_empty() || self.opaque {
            self.joining = false;
            self.branch.doubtful |= self.opaque || !hardly_fails(&self.words);
            self.commands.push(Segment {
                words: std::mem::take(&mut self.words),
                opaque: self.opaque,
                fallback: self.branch.fallback,
                gated: self.branch.gated,
                piped: false,
                list: self.list,
                depth: self.groups.len(),
            });
        }
        self.opaque = false;
    }

    /// A control operator; `doubled` for `&&` and `||`.
    fn operator(&mut self, ch: char, doubled: bool) {
        self.end_command();
        match (ch, doubled) {
            ('|', true) => {
                self.unsettled.insert(self.list);
                self.branch.fallback = true;
                self.joining = true;
            }
            ('&', true) => {
                self.branch.fallback = false;
                self.branch.gated |= self.branch.doubtful;
                self.joining = true;
            }
            ('|', false) => {
                if let Some(last) = self.commands.last_mut() {
                    last.piped = true;
                }
                self.joining = true;
            }
            ('(', _) => {
                self.groups.push(self.branch);
                self.branch.doubtful = false;
                self.joining = false;
            }
            (')', _) => {
                if let Some(outer) = self.groups.pop() {
                    let doubtful = outer.doubtful || self.branch.doubtful;
                    self.branch = Branch { doubtful, ..outer };
                }
                self.joining = false;
            }
            (';' | '&' | '\n', _) if !self.joining => {
                if ch == '&' {
                    self.unsettled.insert(self.list);
                }
                let base = self.groups.last().copied().unwrap_or_default();
                self.branch = Branch {
                    doubtful: false,
                    ..base
                };
                if self.groups.is_empty() {
                    self.list += 1;
                }
            }
            _ => {}
        }
    }
}

/// The simple commands of a shell `script`, split at the control operators
/// (`;` `&` `|` newline, parentheses, backticks). Quotes group a word and are
/// dropped: what a quoted string says is one word, not a command. A `#`
/// comment (through the end of the line) and a heredoc body are data, never
/// commands. A command that holds a heredoc, or a quote left open, is marked
/// opaque: it is not read with certainty. Returned with the lists whose success
/// does not say that every command of them ran.
fn simple_commands(script: &str) -> (Vec<Segment>, BTreeSet<usize>) {
    let chars: Vec<char> = script.chars().collect();
    let mut lexer = Lexer::default();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        i += 1;
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    lexer.word.push(ch);
                }
            }
            Some(_) => match ch {
                '"' => quote = None,
                '\\' => match chars.get(i).copied() {
                    Some(next @ ('"' | '\\' | '$' | '`')) => {
                        lexer.word.push(next);
                        i += 1;
                    }
                    Some(next) => {
                        lexer.word.push('\\');
                        lexer.word.push(next);
                        i += 1;
                    }
                    None => {}
                },
                _ => lexer.word.push(ch),
            },
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    lexer.in_word = true;
                }
                '\\' => {
                    if let Some(next) = chars.get(i).copied() {
                        i += 1;
                        if next != '\n' {
                            lexer.word.push(next);
                            lexer.in_word = true;
                        }
                    }
                }
                '#' if !lexer.in_word => {
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                '<' if chars.get(i) == Some(&'<') && chars.get(i + 1) != Some(&'<') => {
                    lexer.end_word();
                    lexer.opaque = true;
                    i += 1;
                    let strip = chars.get(i) == Some(&'-');
                    if strip {
                        i += 1;
                    }
                    lexer.delimiter = Some(strip);
                }
                // `2>&1` and `&>file` are redirections.
                '&' if lexer.in_word && lexer.word.ends_with(['<', '>']) => lexer.word.push(ch),
                '&' if chars.get(i) == Some(&'>') => lexer.end_word(),
                ';' | '&' | '|' | '\n' | '(' | ')' | '`' => {
                    let doubled = matches!(ch, '&' | '|') && chars.get(i) == Some(&ch);
                    if doubled || (ch == '|' && chars.get(i) == Some(&'&')) {
                        i += 1;
                    }
                    lexer.operator(ch, doubled);
                    if ch == '\n' && !lexer.bodies.is_empty() {
                        for (delimiter, strip) in std::mem::take(&mut lexer.bodies) {
                            while i < chars.len() {
                                let end = chars[i..]
                                    .iter()
                                    .position(|c| *c == '\n')
                                    .map_or(chars.len(), |at| i + at);
                                let line: String = chars[i..end].iter().collect();
                                i = (end + 1).min(chars.len());
                                let line = if strip {
                                    line.trim_start_matches('\t')
                                } else {
                                    line.as_str()
                                };
                                if line == delimiter {
                                    break;
                                }
                            }
                        }
                    }
                }
                c if c.is_whitespace() => lexer.end_word(),
                c => {
                    lexer.word.push(c);
                    lexer.in_word = true;
                }
            },
        }
    }
    if quote.is_some() {
        lexer.opaque = true;
    }
    lexer.end_command();
    (lexer.commands, lexer.unsettled)
}

#[derive(Clone, Copy, PartialEq)]
enum Downloader {
    Curl,
    Wget,
}

/// What a `curl` / `wget` option takes.
enum OptionKind {
    /// A switch: it takes nothing.
    Flag,
    /// The next word (or the rest of the word it is written in) is its value.
    Value,
    /// It swallows the rest of the word it is written in (`wget -nv`).
    Rest,
}

const CURL_SHORT_FLAGS: &str = "0123456#:aBfgGhiIjJkLMnNOpqRsSvVZ";
const CURL_SHORT_VALUES: &str = "AbcCdDeEFHKmoPQrtTuUwxXyYz";
const WGET_SHORT_FLAGS: &str = "VhbdqvFcNSr46kKpmxEHL";
const WGET_SHORT_VALUES: &str = "eoaiBtOTwQlARDIXPUY";

const CURL_LONG_FLAGS: &[&str] = &[
    "silent",
    "show-error",
    "fail",
    "fail-with-body",
    "fail-early",
    "location",
    "location-trusted",
    "insecure",
    "verbose",
    "include",
    "head",
    "compressed",
    "globoff",
    "get",
    "remote-name",
    "remote-name-all",
    "remote-header-name",
    "remote-time",
    "progress-bar",
    "no-progress-meter",
    "http1.0",
    "http1.1",
    "http2",
    "http2-prior-knowledge",
    "http3",
    "ipv4",
    "ipv6",
    "netrc",
    "no-buffer",
    "raw",
    "tr-encoding",
    "show-headers",
    "create-dirs",
    "parallel",
    "no-keepalive",
    "anyauth",
    "basic",
    "digest",
    "negotiate",
    "ntlm",
    "tlsv1",
    "tlsv1.0",
    "tlsv1.1",
    "tlsv1.2",
    "tlsv1.3",
    "ssl",
    "ssl-reqd",
    "ssl-no-revoke",
    "no-sessionid",
    "retry-connrefused",
    "retry-all-errors",
    "next",
    "no-clobber",
    "junk-session-cookies",
    "post301",
    "post302",
    "post303",
    "path-as-is",
    "styled-output",
    "disable",
    "version",
    "help",
    "manual",
    "append",
    "use-ascii",
    "list-only",
    "proxytunnel",
    "proxy-insecure",
    "tcp-nodelay",
    "tcp-fastopen",
    "ignore-content-length",
    "disallow-username-in-url",
    "trace-time",
];

const CURL_LONG_VALUES: &[&str] = &[
    "data",
    "data-raw",
    "data-binary",
    "data-ascii",
    "data-urlencode",
    "json",
    "header",
    "output",
    "output-dir",
    "request",
    "request-target",
    "user-agent",
    "referer",
    "user",
    "form",
    "form-string",
    "write-out",
    "proxy",
    "proxy-user",
    "proxy-header",
    "preproxy",
    "cookie",
    "cookie-jar",
    "connect-timeout",
    "max-time",
    "retry",
    "retry-delay",
    "retry-max-time",
    "limit-rate",
    "range",
    "upload-file",
    "cacert",
    "capath",
    "cert",
    "cert-type",
    "key",
    "key-type",
    "resolve",
    "connect-to",
    "dump-header",
    "config",
    "oauth2-bearer",
    "max-redirs",
    "max-filesize",
    "time-cond",
    "noproxy",
    "interface",
    "continue-at",
    "ftp-port",
    "stderr",
    "trace",
    "trace-ascii",
    "unix-socket",
    "ciphers",
    "tls13-ciphers",
    "pinnedpubkey",
    "speed-limit",
    "speed-time",
    "keepalive-time",
    "local-port",
    "alt-svc",
    "hsts",
    "doh-url",
    "aws-sigv4",
    "netrc-file",
    "quote",
    "socks4",
    "socks4a",
    "socks5",
    "socks5-hostname",
    "url-query",
    "variable",
];

const WGET_LONG_FLAGS: &[&str] = &[
    "quiet",
    "verbose",
    "no-verbose",
    "debug",
    "continue",
    "timestamping",
    "no-clobber",
    "no-check-certificate",
    "check-certificate",
    "content-disposition",
    "trust-server-names",
    "spider",
    "server-response",
    "no-cache",
    "no-cookies",
    "keep-session-cookies",
    "no-parent",
    "recursive",
    "page-requisites",
    "convert-links",
    "backup-converted",
    "mirror",
    "no-directories",
    "force-directories",
    "no-host-directories",
    "background",
    "inet4-only",
    "inet6-only",
    "show-progress",
    "no-proxy",
    "no-dns-cache",
    "ignore-length",
    "retry-connrefused",
    "no-http-keep-alive",
    "span-hosts",
    "relative",
    "delete-after",
    "html-extension",
    "adjust-extension",
    "no-hsts",
    "no-config",
    "force-html",
    "version",
    "help",
    "no-glob",
    "passive-ftp",
    "content-on-error",
];

const WGET_LONG_VALUES: &[&str] = &[
    "output-document",
    "output-file",
    "append-output",
    "user-agent",
    "referer",
    "header",
    "post-data",
    "post-file",
    "user",
    "password",
    "http-user",
    "http-password",
    "ftp-user",
    "ftp-password",
    "proxy-user",
    "proxy-password",
    "tries",
    "timeout",
    "dns-timeout",
    "connect-timeout",
    "read-timeout",
    "wait",
    "waitretry",
    "limit-rate",
    "directory-prefix",
    "input-file",
    "base",
    "execute",
    "level",
    "accept",
    "reject",
    "accept-regex",
    "reject-regex",
    "domains",
    "exclude-domains",
    "include-directories",
    "exclude-directories",
    "load-cookies",
    "save-cookies",
    "ca-certificate",
    "ca-directory",
    "certificate",
    "certificate-type",
    "private-key",
    "private-key-type",
    "bind-address",
    "method",
    "body-data",
    "body-file",
    "quota",
    "secure-protocol",
    "progress",
    "restrict-file-names",
    "default-page",
];

fn short_option(tool: Downloader, c: char) -> Option<OptionKind> {
    let (flags, values) = match tool {
        Downloader::Curl => (CURL_SHORT_FLAGS, CURL_SHORT_VALUES),
        Downloader::Wget => (WGET_SHORT_FLAGS, WGET_SHORT_VALUES),
    };
    if tool == Downloader::Wget && c == 'n' {
        // `-nv` `-nc` `-nd` `-nH` `-np`: `n` and what follows it is one option.
        Some(OptionKind::Rest)
    } else if flags.contains(c) {
        Some(OptionKind::Flag)
    } else if values.contains(c) {
        Some(OptionKind::Value)
    } else {
        None
    }
}

fn long_option(tool: Downloader, name: &str) -> Option<OptionKind> {
    let (flags, values) = match tool {
        Downloader::Curl => (CURL_LONG_FLAGS, CURL_LONG_VALUES),
        Downloader::Wget => (WGET_LONG_FLAGS, WGET_LONG_VALUES),
    };
    if flags.contains(&name) {
        Some(OptionKind::Flag)
    } else if values.contains(&name) {
        Some(OptionKind::Value)
    } else {
        None
    }
}

/// A shell redirection written as a word: whether its target is the next word
/// (`>` `2>>` `<`) or part of the word (`>out`). `None` for any other word.
fn redirection(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.starts_with(['<', '>']) {
        Some(rest.trim_start_matches(['<', '>']).is_empty())
    } else {
        None
    }
}

/// An option that makes `curl` / `wget` print something and exit: with it on
/// the command line, whatever else is written (a URL included) transfers
/// nothing.
fn displays_and_exits(tool: Downloader, long: Option<&str>, short: Option<char>) -> bool {
    match tool {
        Downloader::Curl => {
            matches!(long, Some("version" | "help" | "manual"))
                || matches!(short, Some('V' | 'h' | 'M'))
        }
        Downloader::Wget => {
            matches!(long, Some("version" | "help")) || matches!(short, Some('V' | 'h'))
        }
    }
}

/// The options a wrapper command (`sudo`, `env`, `xargs`, `timeout`…) takes
/// before the command it runs.
struct WrapperOptions {
    /// Short switches.
    flags: &'static str,
    /// Short options whose value is the next word (or the rest of their word).
    values: &'static str,
    /// Short options whose value, if any, is written in their own word
    /// (`xargs -i{}`).
    attached: &'static str,
    long_flags: &'static [&'static str],
    long_values: &'static [&'static str],
    /// Long options whose value, if any, follows an `=`.
    long_attached: &'static [&'static str],
    /// `nice -10`: a number is an option.
    numeric: bool,
}

const NO_OPTIONS: WrapperOptions = WrapperOptions {
    flags: "",
    values: "",
    attached: "",
    long_flags: &[],
    long_values: &[],
    long_attached: &[],
    numeric: false,
};

/// The options of a wrapper, or `None` when `name` is not a wrapper this reader
/// looks through. `--help` / `--version` (and any option not listed) are not
/// there: a wrapper invoked with them is not read.
fn wrapper_options(name: &str) -> Option<WrapperOptions> {
    Some(match name {
        "sudo" => WrapperOptions {
            flags: "AbEHnPS",
            values: "CDgpRrTtUu",
            long_flags: &["non-interactive", "stdin", "set-home", "background"],
            long_values: &["user", "group", "chdir", "prompt", "role", "type"],
            long_attached: &["preserve-env"],
            ..NO_OPTIONS
        },
        "env" => WrapperOptions {
            flags: "i0v",
            values: "uC",
            long_flags: &["ignore-environment", "null", "debug"],
            long_values: &["unset", "chdir"],
            ..NO_OPTIONS
        },
        "command" => WrapperOptions {
            flags: "p",
            ..NO_OPTIONS
        },
        "exec" => WrapperOptions {
            flags: "cl",
            values: "a",
            ..NO_OPTIONS
        },
        "nohup" => NO_OPTIONS,
        "time" => WrapperOptions {
            flags: "pav",
            values: "fo",
            long_flags: &["portability", "verbose", "append"],
            long_values: &["format", "output"],
            ..NO_OPTIONS
        },
        "nice" => WrapperOptions {
            values: "n",
            long_values: &["adjustment"],
            numeric: true,
            ..NO_OPTIONS
        },
        "timeout" => WrapperOptions {
            flags: "v",
            values: "ks",
            long_flags: &["foreground", "preserve-status", "verbose"],
            long_values: &["kill-after", "signal"],
            ..NO_OPTIONS
        },
        "xargs" => WrapperOptions {
            flags: "0prtxo",
            values: "adEILnPsJ",
            attached: "ile",
            long_flags: &[
                "null",
                "no-run-if-empty",
                "verbose",
                "interactive",
                "open-tty",
                "exit",
            ],
            long_values: &[
                "arg-file",
                "delimiter",
                "max-args",
                "max-procs",
                "max-chars",
            ],
            long_attached: &["replace", "eof", "max-lines"],
            numeric: false,
        },
        "stdbuf" => WrapperOptions {
            values: "ioe",
            long_values: &["input", "output", "error"],
            ..NO_OPTIONS
        },
        _ => return None,
    })
}

/// The words of a wrapper invocation that follow its options (the command it
/// runs), or `None` when an option is not one this wrapper is known to take: its
/// value could be taken for the command.
fn after_wrapper_options<'a>(
    spec: &WrapperOptions,
    mut rest: &'a [String],
) -> Option<&'a [String]> {
    while let Some(arg) = rest.first().map(String::as_str) {
        if arg == "--" {
            return Some(&rest[1..]);
        }
        if !arg.starts_with('-') {
            return Some(rest);
        }
        rest = &rest[1..];
        if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let known = (spec.long_flags.contains(&name) && attached.is_none())
                || spec.long_attached.contains(&name);
            if !known {
                if !spec.long_values.contains(&name) {
                    return None;
                }
                if attached.is_none() {
                    rest = rest.get(1..)?;
                }
            }
            continue;
        }
        let cluster = &arg[1..];
        if cluster.is_empty() {
            return None;
        }
        for (at, c) in cluster.char_indices() {
            if spec.flags.contains(c) || (spec.numeric && c.is_ascii_digit()) {
                continue;
            }
            if spec.attached.contains(c) {
                break;
            }
            if spec.values.contains(c) {
                if at + c.len_utf8() == cluster.len() {
                    rest = rest.get(1..)?;
                }
                break;
            }
            return None;
        }
    }
    Some(rest)
}

/// Whether an option of a download leaves its page unread: only the headers are
/// asked for, or the body is thrown away.
fn leaves_page_unread(tool: Downloader, option: &str, value: Option<&str>) -> bool {
    match tool {
        Downloader::Curl => {
            matches!(option, "I" | "head")
                || (matches!(option, "o" | "output") && value == Some("/dev/null"))
        }
        Downloader::Wget => {
            option == "spider"
                || (matches!(option, "O" | "output-document") && value == Some("/dev/null"))
        }
    }
}

fn is_http_url(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// The destination URLs of one `curl` / `wget` invocation, or `None` when the
/// invocation is not fully understood: an option this reader does not know (it
/// may take a value, and that value may be a URL that is not a destination), so
/// nothing of it is credited.
fn destination_urls(tool: Downloader, args: &[String]) -> Option<Vec<String>> {
    let mut urls: Vec<&str> = Vec::new();
    let mut positional_only = false;
    let mut next = 0;
    while next < args.len() {
        let arg = args[next].as_str();
        next += 1;
        if positional_only {
            urls.push(arg);
        } else if let Some(target_is_next) = redirection(arg) {
            let target = match target_is_next {
                true => args.get(next).map_or("", String::as_str),
                false => arg.trim_start_matches(['1', '>']),
            };
            // `wget` writes the page to a file, not to its output.
            let output = arg.trim_start_matches('1').starts_with('>');
            if tool == Downloader::Curl && output && target == "/dev/null" {
                return None;
            }
            if target_is_next {
                next += 1;
            }
        } else if arg == "--" {
            positional_only = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if tool == Downloader::Curl && name == "url" {
                // The destination, as a value.
                match attached {
                    Some(value) => urls.push(value),
                    None => {
                        urls.extend(args.get(next).map(String::as_str));
                        next += 1;
                    }
                }
                continue;
            }
            let value = attached.or_else(|| args.get(next).map(String::as_str));
            if displays_and_exits(tool, Some(name), None) || leaves_page_unread(tool, name, value) {
                return None;
            }
            match long_option(tool, name)? {
                OptionKind::Flag if attached.is_some() => return None,
                OptionKind::Flag => {}
                OptionKind::Value | OptionKind::Rest => {
                    if attached.is_none() {
                        next += 1;
                    }
                }
            }
        } else if arg.len() > 1 && arg.starts_with('-') {
            let cluster = &arg[1..];
            for (at, c) in cluster.char_indices() {
                let rest = &cluster[at + c.len_utf8()..];
                let value = match rest {
                    "" => args.get(next).map(String::as_str),
                    _ => Some(rest),
                };
                if displays_and_exits(tool, None, Some(c))
                    || leaves_page_unread(tool, c.encode_utf8(&mut [0; 4]), value)
                {
                    return None;
                }
                match short_option(tool, c)? {
                    OptionKind::Flag => {}
                    OptionKind::Rest => break,
                    OptionKind::Value => {
                        if at + c.len_utf8() == cluster.len() {
                            next += 1;
                        }
                        break;
                    }
                }
            }
        } else {
            urls.push(arg);
        }
    }
    Some(
        urls.into_iter()
            .filter(|word| is_http_url(word))
            .map(normalize_url)
            .filter(|url| !url.is_empty())
            .collect(),
    )
}

/// The pages one simple command downloads. Conservative: a URL is credited
/// only when the command is a real `curl` / `wget` invocation that is fully
/// understood (no heredoc, no quote left open, no option this reader does not
/// know) and the URL is a destination argument of it. A URL that is printed,
/// quoted, a comment, a heredoc line, or the value of an option (`--proxy`,
/// `-o`, `-O`, `--referer`…) is text, not a fetch; a command that is not fully
/// understood credits nothing. Wrappers (`sudo`, `env`, `xargs`…) are looked
/// through, and the script of `sh -c` is read in turn; `settled` when a failure
/// of this command would have failed the whole call.
fn download_urls(words: &[String], opaque: bool, depth: usize, settled: bool) -> Vec<String> {
    if opaque {
        return Vec::new();
    }
    let mut rest = words;
    let tool = loop {
        let Some(first) = rest.first() else {
            return Vec::new();
        };
        let name = first.rsplit('/').next().unwrap_or(first);
        if is_assignment(first) {
            rest = &rest[1..];
            continue;
        }
        if let Some(spec) = wrapper_options(name) {
            // The options of the wrapper are read, values included
            // (`xargs -I curl`: `curl` is a replacement token, not the
            // command). An option it is not known to take, `--help` and
            // `command -v` (a lookup, not a run) among them: nothing is read.
            let Some(after) = after_wrapper_options(&spec, &rest[1..]) else {
                return Vec::new();
            };
            // `timeout` takes the duration before its command.
            rest = if name == "timeout" {
                after.get(1..).unwrap_or(&[])
            } else {
                after
            };
            continue;
        }
        if matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh") {
            return match shell_script(&rest[1..]) {
                Some(script) if depth < 4 => script_urls(script, depth + 1, settled),
                _ => Vec::new(),
            };
        }
        break match name {
            "curl" | "curl.exe" => Downloader::Curl,
            "wget" | "wget.exe" => Downloader::Wget,
            _ => return Vec::new(),
        };
    };
    destination_urls(tool, &rest[1..]).unwrap_or_default()
}

/// The script a shell invocation runs (`bash -lc '…'`): `None` without `-c`, for
/// a shell that only checks the syntax (`-n`), or an option it is not known to take.
fn shell_script(args: &[String]) -> Option<&str> {
    let mut given = false;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--norc" | "--noprofile" | "--login" | "--posix" => {}
            _ if arg.starts_with("--") => return None,
            _ if arg.len() > 1 && arg.starts_with(['-', '+']) => {
                if arg.contains(['n', 'D']) {
                    return None;
                }
                given |= arg.contains('c');
                if arg.contains(['o', 'O']) && args.next()? == "noexec" {
                    return None;
                }
            }
            script => return given.then_some(script),
        }
    }
    None
}

/// The pages the `curl` / `wget` invocations of a shell `script` download.
fn command_urls(script: &str, depth: usize) -> Vec<String> {
    script_urls(script, depth, true)
}

/// Only the commands that ran for sure: not the body of a condition, a loop or a
/// function, not what follows a `||`, nor anything after `exit` / `return`. What
/// follows a `&&` whose left side may fail counts when the script ends on it:
/// `settled`, its success says that it ran.
fn script_urls(script: &str, depth: usize, settled: bool) -> Vec<String> {
    let (commands, unsettled) = simple_commands(script);
    let last = commands.last().map(|command| command.list);
    let mut urls = Vec::new();
    let mut blocks = 0usize;
    for segment in commands {
        for word in &segment.words {
            match word.as_str() {
                "do" | "then" | "else" | "!" => continue,
                "if" | "while" | "until" | "for" | "case" | "select" | "function" | "{" => {
                    blocks += 1
                }
                "fi" | "done" | "esac" | "}" => blocks = blocks.saturating_sub(1),
                _ => {}
            }
            break;
        }
        if blocks > 0 {
            continue;
        }
        let first = segment.words.first().map(String::as_str);
        if matches!(first, Some("exit" | "return")) {
            // `cd x || exit 1`: had it exited, the call would have failed.
            let failure = match segment.words.get(1) {
                Some(code) => code != "0",
                None => segment.fallback,
            };
            let conditional = segment.fallback || segment.gated;
            if conditional && failure && settled && segment.depth == 0 {
                continue;
            }
            break;
        }
        let shows = settled
            && segment.depth == 0
            && Some(segment.list) == last
            && !unsettled.contains(&segment.list);
        if !segment.fallback && (!segment.gated || shows) {
            urls.extend(download_urls(
                &segment.words,
                segment.opaque,
                depth,
                shows && !segment.piped,
            ));
        }
    }
    urls
}

/// The `command` string of a tool input excerpt that was cut before its JSON
/// closed: the part of the script that is still there.
fn salvaged_command(input: &str) -> Option<String> {
    let tail = input.split("\"command\":").nth(1)?.trim_start();
    let body = tail.strip_prefix('"')?;
    let mut end = body.len();
    let mut escaped = false;
    for (index, ch) in body.char_indices() {
        match (escaped, ch) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, '"') => {
                end = index;
                break;
            }
            _ => {}
        }
    }
    let body = &body[..end];
    Some(serde_json::from_str::<String>(&format!("\"{body}\"")).unwrap_or_else(|_| body.to_owned()))
}

fn url_pattern() -> &'static regex_lite::Regex {
    static PATTERN: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| {
        regex_lite::Regex::new(r#"https?://[^\s"'<>\\`)\]}|;]+"#).expect("url pattern compiles")
    })
}

/// Every normalized `http(s)` URL written in `text`.
pub(crate) fn urls_in(text: &str) -> Vec<String> {
    url_pattern()
        .find_iter(text)
        .map(|m| normalize_url(m.as_str().trim_end_matches(['.', ',', ':'])))
        .filter(|u| !u.is_empty())
        .collect()
}

/// The text of a tool result: a string, or the `text` blocks of an array.
pub(crate) fn result_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The pages one tool call reads, from its structured input: the `url` of a
/// page opener (`opens`: a fetch or a browser navigation), the URLs of a
/// `curl` / `wget` command. Read from the whole input, before any excerpt.
pub(crate) fn input_urls(opens: bool, input: &serde_json::Value) -> Vec<String> {
    let mut urls = Vec::new();
    if opens {
        let single = input.get("url").and_then(|u| u.as_str());
        let many = input
            .get("urls")
            .and_then(|u| u.as_array())
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str());
        urls.extend(
            single
                .into_iter()
                .chain(many)
                .map(normalize_url)
                .filter(|u| !u.is_empty()),
        );
    }
    match input.get("command") {
        Some(serde_json::Value::Array(parts)) => {
            let words: Vec<String> = parts
                .iter()
                .filter_map(|part| part.as_str().map(str::to_owned))
                .collect();
            urls.extend(download_urls(&words, false, 0, true));
        }
        Some(serde_json::Value::String(script)) => urls.extend(command_urls(script, 0)),
        _ => {}
    }
    urls
}

/// The page a call through Kronn's API broker read. A plugin whose address is not
/// in `services` (yours to set), or a saved Quick API, names no page.
fn brokered_call(input: &str, services: &BTreeMap<String, String>) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(input).ok()?;
    let text = |value: &serde_json::Value| match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let fields = |key: &str| {
        let object = json.get(key).and_then(|value| value.as_object());
        object.into_iter().flatten()
    };
    let base = services.get(json.get("api_plugin_slug")?.as_str()?)?;
    let mut address = json.get("endpoint_path")?.as_str()?.to_owned();
    for (name, value) in fields("path_params") {
        for slot in [format!("{{{{{name}}}}}"), format!("{{{name}}}")] {
            address = address.replace(&slot, &text(value));
        }
    }
    for (name, value) in fields("query") {
        address.push(if address.contains('?') { '&' } else { '?' });
        address.push_str(&format!("{name}={}", text(value)));
    }
    let address = address.trim_start_matches('/');
    let base = base.trim_end_matches('/');
    (!address.contains(['{', '}'])).then(|| normalize_url(&format!("{base}/{address}")))
}

/// The pages one tool call reads, from the input text it reported. A bounded
/// excerpt may be cut: the `url` or the command it still holds is salvaged.
fn call_urls(name: &str, input: &str, services: &BTreeMap<String, String>) -> Vec<String> {
    if name.to_ascii_lowercase().ends_with("api_call") {
        return brokered_call(input, services).into_iter().collect();
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(input) {
        return input_urls(opens_url(name), &json);
    }
    let mut urls = Vec::new();
    if opens_url(name) {
        let url = input
            .split("\"url\":\"")
            .nth(1)
            .and_then(|tail| tail.split('"').next());
        urls.extend(url.map(normalize_url).filter(|u| !u.is_empty()));
    }
    if let Some(script) = salvaged_command(input) {
        // The end of the script is missing.
        urls.extend(script_urls(&script, 0, false));
    }
    urls
}

/// The pages the agents of a run read, and the dependency watches it was handed.
/// Only a call reported as finished without an error read something. Kept on the run, so the run that
/// resumes it starts from there.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FetchTracker {
    /// What each call still without a result opened, by call id.
    #[serde(skip)]
    pending: BTreeMap<String, Vec<String>>,
    /// Ids of the documentation calls whose result is read for URLs.
    #[serde(skip)]
    docs_calls: BTreeSet<String>,
    urls: BTreeSet<String>,
    observable: bool,
    #[serde(default)]
    watches: Vec<DependencySnapshot>,
    /// The address each API plugin serves, by slug.
    #[serde(skip)]
    services: BTreeMap<String, String>,
}

impl Default for FetchTracker {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
            docs_calls: BTreeSet::new(),
            urls: BTreeSet::new(),
            observable: true,
            watches: Vec::new(),
            services: BTreeMap::new(),
        }
    }
}

impl FetchTracker {
    /// What the resumed run had read, as [`Self::saved`] kept it. A run that
    /// kept nothing (an older Kronn) leaves the pages it read unknown.
    pub fn resumed(saved: Option<&str>) -> Self {
        saved
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_else(|| Self {
                observable: false,
                ..Self::default()
            })
    }

    /// Knows where the API broker sends the calls of each plugin.
    pub fn with_services(mut self, services: BTreeMap<String, String>) -> Self {
        self.services = services;
        self
    }

    pub fn saved(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The dependency watch handed to the run's agents.
    pub fn injected(&mut self, watch: &Option<DependencySnapshot>) {
        if let Some(watch) = watch.as_ref().filter(|w| !self.watches.contains(w)) {
            self.watches.push(watch.clone());
        }
    }

    /// Adds what another agent of the same run read.
    pub fn absorb(&mut self, other: &Self) {
        self.observable &= other.observable;
        self.urls.extend(other.urls.iter().cloned());
    }

    fn record(&mut self, name: &str, input: &str) -> Vec<String> {
        if is_subagent(name) {
            self.observable = false;
        }
        call_urls(name, input, &self.services)
    }

    /// One raw stream-json line: the complete tool calls of an `assistant`
    /// message, and the result a documentation tool (Context7) sent back to the
    /// agent, whose pages are the ones the agent read.
    pub fn ingest_line(&mut self, line: &str) {
        if !line.contains("\"tool_use\"") && !line.contains("\"tool_result\"") {
            return;
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            return;
        };
        let Some(blocks) = json.pointer("/message/content").and_then(|c| c.as_array()) else {
            return;
        };
        for block in blocks {
            match block.get("type").and_then(|t| t.as_str()) {
                Some("tool_use") => {
                    let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let input = block
                        .get("input")
                        .map(|i| i.to_string())
                        .unwrap_or_default();
                    let urls = self.record(name, &input);
                    if let Some(id) = block.get("id").and_then(|id| id.as_str()) {
                        if returns_urls(name) {
                            self.docs_calls.insert(id.to_owned());
                        }
                        self.pending.insert(id.to_owned(), urls);
                    }
                }
                Some("tool_result") => {
                    let id = block.get("tool_use_id").and_then(|id| id.as_str());
                    let opened = id.and_then(|id| self.pending.remove(id));
                    if block.get("is_error").and_then(|e| e.as_bool()) == Some(true) {
                        continue;
                    }
                    self.urls.extend(opened.into_iter().flatten());
                    if id.is_some_and(|id| self.docs_calls.contains(id)) {
                        let text = block.get("content").map(result_text).unwrap_or_default();
                        self.urls.extend(urls_in(&text));
                    }
                }
                _ => {}
            }
        }
    }

    /// The fetches an ACP-hosted agent (Claude and Codex through their adapters,
    /// the native ACP agents) reported in the tool traces its process captured.
    /// A trace carries the pages its call opened, and the pages a documentation
    /// tool returned (read where the result is seen, never the result itself).
    /// A documentation call whose result was not seen leaves the pages the
    /// agent read unknown: the run's `url:` citations are then left unchecked.
    pub fn ingest_traces(&mut self, captured: &[String]) {
        for trace in crate::agents::tool_trace::collect(captured) {
            let failed = matches!(trace.status.as_deref(), Some("failed" | "cancelled"));
            if failed {
                // It read nothing; a failed sub-agent may still have.
                self.observable &= !trace.name.as_deref().is_some_and(is_subagent);
                continue;
            }
            let Some(name) = trace.name.as_deref() else {
                if trace.status.as_deref() == Some("completed") {
                    self.urls.extend(trace.urls);
                }
                continue;
            };
            // A lookup whose result was seen and named no page (Context7's
            // `resolve-library-id`) is no blind spot; one never seen is.
            if returns_urls(name) && trace.urls.is_empty() && !trace.result_seen {
                self.observable = false;
            }
            let mut read = self.record(name, &trace.input.unwrap_or_default());
            read.extend(trace.urls);
            match trace.status.as_deref() {
                Some("completed") => self.urls.extend(read),
                Some("in_progress") => {}
                // The runtime never said how the call ended.
                _ => self.observable &= read.is_empty(),
            }
        }
    }

    /// An agent whose tool inputs are not reported was run: from now on the
    /// fetches of the run are not known.
    pub fn mark_unobservable(&mut self) {
        self.observable = false;
    }

    /// The fetches to check against, `None` when they are not all known.
    pub fn fetched(&self) -> Option<BTreeSet<String>> {
        self.observable.then(|| self.urls.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::version_sources::WatchedPackage;
    use serde_json::json;

    fn watch() -> DependencySnapshot {
        DependencySnapshot {
            checked_on: "2026-10-16".into(),
            packages: ["argparse", "joi", "qs"]
                .iter()
                .map(|name| WatchedPackage {
                    manager: "JS / TS".into(),
                    manifest: "package.json".into(),
                    name: (*name).into(),
                    current: "1.0.0".into(),
                    latest: "2.0.0".into(),
                    major: true,
                    declared_only: false,
                    lockfile: None,
                })
                .collect(),
            unchecked: vec![],
            up_to_date: vec![],
        }
    }

    fn provenance(fetched: &[&str]) -> RunProvenance {
        let mut tracker = FetchTracker::default();
        for url in fetched {
            let input = format!("{{\"url\":\"{url}\",\"prompt\":\"v\"}}");
            tracker.ingest_line(&assistant_call(url, "WebFetch", &input));
            tracker.ingest_line(&user_result(url, r#""the page""#));
        }
        run_of(&tracker)
    }

    #[test]
    fn an_invented_latest_stable_with_fake_provenance_is_refused() {
        let table = "| Node | 23.0.0 [src: url: https://nodejs.org/en/about/previous-releases] (read 2026-10-16) |\n\
                     | Jest | 30.0.0 [src: deps: JS / TS/jest@2026-10-16] |\n";
        let problems = provenance(&[]).problems(table);
        assert_eq!(problems.len(), 2, "{problems:#?}");
        assert!(problems[0].contains("never fetched"), "{}", problems[0]);
        assert!(problems[0].contains("not verified"), "{}", problems[0]);
        assert!(
            problems[1].contains("not in the dependency watch"),
            "{}",
            problems[1]
        );
    }

    #[test]
    fn held_and_fetched_citations_pass() {
        let table = "joi lags [src: deps: JS / TS/joi@2026-10-16]; \
                     Node 22 [src: url: https://NodeJS.org/en/about/previous-releases/#lts] (read 2026-10-16)";
        let provenance = provenance(&["https://nodejs.org/en/about/previous-releases"]);
        assert!(provenance.problems(table).is_empty());
    }

    #[test]
    fn not_verified_and_quoted_examples_pass() {
        let text = "| Prettier | not verified: no source |\n\
                    Grammar: `[src: url: https://example.com]` and\n\
                    ```\n[src: deps: npm/ghost@2026-10-16]\n```\n";
        assert!(provenance(&[]).problems(text).is_empty());
    }

    #[test]
    fn a_run_with_no_dependency_watch_backs_no_deps_citation() {
        let mut run = provenance(&[]);
        run.deps = None;
        assert_eq!(
            run.problems("Jest [src: deps: JS / TS/jest@2026-10-16]")
                .len(),
            1
        );
    }

    #[test]
    fn url_citations_are_left_alone_when_the_fetches_are_not_observable() {
        let mut tracker = FetchTracker::default();
        tracker.mark_unobservable();
        let run = run_of(&tracker);
        assert!(run
            .problems("Node [src: url: https://nodejs.org/en/about] (read 2026-10-16)")
            .is_empty());
    }

    #[test]
    fn the_tracker_reads_only_fetch_tools_and_their_url() {
        let mut tracker = FetchTracker::default();
        let other = r#"{"url":"https://not-a-fetch.dev"}"#;
        tracker.ingest_line(&assistant_call("r", "Read", other));
        let page = r#"{"url":"http://Example.com/a/"}"#;
        tracker.ingest_line(&assistant_call("f", "mcp__fetch__fetch", page));
        tracker.ingest_line(&user_result("r", r#""ok""#));
        tracker.ingest_line(&user_result("f", r#""ok""#));
        assert_eq!(
            tracker.fetched().unwrap().into_iter().collect::<Vec<_>>(),
            vec!["example.com/a".to_string()]
        );
    }

    #[test]
    fn the_tracker_reads_the_fetches_of_an_acp_hosted_agent_from_its_traces() {
        let trace = |id: &str, name: &str, input: &str| {
            crate::agents::tool_trace::ToolTraceUpdate {
                id: id.into(),
                name: Some(name.into()),
                input: Some(input.into()),
                status: Some("completed".into()),
                urls: vec![],
                duration_ms: None,
                result_seen: false,
                error: None,
            }
            .marker()
        };
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&[
            trace(
                "a",
                "WebFetch",
                r#"{"prompt":"p","url":"https://Nodejs.org/en/"}"#,
            ),
            trace("b", "Read", r#"{"url":"https://not-a-fetch.dev"}"#),
            trace(
                "c",
                "WebFetch",
                r#"{"prompt":"cut","url":"https://x.dev/a/b"#,
            ),
            "plain stderr line".into(),
        ]);
        assert_eq!(
            tracker.fetched().unwrap().into_iter().collect::<Vec<_>>(),
            vec!["nodejs.org/en".to_string(), "x.dev/a/b".to_string()]
        );
    }

    #[test]
    fn url_citation_forms_resolve_to_one_address() {
        assert_eq!(
            url_reference("url: https://a.dev/x (read 2026-10-16)").as_deref(),
            Some("https://a.dev/x")
        );
        assert_eq!(
            url_reference("https://a.dev/x").as_deref(),
            Some("https://a.dev/x")
        );
        assert_eq!(url_reference("file: src/a.rs:1"), None);
        assert_eq!(normalize_url("HTTPS://A.dev/x/#top"), "a.dev/x");
    }

    fn cites(url: &str) -> String {
        format!("Node 22 [src: url: {url}] (read 2026-10-16)")
    }

    /// A call as its trace gives it, without an id.
    fn call(tracker: &mut FetchTracker, name: &str, input: &str) {
        let read = tracker.record(name, input);
        tracker.urls.extend(read);
    }

    fn run_of(tracker: &FetchTracker) -> RunProvenance {
        RunProvenance::of(&Some(watch()), tracker)
    }

    fn assistant_call(id: &str, name: &str, input: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}]}}}}"#
        )
    }

    fn user_result(id: &str, content: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":{content}}}]}}}}"#
        )
    }

    #[test]
    fn a_page_a_context7_result_names_is_a_page_the_run_read() {
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call(
            "t1",
            "mcp__context7__query-docs",
            r#"{"libraryId":"/vercel/next.js","query":"app router"}"#,
        ));
        tracker.ingest_line(&user_result(
            "t1",
            r#"[{"type":"text","text":"Routing\nSource: https://nextjs.org/docs/app/building-your-application/routing\nSee [x](https://react.dev/reference/react)."}]"#,
        ));
        let run = run_of(&tracker);
        assert!(run
            .problems(&cites(
                "https://nextjs.org/docs/app/building-your-application/routing"
            ))
            .is_empty());
        assert!(run
            .problems(&cites("https://react.dev/reference/react"))
            .is_empty());
        // A page the result did not name is still invented.
        assert_eq!(run.problems(&cites("https://nodejs.org/en")).len(), 1);
    }

    #[test]
    fn only_a_documentation_tool_result_is_read_for_urls() {
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call("r1", "Read", r#"{"file_path":"/a.md"}"#));
        tracker.ingest_line(&user_result("r1", r#""see https://seen-in-a-file.dev/a""#));
        assert_eq!(
            run_of(&tracker)
                .problems(&cites("https://seen-in-a-file.dev/a"))
                .len(),
            1
        );
    }

    #[test]
    fn a_browser_navigation_is_a_fetch() {
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call(
            "s1",
            "mcp__Playwright__browser_navigate",
            r#"{"url":"https://nodejs.org/en/about/previous-releases"}"#,
        ));
        tracker.ingest_line(&assistant_call(
            "d1",
            "mcp__Chrome DevTools__navigate_page",
            r#"{"type":"url","url":"https://vitest.dev/guide/"}"#,
        ));
        tracker.ingest_line(&user_result("s1", r#""ok""#));
        tracker.ingest_line(&user_result("d1", r#""ok""#));
        let run = run_of(&tracker);
        assert!(run
            .problems(&cites("https://nodejs.org/en/about/previous-releases"))
            .is_empty());
        assert!(run.problems(&cites("https://vitest.dev/guide")).is_empty());
    }

    #[test]
    fn a_curl_or_wget_command_is_a_fetch() {
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call(
            "s1",
            "Bash",
            r#"{"command":"curl -sL 'https://nodejs.org/dist/index.json' | head"}"#,
        ));
        tracker.ingest_line(&assistant_call(
            "b1",
            "Bash",
            r#"{"command":"wget -qO- https://registry.npmjs.org/jest/latest"}"#,
        ));
        // Codex reports the command as an array.
        call(
            &mut tracker,
            "command_execution",
            r#"{"command":["curl","https://endoflife.date/api/node.json"]}"#,
        );
        // A command that downloads nothing names no page it read.
        tracker.ingest_line(&assistant_call(
            "b2",
            "Bash",
            r#"{"command":"echo https://example.com/not-fetched"}"#,
        ));
        tracker.ingest_line(&user_result("s1", r#""ok""#));
        tracker.ingest_line(&user_result("b1", r#""ok""#));
        tracker.ingest_line(&user_result("b2", r#""ok""#));
        let run = run_of(&tracker);
        for url in [
            "https://nodejs.org/dist/index.json",
            "https://registry.npmjs.org/jest/latest",
            "https://endoflife.date/api/node.json",
        ] {
            assert!(run.problems(&cites(url)).is_empty(), "{url}");
        }
        assert_eq!(
            run.problems(&cites("https://example.com/not-fetched"))
                .len(),
            1
        );
    }

    #[test]
    fn a_leading_www_does_not_make_another_page() {
        assert_eq!(normalize_url("https://www.Nodejs.org/en/"), "nodejs.org/en");
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call(
            "s1",
            "WebFetch",
            r#"{"url":"https://www.typescriptlang.org/docs"}"#,
        ));
        tracker.ingest_line(&user_result("s1", r#""ok""#));
        let run = run_of(&tracker);
        assert!(run
            .problems(&cites("https://typescriptlang.org/docs"))
            .is_empty());
        assert!(run
            .problems(&cites("https://www.typescriptlang.org/docs/"))
            .is_empty());
    }

    #[test]
    fn a_sub_agent_leaves_the_url_citations_unchecked() {
        for name in ["Task", "Agent"] {
            let mut tracker = FetchTracker::default();
            tracker.ingest_line(&assistant_call(
                "s1",
                name,
                r#"{"description":"look up the LTS","prompt":"fetch it"}"#,
            ));
            assert!(
                run_of(&tracker)
                    .problems(&cites("https://nodejs.org/en"))
                    .is_empty(),
                "{name}"
            );
            // The dependency watch is still the run's own.
            assert_eq!(
                run_of(&tracker)
                    .problems("Jest [src: deps: JS / TS/jest@2026-10-16]")
                    .len(),
                1
            );
        }
    }

    #[test]
    fn an_acp_run_reads_browsers_and_commands_and_cannot_see_a_docs_result() {
        let trace = |id: &str, name: &str, input: &str| {
            crate::agents::tool_trace::ToolTraceUpdate {
                id: id.into(),
                name: Some(name.into()),
                input: Some(input.into()),
                status: Some("completed".into()),
                urls: vec![],
                duration_ms: None,
                result_seen: false,
                error: None,
            }
            .marker()
        };
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&[
            trace(
                "a",
                "mcp__playwright__browser_navigate",
                r#"{"url":"https://vitest.dev/guide"}"#,
            ),
            trace(
                "b",
                "command_execution",
                r#"{"command":"curl -s https://nodejs.org/dist/index.json"}"#,
            ),
        ]);
        let run = run_of(&tracker);
        assert!(run.problems(&cites("https://vitest.dev/guide")).is_empty());
        assert!(run
            .problems(&cites("https://nodejs.org/dist/index.json"))
            .is_empty());
        assert_eq!(run.problems(&cites("https://jestjs.io")).len(), 1);

        tracker.ingest_traces(&[trace(
            "c",
            "mcp__context7__query-docs",
            r#"{"query":"jest"}"#,
        )]);
        assert!(run_of(&tracker)
            .problems(&cites("https://jestjs.io"))
            .is_empty());
    }

    /// The traces the ACP adapter would capture for these Claude lines.
    fn claude_traces(lines: &[String]) -> Vec<String> {
        let mut reader = crate::agents::tool_trace::ClaudeTraceReader::default();
        lines
            .iter()
            .flat_map(|line| reader.read(line))
            .map(|trace| trace.marker())
            .collect()
    }

    #[test]
    fn a_context7_result_url_survives_the_acp_trace() {
        let page = "https://nextjs.org/docs/app/routing";
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[
            assistant_call(
                "t1",
                "mcp__context7__query-docs",
                r#"{"libraryId":"/vercel/next.js","query":"routing"}"#,
            ),
            user_result(
                "t1",
                &format!(r#"[{{"type":"text","text":"Source: {page}\nmore"}}]"#),
            ),
            // A result of another tool is not read for URLs.
            assistant_call("t2", "Read", r#"{"file_path":"/a.md"}"#),
            user_result("t2", r#""see https://seen-in-a-file.dev/a""#),
        ]));
        let run = run_of(&tracker);
        assert!(run.fetched.is_some(), "the result was seen");
        assert!(run.problems(&cites(page)).is_empty());
        assert_eq!(
            run.problems(&cites("https://seen-in-a-file.dev/a")).len(),
            1
        );
        assert_eq!(run.problems(&cites("https://react.dev")).len(), 1);
    }

    #[test]
    fn a_trace_keeps_the_url_of_an_input_the_excerpt_cut() {
        let long = "x".repeat(5000);
        let fetch = format!(r#"{{"url":"https://a.dev/page","prompt":"{long}"}}"#);
        let shell = format!(r#"{{"command":"echo {long} && curl -s https://b.dev/api"}}"#);
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[
            assistant_call("f1", "WebFetch", &fetch),
            assistant_call("f2", "Bash", &shell),
            user_result("f1", r#""ok""#),
            user_result("f2", r#""ok""#),
        ]));
        let run = run_of(&tracker);
        assert!(run.problems(&cites("https://a.dev/page")).is_empty());
        assert!(run.problems(&cites("https://b.dev/api")).is_empty());
        assert_eq!(run.problems(&cites("https://c.dev")).len(), 1);
    }

    #[test]
    fn a_native_acp_fetch_is_known_by_its_kind_even_retitled_to_its_url() {
        use crate::agents::tool_trace::from_acp;
        let frames = [
            json!({"toolCallId":"n1","kind":"fetch","title":"Fetch","status":"pending",
                   "rawInput":{"url":"https://www.x.dev/docs"}}),
            // The runtime retitles the call to the page it opened.
            json!({"toolCallId":"n1","title":"https://x.dev/docs","status":"completed"}),
            json!({"toolCallId":"n2","kind":"fetch","title":"https://y.dev/a?b=1",
                   "status":"completed"}),
            json!({"toolCallId":"n3","kind":"read","title":"Read","status":"completed",
                   "rawInput":{"url":"https://not-a-fetch.dev"}}),
        ];
        let captured: Vec<String> = frames
            .iter()
            .map(|frame| from_acp(frame).unwrap().marker())
            .collect();
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&captured);
        let run = run_of(&tracker);
        assert!(run.problems(&cites("https://x.dev/docs")).is_empty());
        assert!(run.problems(&cites("https://y.dev/a?b=1")).is_empty());
        assert_eq!(run.problems(&cites("https://not-a-fetch.dev")).len(), 1);
    }

    #[test]
    fn a_codex_context7_result_url_survives_the_trace() {
        let item = json!({"id":"c1","type":"mcp_tool_call","server":"context7",
            "tool":"query-docs","arguments":{"query":"jest"},"status":"completed",
            "result":{"content":[{"type":"text","text":"Docs: https://jestjs.io/docs/api\nend"}]}});
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&[crate::agents::tool_trace::from_codex(&item)
            .unwrap()
            .marker()]);
        let run = run_of(&tracker);
        assert!(run.fetched.is_some());
        assert!(run
            .problems(&cites("https://jestjs.io/docs/api"))
            .is_empty());
        assert_eq!(run.problems(&cites("https://jestjs.io/blog")).len(), 1);
    }

    #[test]
    fn a_resolved_library_id_names_no_page_and_is_no_blind_spot() {
        let page = "https://jestjs.io/docs/getting-started";
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[
            assistant_call(
                "r1",
                "mcp__context7__resolve-library-id",
                r#"{"libraryName":"jest","query":"latest"}"#,
            ),
            user_result(
                "r1",
                r#"[{"type":"text","text":"- Title: Jest\n- Context7-compatible library ID: /facebook/jest\n- Code Snippets: 120\n- Benchmark Score: 91"}]"#,
            ),
            assistant_call(
                "q1",
                "mcp__context7__query-docs",
                r#"{"libraryId":"/facebook/jest","query":"latest"}"#,
            ),
            user_result(
                "q1",
                &format!(r#"[{{"type":"text","text":"Source: {page}"}}]"#),
            ),
        ]));
        let run = run_of(&tracker);
        assert!(run.fetched.is_some(), "the resolve result was seen");
        assert!(run.problems(&cites(page)).is_empty());
        assert_eq!(run.problems(&cites("https://jestjs.io/blog")).len(), 1);

        // A resolve alone: still checked, the invented page is refused.
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[
            assistant_call(
                "r1",
                "mcp__context7__resolve-library-id",
                r#"{"libraryName":"jest"}"#,
            ),
            user_result(
                "r1",
                r#""- Context7-compatible library ID: /facebook/jest""#,
            ),
        ]));
        assert_eq!(
            run_of(&tracker)
                .problems(&cites("https://jestjs.io/blog"))
                .len(),
            1
        );
    }

    #[test]
    fn a_documentation_call_whose_result_never_arrived_leaves_the_citations_unchecked() {
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[assistant_call(
            "q1",
            "mcp__context7__query-docs",
            r#"{"query":"jest"}"#,
        )]));
        assert!(run_of(&tracker).fetched.is_none());
    }

    #[test]
    fn a_native_acp_resolve_with_a_seen_result_is_no_blind_spot() {
        use crate::agents::tool_trace::from_acp;
        let frame = json!({"toolCallId":"n1","title":"mcp__context7__resolve-library-id",
            "status":"completed","rawOutput":{"id":"/facebook/jest","snippets":120}});
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&[from_acp(&frame).unwrap().marker()]);
        assert!(run_of(&tracker).fetched.is_some());
        let unseen = json!({"toolCallId":"n2","title":"mcp__context7__resolve-library-id",
            "status":"in_progress"});
        tracker.ingest_traces(&[from_acp(&unseen).unwrap().marker()]);
        assert!(run_of(&tracker).fetched.is_none());
    }

    #[test]
    fn a_url_keeps_no_userinfo_and_no_signature() {
        assert_eq!(
            normalize_url("https://deploy:hunter2@Files.example.com/a.json"),
            "files.example.com/a.json"
        );
        assert_eq!(
            normalize_url("https://u@x.dev?z=1"),
            "x.dev?z=1",
            "a query with no path"
        );
        let signed = "https://bucket.s3.amazonaws.com/a.json?X-Amz-Algorithm=AWS4-HMAC-SHA256\
            &X-Amz-Credential=AKIAFAKE%2F20261018&X-Amz-Signature=deadbeef01&version=3";
        let n = normalize_url(signed);
        assert!(!n.contains("deadbeef01") && !n.contains("AKIAFAKE"), "{n}");
        assert!(n.contains("version=3"), "{n}");
        for (url, secret) in [
            (
                "https://a.blob.core.windows.net/c/f?sv=1&sig=s3cr3tsig",
                "s3cr3tsig",
            ),
            ("https://a.dev/f?access_token=tok123abc", "tok123abc"),
            ("https://a.dev/f?api-key=key123abc&page=2", "key123abc"),
        ] {
            assert!(!normalize_url(url).contains(secret), "{url}");
        }
        // Two spellings of one signed page still compare equal.
        assert_eq!(
            normalize_url("https://a.dev/f?sig=one&v=1"),
            normalize_url("https://www.a.dev/f?sig=two&v=1")
        );
    }

    #[test]
    fn the_stored_trace_urls_hold_no_secret() {
        let mut tracker = FetchTracker::default();
        let lines = claude_traces(&[
            assistant_call(
                "f1",
                "WebFetch",
                r#"{"url":"https://ci:hunter2@dl.example.com/a?sig=abc123secret&v=2","prompt":"x"}"#,
            ),
            user_result("f1", r#""ok""#),
            assistant_call("t1", "mcp__context7__query-docs", r#"{"query":"q"}"#),
            user_result(
                "t1",
                r#""Docs https://docs.example.com/x?X-Amz-Signature=feedface99&p=1""#,
            ),
        ]);
        // The URL list the trace records (the input excerpt is redacted by its
        // own, older rules).
        let stored: String = crate::agents::tool_trace::collect(&lines)
            .iter()
            .flat_map(|trace| trace.urls.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!stored.is_empty());
        for secret in ["hunter2", "abc123secret", "feedface99"] {
            assert!(!stored.contains(secret), "{secret} in {stored}");
        }
        tracker.ingest_traces(&lines);
        let run = run_of(&tracker);
        // The citation, written with or without the secret, matches the page.
        assert!(run
            .problems(&cites("https://dl.example.com/a?sig=other&v=2"))
            .is_empty());
        assert!(run
            .problems(&cites("https://docs.example.com/x?X-Amz-Signature=zz&p=1"))
            .is_empty());
    }

    #[test]
    fn a_large_documentation_result_still_backs_a_late_citation() {
        let text: String = (0..200)
            .map(|i| format!("Page https://docs.example.com/p/{i}\n"))
            .collect();
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&claude_traces(&[
            assistant_call("q1", "mcp__context7__query-docs", r#"{"query":"all"}"#),
            user_result("q1", &json!([{"type":"text","text":text}]).to_string()),
        ]));
        let run = run_of(&tracker);
        assert!(run
            .problems(&cites("https://docs.example.com/p/199"))
            .is_empty());
        assert_eq!(
            run.problems(&cites("https://docs.example.com/p/200")).len(),
            1
        );
    }

    /// The URLs a `command_execution` of Codex records as read.
    fn read_by_command(command: serde_json::Value) -> RunProvenance {
        let item = json!({"id": "c", "type": "command_execution", "command": command,
            "status": "completed", "exit_code": 0});
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&[crate::agents::tool_trace::from_codex(&item)
            .unwrap()
            .marker()]);
        run_of(&tracker)
    }

    #[test]
    fn a_printed_or_quoted_curl_is_text_not_a_fetch() {
        let url = "https://never-read.invalid/latest-stable";
        for command in [
            format!("printf '%s\\n' 'Documentation example: curl {url}'"),
            format!("echo curl {url}"),
            format!("echo \"wget {url}\""),
            format!("cat notes.md # curl {url}"),
            format!("grep -n curl {url}"),
            format!("git clone {url}"),
            format!("curl -d {url} https://api.example.com/post"),
        ] {
            let run = read_by_command(json!(command));
            assert_eq!(run.problems(&cites(url)).len(), 1, "{command}");
        }
    }

    #[test]
    fn a_real_curl_or_wget_invocation_is_a_fetch() {
        let page = "https://download.example.com/releases";
        for command in [
            json!(format!("curl -sL {page}")),
            json!(format!("curl --url={page} -o out.html")),
            json!(format!("cd /tmp && wget -q '{page}' && ls")),
            json!(format!("sudo -E env A=1 curl {page} | head")),
            json!(format!("FOO=1 /usr/bin/curl -H 'X: y' \"{page}\"")),
            json!(format!("cat urls | xargs curl {page}")),
            json!(["/bin/zsh", "-lc", format!("cd repo && curl -s {page}")]),
            json!(["curl", "-s", page]),
            json!(format!("bash -c \"echo hi; wget {page}\"")),
        ] {
            let run = read_by_command(command.clone());
            assert!(run.problems(&cites(page)).is_empty(), "{command}");
        }
    }

    #[test]
    fn a_cut_command_excerpt_keeps_the_download_it_still_holds() {
        let mut tracker = FetchTracker::default();
        call(
            &mut tracker,
            "Bash",
            r#"{"command":"cd /repo && curl -sL https://files.example.com/a.json -o a.json && echo this is cut off befo"#,
        );
        let run = run_of(&tracker);
        assert!(run
            .problems(&cites("https://files.example.com/a.json"))
            .is_empty());
        let mut printed = FetchTracker::default();
        call(
            &mut printed,
            "Bash",
            r#"{"command":"echo 'curl https://never.example.com/x' && sleep 1 and the rest is cut"#,
        );
        assert_eq!(
            run_of(&printed)
                .problems(&cites("https://never.example.com/x"))
                .len(),
            1
        );
    }

    /// The provenance of a shell `command` on both routes: Codex through the
    /// ACP trace, Claude through the direct stream.
    fn read_by_command_on_both_routes(
        label: &str,
        command: &str,
    ) -> [(&'static str, RunProvenance); 2] {
        let acp = read_by_command(json!(command));
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call(
            label,
            "Bash",
            &json!({ "command": command }).to_string(),
        ));
        tracker.ingest_line(&user_result(label, r#""fixture command completed""#));
        [("Codex/ACP", acp), ("Claude/direct", run_of(&tracker))]
    }

    #[test]
    fn only_a_destination_argument_of_a_fully_understood_download_counts() {
        let page = "https://download.example.test/current";
        let noise = "https://never-read.invalid/only-text";
        // (label, command, the page is credited, the noise URL is credited)
        let cases = [
            ("plain curl", format!("curl -fsSL '{page}'"), true, false),
            ("wget", format!("wget -qO- '{page}'"), true, false),
            (
                "absolute curl",
                format!("/usr/bin/curl -s '{page}'"),
                true,
                false,
            ),
            (
                "env wrapper",
                format!("env LANG=C curl -s '{page}'"),
                true,
                false,
            ),
            (
                "sudo wrapper",
                format!("sudo -n curl -s '{page}'"),
                true,
                false,
            ),
            (
                "assignment prefix",
                format!("LANG=C curl -s '{page}'"),
                true,
                false,
            ),
            ("url flag", format!("curl --url '{page}'"), true, false),
            ("pipeline", format!("curl -s '{page}' | cat"), true, false),
            (
                "printed example",
                format!("printf '%s\\n' 'Documentation example: curl {noise}'"),
                false,
                false,
            ),
            (
                "comment only",
                format!("# curl {noise}\nprintf ok"),
                false,
                false,
            ),
            (
                "other command",
                format!("curl -s '{page}'; printf '%s\\n' '{noise}'"),
                true,
                false,
            ),
            (
                "trailing comment",
                format!("curl -s '{page}' # {noise}"),
                true,
                false,
            ),
            (
                "header argument",
                format!("curl -H 'X-Documentation: {noise}' '{page}'"),
                true,
                false,
            ),
            (
                "request data",
                format!("curl --data 'source={noise}' '{page}'"),
                true,
                false,
            ),
            (
                "referer argument",
                format!("curl --referer '{noise}' '{page}'"),
                true,
                false,
            ),
            (
                "wget referer",
                format!("wget --referer='{noise}' '{page}'"),
                true,
                false,
            ),
            (
                "output filename",
                format!("curl --output '{noise}' '{page}'"),
                true,
                false,
            ),
            (
                "variable mentions curl",
                format!("EXAMPLE=curl printf '%s\\n' '{noise}'"),
                false,
                false,
            ),
            (
                "command inside comment",
                format!("printf ok # ; curl '{noise}'"),
                false,
                false,
            ),
            (
                "heredoc example",
                format!("cat <<'DOC'\ncurl '{noise}'\nDOC"),
                false,
                false,
            ),
            (
                "proxy option",
                format!("curl --proxy '{noise}' '{page}'"),
                true,
                false,
            ),
            (
                "wget output filename",
                format!("wget -O '{noise}' '{page}'"),
                true,
                false,
            ),
        ];
        let mut mismatches = Vec::new();
        for (label, command, page_credited, noise_credited) in &cases {
            for (route, run) in read_by_command_on_both_routes(label, command) {
                for (url, expected) in [(page, page_credited), (noise, noise_credited)] {
                    let accepted = run.problems(&cites(url)).is_empty();
                    if accepted != *expected {
                        mismatches.push(format!(
                            "{label}/{route}: accepted={accepted}, expected={expected}, url={url}"
                        ));
                    }
                }
            }
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn a_command_that_is_not_fully_understood_credits_nothing() {
        let page = "https://download.example.test/current";
        let noise = "https://never-read.invalid/only-text";
        for command in [
            // An option this reader does not know may take a URL as its value.
            format!("curl --some-future-option '{noise}' '{page}'"),
            format!("curl -Y '{noise}' --not-an-option '{page}'"),
            format!("wget --proxy '{noise}' '{page}'"),
            // A short option it does not know, inside a cluster.
            format!("curl -sJ@ '{page}'"),
            // A quote left open: the end of the command is not known.
            format!("curl -s '{page}' 'unterminated"),
            // A heredoc feeding the download itself.
            format!("curl -s '{page}' <<EOF\nbody\nEOF"),
            // A lookup, not a run.
            format!("command -v curl {page}"),
        ] {
            for (route, run) in read_by_command_on_both_routes("opaque", &command) {
                for url in [page, noise] {
                    assert_eq!(
                        run.problems(&cites(url)).len(),
                        1,
                        "{route}: {command} must credit {url} nothing"
                    );
                }
            }
        }
    }

    #[test]
    fn a_display_and_exit_mode_transfers_nothing() {
        let page = "https://download.example.test/current";
        for command in [
            format!("curl --version '{page}'"),
            format!("curl -V '{page}'"),
            format!("curl -sV '{page}'"),
            format!("curl '{page}' --version"),
            format!("curl --help '{page}'"),
            format!("curl -h '{page}'"),
            format!("curl --manual '{page}'"),
            format!("curl -M '{page}'"),
            format!("wget --version '{page}'"),
            format!("wget -V '{page}'"),
            format!("wget --help '{page}'"),
            format!("wget -h '{page}'"),
            format!("sudo curl --version '{page}'"),
        ] {
            for (route, run) in read_by_command_on_both_routes("display", &command) {
                assert_eq!(
                    run.problems(&cites(page)).len(),
                    1,
                    "{route}: {command} must credit {page} nothing"
                );
            }
        }
        // After `--`, a word that looks like the option is a positional.
        let after_separator = format!("curl -s -- '{page}'");
        for (route, run) in read_by_command_on_both_routes("separator", &after_separator) {
            assert!(run.problems(&cites(page)).is_empty(), "{route}");
        }
    }

    #[test]
    fn a_wrapper_option_value_is_not_the_command() {
        let page = "https://download.example.test/current";
        for command in [
            // `-I` takes `curl` as its replacement token: `printf` is the command.
            format!("printf x | xargs -I curl printf '%s\\n' '{page}'"),
            format!("printf x | xargs -Icurl printf '%s\\n' '{page}'"),
            format!("printf x | xargs --arg-file curl printf '%s\\n' '{page}'"),
            format!("sudo -u curl printf '%s\\n' '{page}'"),
            format!("nice -n curl printf '%s\\n' '{page}'"),
            format!("env -u curl printf '%s\\n' '{page}'"),
            format!("timeout -s curl 5 printf '%s\\n' '{page}'"),
            format!("stdbuf -o curl printf '%s\\n' '{page}'"),
            // A wrapper option this reader does not know, or a mode that runs nothing.
            format!("sudo --version curl '{page}'"),
            format!("sudo -V curl '{page}'"),
            format!("sudo --some-future-option curl '{page}'"),
            format!("env -S 'curl {page}'"),
            format!("env --version curl '{page}'"),
            format!("nohup --help curl '{page}'"),
            format!("timeout --help curl '{page}'"),
            format!("xargs --show-limits curl '{page}'"),
            format!("xargs -Y curl '{page}'"),
            format!("nice -z curl '{page}'"),
        ] {
            for (route, run) in read_by_command_on_both_routes("wrapper", &command) {
                assert_eq!(
                    run.problems(&cites(page)).len(),
                    1,
                    "{route}: {command} must credit {page} nothing"
                );
            }
        }
    }

    #[test]
    fn a_wrapper_with_known_options_still_runs_the_download() {
        let page = "https://download.example.test/current";
        for command in [
            format!("xargs -n1 curl -s '{page}'"),
            format!("printf x | xargs -I{{}} curl -s '{page}'"),
            format!("printf x | xargs -I @ -P 2 curl -s '{page}'"),
            format!("xargs -i curl -s '{page}'"),
            format!("sudo -n -u root curl -s '{page}'"),
            format!("sudo -E -- curl -s '{page}'"),
            format!("env -i -u HOME LANG=C curl -s '{page}'"),
            format!("nohup curl -s '{page}'"),
            format!("nice curl -s '{page}'"),
            format!("nice -n 10 curl -s '{page}'"),
            format!("nice -10 curl -s '{page}'"),
            format!("timeout 30 curl -s '{page}'"),
            format!("timeout -k 5 --signal=TERM 30 curl -s '{page}'"),
            format!("stdbuf -oL curl -s '{page}'"),
            format!("time -p wget -q '{page}'"),
            format!("command -p curl -s '{page}'"),
            format!("exec -a name curl -s '{page}'"),
        ] {
            for (route, run) in read_by_command_on_both_routes("known", &command) {
                assert!(run.problems(&cites(page)).is_empty(), "{route}: {command}");
            }
        }
    }

    #[test]
    fn a_heredoc_or_a_comment_hides_text_but_not_the_commands_around_it() {
        let page = "https://download.example.test/current";
        let noise = "https://never-read.invalid/only-text";
        let script = format!(
            "cat <<-EOF\n\tcurl '{noise}'\n\tEOF\ncurl -s '{page}' # curl {noise}\necho ok"
        );
        for (route, run) in read_by_command_on_both_routes("mixed", &script) {
            assert!(run.problems(&cites(page)).is_empty(), "{route}");
            assert_eq!(run.problems(&cites(noise)).len(), 1, "{route}");
        }
    }

    #[test]
    fn a_redirection_target_and_a_wget_cluster_are_read_as_such() {
        let page = "https://download.example.test/current";
        let noise = "https://never-read.invalid/only-text";
        for command in [
            format!("curl -s '{page}' > '{noise}'"),
            format!("curl -s '{page}' 2>'{noise}'"),
            format!("wget -nv -q -P /tmp '{page}'"),
            format!("wget -nv '{page}' >/dev/null"),
        ] {
            let run = read_by_command(json!(command));
            assert!(run.problems(&cites(page)).is_empty(), "{command}");
            assert_eq!(run.problems(&cites(noise)).len(), 1, "{command}");
        }
    }

    #[test]
    fn an_encoded_credential_name_is_masked_in_the_persisted_trace() {
        for (key, secret) in [
            ("%73ig", "fixture-encoded-sig"),
            ("access%5Ftoken", "fixture-encoded-token"),
            ("X-Amz-%53ignature", "fixture-encoded-signature"),
            ("api%2Dkey", "fixture-encoded-key"),
            ("%2573ig", "fixture-double-encoded"),
            ("sig%3Dfixture-encoded-eq", "fixture-encoded-eq"),
            ("API%5fKEY", "fixture-upper-key"),
        ] {
            let url = if key.contains("%3D") {
                format!("https://docs.example.com/release?{key}&page=2")
            } else {
                format!("https://docs.example.com/release?{key}={secret}&page=2")
            };
            let lines = claude_traces(&[
                assistant_call("q", "mcp__context7__query-docs", r#"{"query":"x"}"#),
                user_result("q", &json!(url).to_string()),
            ]);
            let stored: Vec<String> = crate::agents::tool_trace::collect(&lines)
                .iter()
                .flat_map(|trace| trace.urls.clone())
                .collect();
            let stored = stored.join("\n");
            assert!(!stored.contains(secret), "{key}: {stored}");
            assert!(stored.contains("page=2"), "{key}: a plain param is kept");
            assert!(stored.contains("=***"), "{key}: {stored}");
        }
        assert_eq!(
            normalize_url("https://a.dev/f?note=a%26b&x%3D1=2"),
            "a.dev/f?note=a%26b&x%3D1=2",
            "a plain parameter is kept as written"
        );
    }

    #[test]
    fn one_canonical_form_on_the_stored_and_the_cited_side() {
        let source = "https://user:fixture-password@docs.example.test/v3?X-Amz-Credential=fixture-credential\
            &X-Amz-Signature=fixture-signature&access_token=fixture-token&page=2";
        let lines = claude_traces(&[
            assistant_call("q", "mcp__context7__query-docs", r#"{"query":"x"}"#),
            user_result("q", &json!(source).to_string()),
        ]);
        let stored = lines.join("\n");
        for secret in [
            "fixture-password",
            "fixture-credential",
            "fixture-signature",
            "fixture-token",
        ] {
            assert!(!stored.contains(secret), "{stored}");
        }
        let mut tracker = FetchTracker::default();
        tracker.ingest_traces(&lines);
        let run = run_of(&tracker);
        let fetched = run.fetched.clone().unwrap();
        assert_eq!(
            fetched.into_iter().collect::<Vec<_>>(),
            vec![normalize_url(source)],
            "the stored form is the cited form, secrets masked and `page` kept"
        );
        assert!(run.problems(&cites(source)).is_empty());
        assert!(run
            .problems(&cites(&source.replace("fixture-signature", "renewed")))
            .is_empty());
        assert_eq!(
            run.problems(&cites(&source.replace("page=2", "page=3")))
                .len(),
            1
        );
        // Normalizing a stored form changes nothing.
        let once = normalize_url(source);
        assert_eq!(normalize_url(&once), once);
    }

    fn failed_result(id: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","is_error":true,"content":"404 https://a.dev/x"}}]}}}}"#
        )
    }

    #[test]
    fn a_failed_fetch_backs_nothing() {
        let input = r#"{"url":"https://a.dev/x"}"#;
        let mut tracker = FetchTracker::default();
        tracker.ingest_line(&assistant_call("1", "WebFetch", input));
        tracker.ingest_line(&failed_result("1"));
        assert_eq!(
            run_of(&tracker).problems(&cites("https://a.dev/x")).len(),
            1
        );
        // Tried again, it answers; a later failure takes nothing back.
        tracker.ingest_line(&assistant_call("2", "WebFetch", input));
        tracker.ingest_line(&user_result("2", "\"the page\""));
        tracker.ingest_line(&assistant_call("3", "WebFetch", input));
        tracker.ingest_line(&failed_result("3"));
        assert!(run_of(&tracker)
            .problems(&cites("https://a.dev/x"))
            .is_empty());
    }

    #[test]
    fn a_failed_trace_of_an_acp_agent_backs_nothing() {
        let trace = |status: &str| {
            crate::agents::tool_trace::ToolTraceUpdate {
                id: "a".into(),
                name: Some("WebFetch".into()),
                input: Some(r#"{"url":"https://a.dev/x"}"#.into()),
                status: Some(status.into()),
                urls: vec!["a.dev/x".into()],
                duration_ms: None,
                result_seen: true,
                error: None,
            }
            .marker()
        };
        for (status, problems) in [
            ("in_progress", 1),
            ("failed", 1),
            ("cancelled", 1),
            ("completed", 0),
            ("unknown", 0),
        ] {
            let mut tracker = FetchTracker::default();
            tracker.ingest_traces(&[trace("in_progress"), trace(status)]);
            let found = run_of(&tracker).problems(&cites("https://a.dev/x"));
            assert_eq!(found.len(), problems, "{status}");
        }
    }

    #[test]
    fn a_resumed_run_keeps_the_pages_and_watches_of_the_one_it_continues() {
        let mut first = FetchTracker::default();
        first.injected(&Some(watch()));
        first.ingest_line(&assistant_call(
            "1",
            "WebFetch",
            r#"{"url":"https://a.dev/x"}"#,
        ));
        first.ingest_line(&user_result("1", r#""the page""#));
        let saved = first.saved();
        let mut resumed = FetchTracker::resumed(Some(&saved));
        // The watch was refreshed between the two runs.
        let today = Some(DependencySnapshot {
            checked_on: "2026-11-01".into(),
            packages: vec![],
            ..watch()
        });
        resumed.injected(&today);
        let run = RunProvenance::of(&today, &resumed);
        assert!(run.problems(&cites("https://a.dev/x")).is_empty());
        assert_eq!(run.problems(&cites("https://a.dev/other")).len(), 1);
        assert!(run
            .problems("[src: deps: JS / TS/joi@2026-10-16]")
            .is_empty());
        assert_eq!(
            run.problems("[src: deps: JS / TS/jest@2026-10-16]").len(),
            1
        );
        // A run that kept nothing leaves what it read unknown.
        assert!(FetchTracker::resumed(None).fetched().is_none());
    }

    #[test]
    fn an_api_address_without_its_scheme_is_held_to_what_was_read() {
        let run = provenance(&["https://registry.npmjs.org/joi"]);
        assert!(run
            .problems("[src: api: registry.npmjs.org/joi]")
            .is_empty());
        assert_eq!(run.problems("[src: api: registry.npmjs.org/jest]").len(), 1);
        // Not an address: left to the other checks.
        for raw in [
            "api: GitHub releases endpoint",
            "api: client.get",
            "api: v1.2/items",
        ] {
            assert!(run.problems(&format!("[src: {raw}]")).is_empty(), "{raw}");
        }
    }

    #[test]
    fn a_call_through_the_api_broker_backs_its_endpoint_on_its_service() {
        let call = |input: &str| {
            let services = [("mcp-github", "https://api.github.com")];
            let mut tracker = FetchTracker::default()
                .with_services(services.map(|(k, v)| (k.into(), v.into())).into());
            tracker.ingest_line(&assistant_call("1", "mcp__kronn-internal__api_call", input));
            tracker.ingest_line(&user_result("1", r#""ok""#));
            run_of(&tracker)
        };
        let run = call(
            r#"{"api_plugin_slug":"mcp-github","api_config_id":"c","endpoint_path":"/repos/{owner}/b?page=2",
                "path_params":{"owner":"a"},"query":{"per_page":5}}"#,
        );
        for (marker, problems) in [
            ("url: https://api.github.com/repos/a/b?per_page=5&page=2", 0),
            ("api: api.github.com/repos/a/b?page=2&per_page=5", 0),
            ("url: https://api.github.com/repos/a/b", 1),
            ("url: https://api.github.com/repos/a/c?page=2&per_page=5", 1),
            (
                "url: https://github.example.org/repos/a/b?page=2&per_page=5",
                1,
            ),
            (
                "url: https://api.github.com/mirror/repos/a/b?page=2&per_page=5",
                1,
            ),
        ] {
            let found = run.problems(&format!("[src: {marker}]"));
            assert_eq!(found.len(), problems, "{marker}");
        }
        for input in [
            r#"{"quick_api_id":"q"}"#,
            r#"{"api_plugin_slug":"mcp-atlassian","endpoint_path":"/rest/api/3/myself"}"#,
            r#"{"api_plugin_slug":"mcp-github","endpoint_path":"/repos/{owner}/b"}"#,
        ] {
            assert_eq!(call(input).fetched, Some(BTreeSet::new()), "{input}");
        }
    }

    #[test]
    fn a_call_without_its_answer_backs_nothing_even_after_a_resume() {
        let cited = cites("https://a.dev/x");
        let mut first = FetchTracker::default();
        first.ingest_line(&assistant_call(
            "1",
            "WebFetch",
            r#"{"url":"https://a.dev/x"}"#,
        ));
        let mut other = FetchTracker::default();
        other.absorb(&first);
        for tracker in [&first, &FetchTracker::resumed(Some(&first.saved())), &other] {
            assert_eq!(run_of(tracker).problems(&cited).len(), 1);
        }
    }

    #[test]
    fn a_quoted_example_is_not_rewritten() {
        let run = provenance(&[]);
        let text = "é `[src: url: https://a.dev/x]`\n```\n[src: url: https://a.dev/x]\n```\n\
                    9 [src: url: https://a.dev/x] fin";
        assert_eq!(
            run.without_unbacked(text),
            Some(text.replace("9 [src: url: https://a.dev/x]", "9 not verified: no source"))
        );
    }

    #[test]
    fn a_marker_the_run_cannot_back_is_replaced_in_place() {
        let run = provenance(&["https://a.dev/x"]);
        assert_eq!(
            run.without_unbacked(
                "é [src: url: https://a.dev/x], 9 [src: url: https://b.dev/[1]] fin"
            )
            .as_deref(),
            Some("é [src: url: https://a.dev/x], 9 not verified: no source fin")
        );
        assert_eq!(run.without_unbacked("[src: url: https://a.dev/x]"), None);
    }

    #[test]
    fn a_download_that_may_not_have_run_or_was_not_read_backs_nothing() {
        for script in [
            "test -f x || curl https://a.dev/x",
            "f() {\n  curl https://a.dev/x\n}",
            "if false; then\n  curl https://a.dev/x\nfi",
            "for i in 1; do echo $i\n curl https://a.dev/x\ndone",
            "exit 0\ncurl https://a.dev/x",
            "curl -I https://a.dev/x",
            "curl -sI https://a.dev/x",
            "curl --head https://a.dev/x",
            "curl -s -o /dev/null https://a.dev/x",
            "curl -so/dev/null https://a.dev/x",
            "curl --output=/dev/null https://a.dev/x",
            "curl https://a.dev/x > /dev/null",
            "wget --spider https://a.dev/x",
            "wget -qO /dev/null https://a.dev/x",
            "bash -n -c 'curl https://a.dev/x'",
            "bash -o noexec -c 'curl https://a.dev/x'",
            "sh -c 'exit 0' -c 'curl https://a.dev/x'",
            "sh -c 'false && curl https://a.dev/x'; true",
            "sh -c 'false && curl https://a.dev/x' | cat",
            "false && curl https://a.dev/x; true",
            "false && curl https://a.dev/x || true",
            "false && (curl https://a.dev/x; true); true",
            "(false && curl https://a.dev/x; true)",
            "true || (curl https://a.dev/x)",
            "true ||\ncurl https://a.dev/x",
            "test -f x && exit 0; curl https://a.dev/x",
            "curl https://a.dev/x &>/dev/null",
        ] {
            assert_eq!(command_urls(script, 0), Vec::<String>::new(), "{script}");
        }
        for script in [
            "curl https://a.dev/x || true",
            "wget https://a.dev/x > /dev/null",
            "test -f x || true; curl https://a.dev/x",
            "if true; then echo; fi\ncurl https://a.dev/x",
            "curl -s https://a.dev/x 2>/dev/null | head",
            "curl -s https://a.dev/x -o page.html && cat page.html",
            "test -f x && curl https://a.dev/x",
            "cd docs && curl https://a.dev/x 2>&1 | head; echo done",
            "cd docs || exit 1; curl https://a.dev/x",
            "x || (y); curl https://a.dev/x",
            "bash -euo pipefail -c 'cd docs && curl https://a.dev/x'",
        ] {
            assert_eq!(command_urls(script, 0), vec!["a.dev/x"], "{script}");
        }
    }
}
