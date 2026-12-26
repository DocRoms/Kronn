//! KT-2244 — a target's build outputs name the target they live in.
//!
//! A build script writes absolute paths of its `OUT_DIR` into what it generates
//! (`include_bytes!("<OUT_DIR>/dist/x")` in utoipa-swagger-ui's `embed.rs`) and
//! into its `output` (`cargo:rustc-link-search=native=<OUT_DIR>`); rustc's
//! dep-info lists them too. A target built in one directory and moved or cloned
//! to another (a seed's build directory to its kept `target/`, the kept target
//! into the next build directory, the owner's target into a seed, a seed into a
//! lane) keeps naming the first: once that directory is gone, the next compile
//! of a unit that includes such a file fails, and nothing in its fingerprint
//! says it is stale.
//!
//! [`relocate`] makes the outputs of a `debug/` at rest name the target it is
//! about to live in, wherever they name `<X>/debug/build/<unit>/…` with `<unit>`
//! a unit of this very `debug/` and `<X>` any other directory: the owner's
//! target, a seed's, a build directory that is gone or linked back by hand. It
//! reads only what Cargo or rustc reads again:
//!
//! * the dep-info (`*.d` of `debug/`, `deps/`, `examples/` and of the build
//!   script units), whose `<X>/debug/<entry>` paths are relocated too;
//! * each build script's `output` (its `root-output` stays: Cargo relocates
//!   `output` from it by itself);
//! * the `OUT_DIR` files a dep-info names (`embed.rs`, the included assets).
//!
//! The rest of an `OUT_DIR` (a C build's `.s`, `.i`, `.o`, hundreds of MB that
//! nothing reads) is never opened, nor is anything but a regular file (a link,
//! a FIFO or a socket at a file's name is skipped). A rewritten file keeps its
//! permissions (never a setuid, setgid or sticky bit) and times (Cargo compares
//! times, never contents), and replaces the file only while its name is still
//! the file that was read. A unit whose file cannot be rewritten, or names a
//! unit directory of another target that is not in this `debug/`, loses its
//! fingerprint: Cargo runs its build script again, at the new path. Whether
//! such a directory exists is never looked up on the host: a path read from a
//! lane is its worker's, and an `lstat` of it would tell the worker what the
//! host holds behind its sandbox, or hang on a network mount.
//!
//! Rooted: every operation goes through directory fds (`core::rooted_fd`), from
//! the `debug/` down. Each directory is opened with `O_NOFOLLOW | O_DIRECTORY`
//! and only when it is on the `debug/`'s own file system (no mount point is
//! crossed), a file is opened `O_NOFOLLOW`, a rewritten file is created in the
//! `debug/`'s staging directory and moved in by `renameat`, and a fingerprint
//! is removed by an `unlinkat` walk that never follows a link nor crosses a
//! mount point. A link is never read, written or removed through: the walk
//! leaves it as it is (a `split-debuginfo=packed` lane holds `.dSYM` links), and
//! a fingerprint reached through one is not removed nor counted. A process that
//! swaps a directory for a link meanwhile changes nothing outside the `debug/`.
//! The staging directory is made by each pass, never adopted: one already
//! there when it is needed fails the pass.
//!
//! Bounded ([`Limits`], spent through one [`Budget`] that the passes of one
//! check share): a pass that runs past its time, the entries it may list, open
//! or remove, the bytes it may read or write, or the bytes of the `OUT_DIR`
//! paths it keeps to read next, stops and fails, as one stopped from outside
//! (a cancel, a give-up) does; the clock is read at every step of a walk. A
//! named path deeper than [`rooted_fd::MAX_DEPTH`](crate::core::rooted_fd::MAX_DEPTH)
//! fails it too, and so does a file that changes while it is read. A tree is
//! removed in batches, each charged, the rest left past the bound. A file too
//! large, too dense in paths or too large once rewritten is never rewritten
//! (its unit rebuilds; a dep-info outside a unit fails the pass). It never
//! reads a file to its end past [`MAX_SCANNED_BYTES`], nor keeps an unbounded
//! set. A pass that fails part-way keeps what it did, and reports it
//! ([`relocate_with`]).
//!
//! Only Unix Cargo paths are matched. The Windows run-folder handles do
//! not enable seed relocation: this pass still finds and changes nothing.

// Off unix the walk is a stub: the matcher and its helpers are unused there.
#![cfg_attr(not(unix), allow(dead_code, unused_imports, unused_variables))]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::rooted_fd::Dir;
use crate::core::task_worker_seed_portable::{find, forms};

const BUILD_DIR: &str = "build";
const FINGERPRINT_DIR: &str = ".fingerprint";
const INCREMENTAL_DIR: &str = "incremental";
/// Layout v2 (Cargo 1.100): `build/<pkg>/<hash>/{fingerprint,out,run}`.
const UNIT_FINGERPRINT: &str = "fingerprint";
/// Layout v1: a build script's `OUT_DIR`, `build/<pkg>-<hash>/out`.
const UNIT_OUT: &str = "out";
const OUTPUT_FILE: &str = "output";
/// What a seed holds, and what follows a target path in its outputs.
const PROFILE: &[u8] = b"/debug/";
const BUILD: &[u8] = b"build";
/// Where rewritten files are written before they replace the originals: one
/// directory of the `debug/`, removed by every relocation (a crash's included).
pub const STAGING_DIR: &str = ".kronn-relocating";
/// The longest path looked back for, and the longest unit name looked ahead.
const MAX_PATH: usize = 4096;
const MAX_NAME: usize = 512;
/// A file up to this size is rewritten in memory, and none grows past it; a
/// larger one is scanned in chunks and, when it names another target, its
/// unit rebuilds.
#[cfg(not(test))]
const MAX_REWRITTEN_BYTES: u64 = 32 * 1024 * 1024;
#[cfg(not(test))]
const CHUNK: usize = 1024 * 1024;
/// How far a large file is scanned: past it, it cannot vouch for its unit.
#[cfg(not(test))]
pub const MAX_SCANNED_BYTES: u64 = 512 * 1024 * 1024;
/// Small in tests, so a file spans several chunks.
#[cfg(test)]
const MAX_REWRITTEN_BYTES: u64 = 64 * 1024;
#[cfg(test)]
const CHUNK: usize = 8 * 1024;
#[cfg(test)]
pub const MAX_SCANNED_BYTES: u64 = 256 * 1024;
/// How many `/debug/` one file may hold, and how many bytes may be looked at
/// per byte of it to find where their paths start: a file past either is too
/// dense to parse.
const MAX_HITS: usize = 65_536;
const WORK_PER_BYTE: u64 = 64;
const WORK_BASE: u64 = 1 << 20;
/// How many earlier targets and dropped units the report names.
pub const SAMPLE: usize = 12;

/// Whether rewritten files are flushed to the disk before they replace the
/// originals: an in-place repair is; a copy that a crash throws away is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    Synced,
    Throwaway,
}

/// What one pass may spend before it stops and fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub time: Duration,
    /// Directory entries listed and files opened.
    pub entries: usize,
    pub read_bytes: u64,
    pub written_bytes: u64,
    /// Bytes of the `OUT_DIR` paths the dep-info names, kept to be read next.
    pub named_bytes: u64,
}

impl Default for Limits {
    /// A seed holds some 30,000 entries and its relocation reads ~100 MB, in
    /// 1–5 s on the owner's machine: these leave an order of magnitude.
    fn default() -> Self {
        Self {
            time: Duration::from_secs(300),
            entries: 500_000,
            read_bytes: 4 * 1024 * 1024 * 1024,
            written_bytes: 1024 * 1024 * 1024,
            named_bytes: 64 * 1024 * 1024,
        }
    }
}

/// What a pass that ran past one of its [`Limits`] fails with.
#[derive(Debug)]
struct Spent(String);

impl std::fmt::Display for Spent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the relocation's bound was reached: {}", self.0)
    }
}

impl std::error::Error for Spent {}

fn spent(what: impl Into<String>) -> io::Error {
    io::Error::other(Spent(what.into()))
}

/// Whether `error` is a pass stopped at one of its [`Limits`].
pub fn over_budget(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Spent>())
}

/// Why a pass was stopped from outside, between two of its steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The warm-up was cancelled.
    Cancelled,
    /// KT-2226 — the warm-up was given up on: the lane is the worker's.
    GivenUp,
}

/// What a pass stopped from outside fails with.
#[derive(Debug)]
struct Stopped(Stop);

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the relocation was stopped: {:?}", self.0)
    }
}

impl std::error::Error for Stopped {}

/// Why `error` is a pass stopped from outside, if it is one.
pub fn stopped(error: &io::Error) -> Option<Stop> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Stopped>())
        .map(|stopped| stopped.0)
}

/// What one check may still spend: one deadline and one set of counts across
/// every pass of it (a survey, its retry, the relocation, a removal), and
/// what stops it from outside, asked at each step of a walk.
pub struct Budget {
    deadline: Instant,
    entries: usize,
    read: u64,
    written: u64,
    named: u64,
    stop: Option<Box<dyn Fn() -> Option<Stop>>>,
}

impl Budget {
    pub fn new(limits: Limits) -> Self {
        Self {
            deadline: Instant::now() + limits.time,
            entries: limits.entries,
            read: limits.read_bytes,
            written: limits.written_bytes,
            named: limits.named_bytes,
            stop: None,
        }
    }

    /// The same, stopped whenever `stop` says so.
    pub fn stopped_by(self, stop: impl Fn() -> Option<Stop> + 'static) -> Self {
        Self {
            stop: Some(Box::new(stop)),
            ..self
        }
    }

    /// `Err` past the deadline, or once stopped from outside.
    pub fn clock(&self) -> io::Result<()> {
        if let Some(why) = self.stop.as_ref().and_then(|stop| stop()) {
            return Err(io::Error::other(Stopped(why)));
        }
        if Instant::now() > self.deadline {
            return Err(spent("out of time"));
        }
        Ok(())
    }

    /// Charge `n` entries listed, opened or removed; checks the clock.
    pub fn entries(&mut self, n: usize) -> io::Result<()> {
        self.clock()?;
        self.entries = self
            .entries
            .checked_sub(n)
            .ok_or_else(|| spent("too many entries"))?;
        Ok(())
    }

    fn read(&mut self, n: u64) -> io::Result<()> {
        self.read = self
            .read
            .checked_sub(n)
            .ok_or_else(|| spent("too many bytes read"))?;
        Ok(())
    }

    fn write(&mut self, n: u64) -> io::Result<()> {
        self.written = self
            .written
            .checked_sub(n)
            .ok_or_else(|| spent("too many bytes written"))?;
        Ok(())
    }

    fn named(&mut self, n: u64) -> io::Result<()> {
        self.named = self
            .named
            .checked_sub(n)
            .ok_or_else(|| spent("too many bytes of named paths"))?;
        Ok(())
    }
}

/// Remove the entry `name` of `dir` (a tree included) within `budget`: each
/// batch of names listed is charged, past the bound the rest is left in place.
pub(crate) fn remove_bounded(
    dir: &Dir,
    name: impl AsRef<OsStr>,
    budget: &mut Budget,
) -> io::Result<()> {
    dir.remove_child_bounded(name, &mut |n| budget.entries(n))
}

/// What [`relocate`] did to one `debug/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelocationReport {
    /// Files rewritten to name the target they live in.
    pub files: usize,
    /// The first earlier targets they named, sorted (at most [`SAMPLE`]),
    /// lossily as text: a path that is not UTF-8 never keeps a record from
    /// being written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// Units whose fingerprint was removed, so they build again at the new path.
    #[serde(default)]
    pub dropped: usize,
    /// The first of them, sorted (at most [`SAMPLE`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped_sample: Vec<String>,
    #[serde(default)]
    pub duration_ms: u64,
    /// A lane's repair that did not go as surveyed: not checked, left as it
    /// was or removed, and why, for the card to word in its reader's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::models::WarmingRelocationReason>,
    /// The same in English, with the error, for the logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl RelocationReport {
    /// Nothing named another target.
    pub fn is_empty(&self) -> bool {
        self.files == 0 && self.dropped == 0
    }
}

/// What always ends a path: no directory name holds it.
fn is_hard(byte: u8) -> bool {
    matches!(byte, 0 | b'\n' | b'\r' | b'\t')
}

/// What ends a path looked back for only right before its first `/`
/// (`="/x`, `native=/x`, `env-dep:X=/x`, `PATH=/a:/x`): a directory name may
/// hold it (`a=b`, `it's`), and it never holds `(`, `[`, `,` or `;` as a
/// delimiter, since a project path may (`/Users/u/Code/app (2)/target`).
fn is_soft(byte: u8) -> bool {
    matches!(byte, b'"' | b'\'' | b'`' | b'=' | b':')
}

/// What ends a unit or entry name looked ahead: none of these is in one.
fn ends_name(byte: u8) -> bool {
    is_hard(byte)
        || is_soft(byte)
        || matches!(
            byte,
            b'/' | b' '
                | b'\\'
                | b';'
                | b','
                | b'('
                | b')'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'<'
                | b'>'
                | b'|'
        )
}

/// What a byte before an absolute path may be, so the path starts there: not
/// a byte of a directory name.
fn ends_before_path(byte: u8) -> bool {
    !(byte.is_ascii_alphanumeric()
        || byte >= 0x80
        || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'~' | b'+' | b'@' | b'%'))
}

/// What an absolute path may start right after, outside a dep-info: a space, a
/// list's separator, an opening bracket, a redirection or a pipe.
fn starts_after(byte: u8) -> bool {
    matches!(
        byte,
        b' ' | b',' | b';' | b'(' | b'[' | b'{' | b'<' | b'|' | b'>'
    )
}

/// A space that ends a path: any, except one a dep-info escapes (`\ `).
fn is_break(bytes: &[u8], at: usize, dep_info: bool) -> bool {
    bytes[at] == b' ' && !(dep_info && at > 0 && bytes[at - 1] == b'\\')
}

/// How a dep-info writes `bytes`: rustc escapes a space.
fn escaped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        if byte == b' ' {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out
}

fn unescaped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && bytes.get(at + 1) == Some(&b' ') {
            at += 1;
        }
        out.push(bytes[at]);
        at += 1;
    }
    out
}

#[cfg(unix)]
fn os_str(bytes: &[u8]) -> &OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(bytes)
}

#[cfg(not(unix))]
fn os_str(bytes: &[u8]) -> &OsStr {
    OsStr::new(std::str::from_utf8(bytes).unwrap_or_default())
}

fn name_bytes(name: &OsStr) -> Vec<u8> {
    name.as_encoded_bytes().to_vec()
}

fn is_dep_info(name: &OsStr) -> bool {
    name.as_encoded_bytes().ends_with(b".d") && name.len() > 2
}

/// What a `<X>/debug/…` path found in a file is to the `debug/` being relocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `<X>` is the target the `debug/` is about to live in.
    Own,
    /// `<X>` is another target, naming an entry this `debug/` holds: rewritten.
    Foreign,
    /// A unit directory of another target that is not here. Whether it exists
    /// is never looked up on the host (KT-2244: a path read from a lane is the
    /// worker's, and a lookup would tell it what the host holds, or hang on a
    /// network mount): its unit builds again.
    Dangling,
}

#[derive(Debug)]
struct Hit {
    /// `<X>` is `bytes[start..end]`; `end` is where `/debug/` starts.
    start: usize,
    end: usize,
    kind: Kind,
    /// For a dep-info: the path below `debug/` (`build/<unit>/out/embed.rs`).
    rel: Option<Vec<u8>>,
}

/// A file too dense in paths to parse within its bound.
#[derive(Debug)]
struct TooDense;

/// Finds `<X>/debug/…` paths in a file's bytes.
struct Matcher {
    /// Entry names of `debug/` and of `debug/build/`.
    top: HashSet<Vec<u8>>,
    units: HashSet<Vec<u8>>,
    /// The target the `debug/` is about to live in, as given and as a dep-info
    /// writes it, then every form it may already be written in.
    to: Vec<u8>,
    to_escaped: Vec<u8>,
    to_forms: Vec<Vec<u8>>,
    /// Bytes looked at for the current file, and how many it may.
    work: std::cell::Cell<u64>,
    work_cap: u64,
}

impl Matcher {
    fn new(top: HashSet<Vec<u8>>, units: HashSet<Vec<u8>>, to: &Path) -> Self {
        let mut to_forms: Vec<Vec<u8>> = forms(to)
            .into_iter()
            .map(|mut form| {
                form.pop();
                form
            })
            .collect();
        let to_bytes = to_forms[0].clone();
        let escaped_forms: Vec<Vec<u8>> = to_forms.iter().map(|form| escaped(form)).collect();
        to_forms.extend(escaped_forms);
        Self {
            top,
            units,
            to_escaped: escaped(&to_bytes),
            to: to_bytes,
            to_forms,
            work: std::cell::Cell::new(0),
            work_cap: u64::MAX,
        }
    }

    /// Count `n` bytes looked at; `false` once the file's bound is spent.
    fn charge(&self, n: u64) -> bool {
        let work = self.work.get().saturating_add(n);
        self.work.set(work);
        work <= self.work_cap
    }

    /// Where the path whose `/debug/` is at `at` starts; `None` when it is not
    /// absolute, too long, or cut by the start of a chunk.
    fn path_start(
        &self,
        bytes: &[u8],
        at: usize,
        dep_info: bool,
        starts_file: bool,
    ) -> Option<usize> {
        // What ends the word a `=` closes, looking back.
        let separates = |i: usize| {
            let byte = bytes[i];
            is_hard(byte)
                || is_soft(byte)
                || if dep_info {
                    is_break(bytes, i, true)
                } else {
                    starts_after(byte)
                }
        };
        // Whether the byte at `i` ends the path that continues at `i + 1`. A
        // quote, `=` or `:` before a `/` does (`native=/x`, `PATH=/a:/x`),
        // except a `=` ending text that is itself an absolute path (`/u/a=/b`:
        // a directory named `a=`, never `native=`). A `:` always does: a path
        // list's first element is a path of its own.
        let stops = |i: usize| {
            let byte = bytes[i];
            if is_hard(byte) || (dep_info && is_break(bytes, i, true)) {
                return true;
            }
            if !(is_soft(byte) && bytes.get(i + 1) == Some(&b'/')) {
                return false;
            }
            if byte != b'=' {
                return true;
            }
            let mut word = i;
            while word > 0 && i - word < MAX_PATH && !separates(word - 1) {
                word -= 1;
            }
            // Past the file's bound the look-back ends here; `hits` gives up.
            if !self.charge((i - word) as u64) {
                return true;
            }
            !(word < i && bytes[word] == b'/')
        };
        let mut from = at;
        let mut bounded = from == 0;
        while from > 0 && at - from < MAX_PATH {
            if stops(from - 1) {
                bounded = true;
                break;
            }
            from -= 1;
        }
        bounded |= from == 0;
        if !self.charge((at - from) as u64 + 1) {
            return None;
        }
        if !bounded || (from == 0 && !starts_file) {
            return None;
        }
        if dep_info {
            return (from < at && bytes[from] == b'/').then_some(from);
        }
        // Outside a dep-info a space may be in the path (`/Users/A B/target`) or
        // before it (`// built from /x/target`), and so may a list's separator
        // or a bracket (`SDK=/opt/sdk,/x/target`, `[s](/x/target/…)`): the path
        // starts at the last `/` that starts the text or follows one of those.
        // A `/` after `)` never does: `/Users/u/app (2)/target` is one path.
        (from..at).rev().find(|&start| {
            bytes[start] == b'/' && (start == from || starts_after(bytes[start - 1]))
        })
    }

    /// Where the path component starting at `from` ends; `None` when a chunk
    /// cuts it.
    fn name_end(bytes: &[u8], from: usize, ends_file: bool) -> Option<usize> {
        let mut end = from;
        while end < bytes.len() && end - from < MAX_NAME {
            if ends_name(bytes[end]) {
                return Some(end);
            }
            end += 1;
        }
        (end == bytes.len() && ends_file).then_some(end)
    }

    /// Where the whole path continuing at `from` ends: a dep-info ends it with
    /// a space it does not escape, or the `:` after a target.
    fn path_end(bytes: &[u8], from: usize, dep_info: bool) -> usize {
        let mut end = from;
        while end < bytes.len()
            && end - from < MAX_PATH
            && !is_hard(bytes[end])
            && !matches!(bytes[end], b'"' | b'\'' | b'`' | b':')
            && !is_break(bytes, end, dep_info)
        {
            end += 1;
        }
        end
    }

    fn hit_at(
        &self,
        bytes: &[u8],
        at: usize,
        dep_info: bool,
        starts_file: bool,
        ends_file: bool,
    ) -> Option<Hit> {
        // The target being lived in is recognised as it is written, before any
        // parsing: whatever its directory names hold, it is never rewritten.
        let own_start = self
            .to_forms
            .iter()
            .filter_map(|form| {
                let start = at.checked_sub(form.len())?;
                let bounded = if start == 0 {
                    starts_file
                } else {
                    ends_before_path(bytes[start - 1])
                };
                (bounded && bytes[start..at] == form[..]).then_some(start)
            })
            .min();
        let own = own_start.is_some();
        let start = match own_start {
            Some(start) => start,
            None => self.path_start(bytes, at, dep_info, starts_file)?,
        };
        let after = at + PROFILE.len();
        let entry_end = Self::name_end(bytes, after, ends_file)?;
        let entry = &bytes[after..entry_end];
        if entry.is_empty() {
            return None;
        }
        let hit = |kind, rel| Hit {
            start,
            end: at,
            kind,
            rel,
        };
        if entry == BUILD {
            if bytes.get(entry_end) != Some(&b'/') {
                return None;
            }
            let unit_end = Self::name_end(bytes, entry_end + 1, ends_file)?;
            let unit = &bytes[entry_end + 1..unit_end];
            if unit.is_empty() {
                return None;
            }
            let local = self.units.contains(unit);
            let rel = (dep_info && (own || local))
                .then(|| unescaped(&bytes[after..Self::path_end(bytes, after, dep_info)]));
            let kind = if own {
                Kind::Own
            } else if local {
                Kind::Foreign
            } else {
                Kind::Dangling
            };
            return Some(hit(kind, rel));
        }
        // Rustc's dep-info names the units it wrote (`<X>/debug/deps/…`) too.
        if !dep_info {
            return None;
        }
        if own {
            Some(hit(Kind::Own, None))
        } else if self.top.contains(entry) {
            Some(hit(Kind::Foreign, None))
        } else {
            None
        }
    }

    /// The `<X>/debug/…` paths of `bytes`, one per path: of several `/debug/` in
    /// one path, the first one that is a target's stands (a target nested in
    /// an `OUT_DIR`, `<X>/debug/build/<unit>/out/target/debug/…`, is `<X>`'s).
    /// `Err(TooDense)` past [`MAX_HITS`] or past `work_cap` bytes looked at.
    fn hits(
        &mut self,
        bytes: &[u8],
        dep_info: bool,
        starts_file: bool,
        ends_file: bool,
        work_cap: u64,
    ) -> Result<Vec<Hit>, TooDense> {
        self.work.set(0);
        self.work_cap = work_cap;
        let mut hits = Vec::new();
        let mut at = 0;
        let mut seen = 0usize;
        while let Some(skip) = find(&bytes[at..], PROFILE) {
            let found = at + skip;
            at = found + 1;
            seen += 1;
            if seen > MAX_HITS {
                return Err(TooDense);
            }
            if let Some(hit) = self.hit_at(bytes, found, dep_info, starts_file, ends_file) {
                hits.push(hit);
            }
            if self.work.get() > self.work_cap {
                return Err(TooDense);
            }
        }
        hits.sort_by_key(|hit| (hit.start, hit.end));
        hits.dedup_by_key(|hit| hit.start);
        Ok(hits)
    }

    /// The size of `bytes` once [`Matcher::rewrite`] wrote them.
    fn rewritten_len(&self, bytes: &[u8], hits: &[Hit], dep_info: bool) -> u64 {
        let to = if dep_info { &self.to_escaped } else { &self.to };
        let mut len = bytes.len() as u64;
        let mut copied = 0;
        for hit in hits.iter().filter(|hit| hit.kind == Kind::Foreign) {
            if hit.start < copied {
                continue;
            }
            len = len + to.len() as u64 - (hit.end - hit.start) as u64;
            copied = hit.end;
        }
        len
    }

    /// `bytes` naming the new target where `hits` found another.
    fn rewrite(&self, bytes: &[u8], hits: &[Hit], dep_info: bool) -> Vec<u8> {
        let to = if dep_info { &self.to_escaped } else { &self.to };
        let mut out = Vec::with_capacity(self.rewritten_len(bytes, hits, dep_info) as usize);
        let mut copied = 0;
        for hit in hits.iter().filter(|hit| hit.kind == Kind::Foreign) {
            // Two readings of one path: the first one stands.
            if hit.start < copied {
                continue;
            }
            out.extend_from_slice(&bytes[copied..hit.start]);
            out.extend_from_slice(to);
            copied = hit.end;
        }
        out.extend_from_slice(&bytes[copied..]);
        out
    }
}

/// Whether `error` says the disk is full or the quota spent: it says nothing of
/// what was being copied or rewritten.
pub(crate) fn out_of_space(error: &io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error
        .raw_os_error()
        .or_else(|| crate::core::task_worker_lane_warm::cp_errno(error))
    {
        return code == libc::ENOSPC || code == libc::EDQUOT;
    }
    false
}

/// Whether `error` says this one file can never be rewritten (its permissions,
/// a link where a file was expected), not that the disk is full or failing.
fn cannot_rewrite(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    false
}

/// Make the outputs of `debug` (a Cargo `debug/` at rest, about to live at
/// `to_target/debug`) name `to_target` wherever they name another target's
/// `debug/build/<unit>` of a unit this `debug/` holds (and, in a dep-info, any
/// other entry of it). A unit whose output names a unit directory that is not
/// here and is gone loses its fingerprint. Cargo's fingerprints and
/// incremental data are not touched. `debug` is opened from its parent
/// without following a link: one that is a link fails.
pub fn relocate(
    debug: &Path,
    to_target: &Path,
    durability: Durability,
) -> io::Result<RelocationReport> {
    match open_debug(debug)? {
        Some(dir) => relocate_in(&dir, to_target, durability, Limits::default()),
        None => Ok(RelocationReport::default()),
    }
}

/// What [`relocate`] would do, read only: the files it would rewrite and the
/// units it would drop. Tests only: Kronn surveys through an opened `debug/`
/// ([`survey_with`]).
#[cfg(test)]
pub(crate) fn survey(debug: &Path, to_target: &Path) -> io::Result<RelocationReport> {
    match open_debug(debug)? {
        Some(dir) => survey_in(&dir, to_target, Limits::default()),
        None => Ok(RelocationReport::default()),
    }
}

/// [`relocate`] of an opened `debug/`, within `limits`.
pub(crate) fn relocate_in(
    debug: &Dir,
    to_target: &Path,
    durability: Durability,
    limits: Limits,
) -> io::Result<RelocationReport> {
    let (report, result) = relocate_with(debug, to_target, durability, &mut Budget::new(limits));
    result.map(|()| report)
}

/// [`relocate_in`] spending `budget`, which other passes of one check share.
/// The report says what was done even when the pass fails part-way: the files
/// rewritten and the units dropped before it stopped stay so.
pub(crate) fn relocate_with(
    debug: &Dir,
    to_target: &Path,
    durability: Durability,
    budget: &mut Budget,
) -> (RelocationReport, io::Result<()>) {
    walk::run(debug, to_target, durability, false, budget)
}

/// [`survey`] of an opened `debug/`, within `limits`.
pub fn survey_in(debug: &Dir, to_target: &Path, limits: Limits) -> io::Result<RelocationReport> {
    survey_with(debug, to_target, &mut Budget::new(limits))
}

/// [`survey_in`] spending `budget`.
pub(crate) fn survey_with(
    debug: &Dir,
    to_target: &Path,
    budget: &mut Budget,
) -> io::Result<RelocationReport> {
    let (report, result) = walk::run(debug, to_target, Durability::Throwaway, true, budget);
    result.map(|()| report)
}

/// `debug` opened from its parent, never through a link; `None` when missing.
/// The parent itself is opened by path: it is trusted, a seed's directory or a
/// test's (a lane's `debug/` is opened from its target's fd, never by this).
fn open_debug(debug: &Path) -> io::Result<Option<Dir>> {
    let (Some(parent), Some(name)) = (debug.parent(), debug.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is no directory to relocate", debug.display()),
        ));
    };
    #[cfg(unix)]
    {
        Dir::open_path(parent, Path::new(name), false)
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Ok(None)
    }
}

#[cfg(unix)]
mod walk {
    use super::*;
    use crate::core::rooted_fd::MAX_DEPTH;
    use std::io::{Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    /// What one file needed.
    #[derive(Debug, Default, Clone, Copy)]
    struct FileOutcome {
        rewritten: bool,
        /// Its unit must build again: it names a unit directory that is not
        /// here, or it names another target and cannot be rewritten within
        /// bounds.
        rebuild: bool,
        /// Too large or too dense to vouch for: a unit's rebuilds, anything
        /// else fails the pass.
        unvouched: bool,
    }

    /// Walks one `debug/`.
    struct Walk<'a> {
        debug: &'a Dir,
        /// The `debug/`'s file system: a directory on another is never entered.
        device: u64,
        staging: Option<Dir>,
        durability: Durability,
        /// Survey only: nothing is written nor removed.
        dry_run: bool,
        matcher: Matcher,
        budget: &'a mut Budget,
        /// The first earlier targets named, at most [`SAMPLE`].
        from: BTreeSet<Vec<u8>>,
        files: usize,
        dropped: BTreeSet<String>,
        /// The `OUT_DIR` files the dep-info names, below `debug/`.
        named: BTreeSet<Vec<u8>>,
        /// What each file read came to, by device and inode: a file with
        /// several names (a hard link) is read once, and each of its other
        /// names counts as that one did, in a survey as in a relocation.
        seen: HashMap<(u64, u64), FileOutcome>,
    }

    /// The names in `dir`, within the budget.
    fn names(dir: &Dir, budget: &mut Budget) -> io::Result<Vec<OsString>> {
        let names = dir.names_up_to(budget.entries.saturating_add(1))?;
        budget.entries(names.len())?;
        Ok(names)
    }

    /// A failure of the staging directory fails the pass: it says nothing of
    /// the file being rewritten, whose unit is never dropped for it. A full
    /// disk stays one.
    fn staging_failed(error: io::Error) -> io::Error {
        if out_of_space(&error) {
            return error;
        }
        io::Error::other(format!(
            "the relocation's staging directory failed: {error}"
        ))
    }

    /// An entry that is no file to open (a socket: ENXIO on Linux, EOPNOTSUPP
    /// on macOS), met between its listing and its open.
    fn not_openable(error: &io::Error) -> bool {
        matches!(
            error.raw_os_error(),
            Some(libc::ENXIO) | Some(libc::EOPNOTSUPP)
        )
    }

    impl Walk<'_> {
        /// The directory `name` of `dir`: `None` when missing, a link, not a
        /// directory, or on another file system.
        fn sub(&self, dir: &Dir, name: &OsStr) -> io::Result<Option<Dir>> {
            let child = match dir.open_child(name) {
                Ok(child) => child,
                Err(error) if Dir::is_link_refusal(&error) || Dir::is_not_a_directory(&error) => {
                    return Ok(None)
                }
                Err(error) => return Err(error),
            };
            match child {
                Some(child) if !Dir::other_file_system(&child, name, self.device)? => {
                    Ok(Some(child))
                }
                _ => Ok(None),
            }
        }

        /// The directory below `debug/` at `parts`, each one checked as
        /// [`Walk::sub`] and charged as an entry.
        fn below(&mut self, parts: &[&OsStr]) -> io::Result<Option<Dir>> {
            if parts.len() > MAX_DEPTH {
                return Err(spent(format!("a path deeper than {MAX_DEPTH} levels")));
            }
            let mut dir: Option<Dir> = None;
            for part in parts {
                self.budget.entries(1)?;
                let next = self.sub(dir.as_ref().unwrap_or(self.debug), part)?;
                match next {
                    Some(next) => dir = Some(next),
                    None => return Ok(None),
                }
            }
            Ok(dir)
        }

        /// One file `name` of `dir`; `unit` is the unit directory it belongs
        /// to, below `build/`.
        fn file(
            &mut self,
            dir: &Dir,
            name: &OsStr,
            dep_info: bool,
            unit: Option<&[OsString]>,
        ) -> io::Result<()> {
            self.budget.entries(1)?;
            let outcome = match self.relocate_file(dir, name, dep_info) {
                Ok(outcome) => outcome,
                // Gone since it was listed (a build at work beside a survey),
                // or no regular file any more: it names nothing.
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                    ) || not_openable(&error) =>
                {
                    FileOutcome::default()
                }
                // A file of a unit that cannot be rewritten: the unit rebuilds.
                Err(error) if unit.is_some() && cannot_rewrite(&error) => FileOutcome {
                    rebuild: true,
                    ..FileOutcome::default()
                },
                // A full disk, an IO error, a bound reached, the staging: the
                // pass fails, nothing is dropped for good on its account.
                Err(error) => return Err(error),
            };
            if outcome.unvouched && unit.is_none() {
                return Err(spent(format!(
                    "{} names another target and is too large or too dense to relocate",
                    name.to_string_lossy()
                )));
            }
            if outcome.rewritten {
                self.files += 1;
            }
            if outcome.rebuild || outcome.unvouched {
                if let Some(unit) = unit {
                    self.drop_unit(unit)?;
                }
            }
            Ok(())
        }

        /// What the regular file `name` of `dir` needs, rewritten when it names
        /// another target (not in a survey).
        fn relocate_file(
            &mut self,
            dir: &Dir,
            name: &OsStr,
            dep_info: bool,
        ) -> io::Result<FileOutcome> {
            let Some(file) = dir.open_regular(name)? else {
                return Ok(FileOutcome::default());
            };
            let meta = file.metadata()?;
            let key = (meta.dev(), meta.ino());
            if let Some(outcome) = self.seen.get(&key) {
                return Ok(*outcome);
            }
            crate::core::integration_seed::test_hook::reach("relocate-file-opened");
            let outcome = if meta.len() > MAX_REWRITTEN_BYTES {
                self.scan_large(&file, dep_info)?
            } else {
                self.read_whole(dir, name, &file, &meta, dep_info)?
            };
            // A file rewritten has a new inode; its other names still hold the
            // old one, read again and rewritten in turn.
            if self.dry_run || !outcome.rewritten {
                self.seen.insert(key, outcome);
            }
            Ok(outcome)
        }

        /// A file up to [`MAX_REWRITTEN_BYTES`], read whole and rewritten.
        fn read_whole(
            &mut self,
            dir: &Dir,
            name: &OsStr,
            file: &std::fs::File,
            meta: &std::fs::Metadata,
            dep_info: bool,
        ) -> io::Result<FileOutcome> {
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            file.take(MAX_REWRITTEN_BYTES + 1).read_to_end(&mut bytes)?;
            self.budget.read(bytes.len() as u64)?;
            // A writer that ignores Cargo's locks changed it since its `fstat`:
            // what was read is not the file, and is never written back.
            if bytes.len() as u64 != meta.len() {
                return Err(spent(format!(
                    "{} changed while it was read",
                    name.to_string_lossy()
                )));
            }
            // An object, an archive, an included image: not text.
            if bytes.contains(&0) {
                return Ok(FileOutcome::default());
            }
            let work_cap = WORK_BASE + WORK_PER_BYTE * bytes.len() as u64;
            let Ok(hits) = self.matcher.hits(&bytes, dep_info, true, true, work_cap) else {
                return Ok(FileOutcome {
                    unvouched: true,
                    ..FileOutcome::default()
                });
            };
            for hit in &hits {
                if let Some(rel) = &hit.rel {
                    self.name_file(rel)?;
                }
            }
            let rebuild = hits.iter().any(|hit| hit.kind == Kind::Dangling);
            let foreign: Vec<&Hit> = hits
                .iter()
                .filter(|hit| hit.kind == Kind::Foreign)
                .collect();
            if foreign.is_empty() {
                return Ok(FileOutcome {
                    rebuild,
                    ..FileOutcome::default()
                });
            }
            for hit in &foreign {
                let root = &bytes[hit.start..hit.end];
                self.from.insert(if dep_info {
                    unescaped(root)
                } else {
                    root.to_vec()
                });
                if self.from.len() > SAMPLE {
                    self.from.pop_last();
                }
            }
            let len = self.matcher.rewritten_len(&bytes, &hits, dep_info);
            if len > MAX_REWRITTEN_BYTES {
                return Ok(FileOutcome {
                    unvouched: true,
                    ..FileOutcome::default()
                });
            }
            if !self.dry_run {
                self.budget.write(len)?;
                let rewritten = self.matcher.rewrite(&bytes, &hits, dep_info);
                drop(bytes);
                match self.replace(dir, name, file, &rewritten, meta)? {
                    Some(new) => {
                        self.seen.insert(new, FileOutcome::default());
                    }
                    // Replaced by another process since it was read: what it
                    // wrote stays, and this name is no longer the file read.
                    None => {
                        return Ok(FileOutcome {
                            rebuild,
                            ..FileOutcome::default()
                        })
                    }
                }
            }
            Ok(FileOutcome {
                rewritten: true,
                rebuild,
                ..FileOutcome::default()
            })
        }

        /// Keep `rel`, a path below `debug/` a dep-info names, to be read next:
        /// within the pass's count and byte bounds, and no deeper than a rooted
        /// walk goes.
        fn name_file(&mut self, rel: &[u8]) -> io::Result<()> {
            if self.named.contains(rel) {
                return Ok(());
            }
            if rel.split(|byte| *byte == b'/').count() > MAX_DEPTH {
                return Err(spent(format!(
                    "a dep-info names a path deeper than {MAX_DEPTH} levels"
                )));
            }
            if self.named.len() >= self.budget.entries {
                return Err(spent("too many files named"));
            }
            self.budget.named(rel.len() as u64)?;
            self.named.insert(rel.to_vec());
            Ok(())
        }

        /// A file too large to rewrite, read in chunks up to
        /// [`MAX_SCANNED_BYTES`]; the scan stops at the first path of another
        /// target. One that names a unit directory that is not here makes its
        /// unit rebuild; one that names another target, or larger than that,
        /// cannot be vouched for (a unit's rebuilds; a dep-info of none fails
        /// the pass).
        fn scan_large(&mut self, file: &std::fs::File, dep_info: bool) -> io::Result<FileOutcome> {
            let mut file = file;
            let carry = MAX_PATH + MAX_NAME * 2 + PROFILE.len() + BUILD.len() + 2;
            let mut window: Vec<u8> = Vec::with_capacity(CHUNK + carry);
            let mut chunk = vec![0u8; CHUNK];
            let mut starts_file = true;
            let mut scanned: u64 = 0;
            let unvouched = FileOutcome {
                unvouched: true,
                ..FileOutcome::default()
            };
            loop {
                if scanned >= MAX_SCANNED_BYTES {
                    return Ok(unvouched);
                }
                self.budget.clock()?;
                let read = file.read(&mut chunk)?;
                self.budget.read(read as u64)?;
                scanned += read as u64;
                if chunk[..read].contains(&0) {
                    return Ok(FileOutcome::default());
                }
                window.extend_from_slice(&chunk[..read]);
                let ends_file = read == 0;
                let work_cap = WORK_BASE + WORK_PER_BYTE * window.len() as u64;
                let Ok(hits) =
                    self.matcher
                        .hits(&window, dep_info, starts_file, ends_file, work_cap)
                else {
                    return Ok(unvouched);
                };
                if hits.iter().any(|hit| hit.kind == Kind::Foreign) {
                    return Ok(unvouched);
                }
                if hits.iter().any(|hit| hit.kind == Kind::Dangling) {
                    return Ok(FileOutcome {
                        rebuild: true,
                        ..FileOutcome::default()
                    });
                }
                if ends_file {
                    return Ok(FileOutcome::default());
                }
                let keep = window.len().min(carry);
                window.drain(..window.len() - keep);
                starts_file = false;
            }
        }

        /// The staging directory of the `debug/`, made by this pass: one that
        /// is already there (a link planted after the sweep) is refused, never
        /// adopted, and fails the pass.
        fn staging(&mut self) -> io::Result<&Dir> {
            if self.staging.is_none() {
                let made = self
                    .debug
                    .create_new_child(STAGING_DIR)
                    .map_err(staging_failed)?;
                self.staging = Some(made);
            }
            Ok(self.staging.as_ref().expect("just set"))
        }

        /// Replace `dir/name` (still the file `original` that was read) by a
        /// new file holding `bytes`, with the permissions (never a setuid,
        /// setgid or sticky bit) and the times `meta` gave the old one: Cargo
        /// compares those times, never the content. Written in the staging
        /// directory, moved in by one `renameat` (a link planted at `name` is
        /// replaced, never written through). `None` when `name` is no longer
        /// `original` (another process replaced it): it is left as it is.
        fn replace(
            &mut self,
            dir: &Dir,
            name: &OsStr,
            original: &std::fs::File,
            bytes: &[u8],
            meta: &std::fs::Metadata,
        ) -> io::Result<Option<(u64, u64)>> {
            let durability = self.durability;
            let staging = self.staging()?;
            let (mut out, temp) = staging.create_temp(0o600).map_err(staging_failed)?;
            let written = (|| {
                out.write_all(bytes)?;
                out.set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o777))?;
                out.set_times(
                    std::fs::FileTimes::new()
                        .set_accessed(meta.accessed()?)
                        .set_modified(meta.modified()?),
                )?;
                if durability == Durability::Synced {
                    out.sync_all()?;
                }
                let new = out.metadata()?;
                drop(out);
                crate::core::integration_seed::test_hook::reach("relocate-before-rename");
                match dir.names_file(name, original) {
                    Ok(true) => {}
                    Ok(false) => return Ok(None),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(error) => return Err(error),
                }
                dir.rename_from(staging, &temp, name)?;
                Ok(Some((new.dev(), new.ino())))
            })();
            if !matches!(written, Ok(Some(_))) {
                let _ = staging.unlink_file(&temp);
            }
            written
        }

        /// Remove the fingerprint of the unit whose directory is `build/<unit…>`:
        /// `build/<pkg>/<hash>/fingerprint` from Cargo 1.100, else
        /// `.fingerprint/<pkg>-<hash>`. Every directory on the way is opened
        /// without following a link; a fingerprint reached otherwise stays. The
        /// removal is bounded by the pass's budget.
        fn drop_unit(&mut self, unit: &[OsString]) -> io::Result<()> {
            let fingerprint = OsStr::new(UNIT_FINGERPRINT);
            let v2 = match unit.get(1) {
                Some(hash) => self
                    .below(&[OsStr::new(BUILD_DIR), &unit[0], hash])?
                    .filter(|dir| dir.entry_stat(fingerprint).is_ok_and(|stat| stat.is_dir())),
                None => None,
            };
            let (name, parent, child) = match v2 {
                Some(dir) => (
                    format!(
                        "{}/{}",
                        unit[0].to_string_lossy(),
                        unit[1].to_string_lossy()
                    ),
                    Some(dir),
                    fingerprint.to_os_string(),
                ),
                None => (
                    unit[0].to_string_lossy().into_owned(),
                    self.below(&[OsStr::new(FINGERPRINT_DIR)])?
                        .filter(|dir| dir.entry_stat(&unit[0]).is_ok_and(|stat| stat.is_dir())),
                    unit[0].clone(),
                ),
            };
            // A unit whose fingerprint is gone already builds again; one that
            // is a link is never removed (it may lead out of `debug/`).
            let Some(parent) = parent else {
                return Ok(());
            };
            if !self.dry_run {
                remove_bounded(&parent, &child, self.budget)?;
            }
            self.dropped.insert(name);
            Ok(())
        }

        /// The dep-info files of `dir` (`debug/`, `deps/`, `examples/`), whose
        /// entries are `listed`. Only regular files are read: a link, a FIFO
        /// or a socket is skipped.
        fn dep_infos(&mut self, dir: &Dir, listed: &[OsString]) -> io::Result<()> {
            for name in listed {
                if !is_dep_info(name) {
                    continue;
                }
                match dir.entry_stat(name) {
                    Ok(stat) if stat.is_file() => self.file(dir, name, true, None)?,
                    _ => {}
                }
            }
            Ok(())
        }

        /// Build script output and dep-info for each unit in
        /// `build/<pkg>-<hash>/` (never its `out/`), or `build/<pkg>/<hash>/`
        /// and its `out/` and `run/` from Cargo 1.100.
        fn build_units(&mut self, dir: &Dir, unit: &mut Vec<OsString>) -> io::Result<()> {
            for name in names(dir, self.budget)? {
                let Ok(stat) = dir.entry_stat(&name) else {
                    continue;
                };
                if stat.is_dir() {
                    let level = unit.len() + 1;
                    if level > 3
                        || name == UNIT_FINGERPRINT
                        || name == STAGING_DIR
                        || (level == 2 && name == UNIT_OUT)
                    {
                        continue;
                    }
                    let Some(child) = self.sub(dir, &name)? else {
                        continue;
                    };
                    unit.push(name);
                    self.build_units(&child, unit)?;
                    unit.pop();
                } else if stat.is_file() && !unit.is_empty() {
                    let dep_info = is_dep_info(&name);
                    let stdout = unit.len() == 3 && unit[2] == "run" && name == "stdout";
                    if dep_info || name == OUTPUT_FILE || stdout {
                        let owner: Vec<OsString> = unit.iter().take(2).cloned().collect();
                        self.file(dir, &name, dep_info, Some(&owner))?;
                    }
                }
            }
            Ok(())
        }

        /// The `OUT_DIR` files the dep-info names, reached through real
        /// directories of `build/` only, each charged to the pass.
        fn named_files(&mut self) -> io::Result<()> {
            for rel in std::mem::take(&mut self.named) {
                self.budget.entries(1)?;
                let parts: Vec<&[u8]> = rel.split(|byte| *byte == b'/').collect();
                if parts.len() < 3
                    || parts[0] != BUILD
                    || parts
                        .iter()
                        .any(|part| part.is_empty() || *part == b"." || *part == b"..")
                {
                    continue;
                }
                let dirs: Vec<&OsStr> = parts[..parts.len() - 1]
                    .iter()
                    .map(|part| os_str(part))
                    .collect();
                // Layout v1 names a unit by one directory (`build/<pkg>-<hash>/out/…`),
                // v2 by two (`build/<pkg>/<hash>/out/…`).
                let owner: Vec<OsString> = if parts[2] == UNIT_OUT.as_bytes() {
                    vec![dirs[1].to_os_string()]
                } else {
                    dirs[1..]
                        .iter()
                        .take(2)
                        .map(|part| part.to_os_string())
                        .collect()
                };
                let Some(dir) = self.below(&dirs)? else {
                    continue;
                };
                let name = os_str(parts[parts.len() - 1]);
                match dir.entry_stat(name) {
                    Ok(stat) if stat.is_file() => {
                        self.file(&dir, name, is_dep_info(name), Some(&owner))?
                    }
                    _ => {}
                }
            }
            Ok(())
        }

        /// What the pass did so far.
        fn report(&self, started: Instant) -> RelocationReport {
            RelocationReport {
                files: self.files,
                from: self
                    .from
                    .iter()
                    .map(|root| String::from_utf8_lossy(root).into_owned())
                    .collect(),
                dropped: self.dropped.len(),
                dropped_sample: self.dropped.iter().take(SAMPLE).cloned().collect(),
                duration_ms: started.elapsed().as_millis() as u64,
                reason: None,
                note: None,
            }
        }
    }

    /// One pass over `debug`; the report says what it did, even when it failed
    /// part-way.
    pub(super) fn run(
        debug: &Dir,
        to_target: &Path,
        durability: Durability,
        dry_run: bool,
        budget: &mut Budget,
    ) -> (RelocationReport, io::Result<()>) {
        let started = Instant::now();
        let prepared = (|| {
            if !dry_run {
                remove_bounded(debug, STAGING_DIR, budget)?;
            }
            crate::core::integration_seed::test_hook::reach("relocate-staging-swept");
            let device = debug.device()?;
            // The `debug/` is listed once: its names serve every step.
            let listed = names(debug, budget)?;
            Ok((device, listed))
        })();
        let (device, listed) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let report = RelocationReport {
                    duration_ms: started.elapsed().as_millis() as u64,
                    ..RelocationReport::default()
                };
                return (report, Err(error));
            }
        };
        let top: HashSet<Vec<u8>> = listed
            .iter()
            .filter(|name| *name != STAGING_DIR)
            .map(|name| name_bytes(name))
            .collect();
        let mut walk = Walk {
            debug,
            device,
            staging: None,
            durability,
            dry_run,
            matcher: Matcher::new(top, HashSet::new(), to_target),
            budget,
            from: BTreeSet::new(),
            files: 0,
            dropped: BTreeSet::new(),
            named: BTreeSet::new(),
            seen: HashMap::new(),
        };
        let walked = (|| {
            if let Some(build) = walk.sub(debug, OsStr::new(BUILD_DIR))? {
                walk.matcher.units = names(&build, walk.budget)?
                    .iter()
                    .map(|name| name_bytes(name))
                    .collect();
            }
            walk.dep_infos(debug, &listed)?;
            for name in &listed {
                if name == FINGERPRINT_DIR || name == INCREMENTAL_DIR || name == STAGING_DIR {
                    continue;
                }
                let Some(child) = walk.sub(debug, name)? else {
                    continue;
                };
                if name == BUILD_DIR {
                    walk.build_units(&child, &mut Vec::new())?;
                } else {
                    let below = names(&child, walk.budget)?;
                    walk.dep_infos(&child, &below)?;
                }
            }
            crate::core::integration_seed::test_hook::reach("relocate-named-files");
            walk.named_files()
        })();
        walk.staging = None;
        let removed = if dry_run || walked.is_err() {
            // A pass that failed leaves what it staged to the next one, which
            // removes it within its own bounds.
            Ok(())
        } else {
            remove_bounded(debug, STAGING_DIR, walk.budget)
        };
        (walk.report(started), walked.and(removed))
    }
}

/// Only Unix Cargo outputs are relocated. Elsewhere leave them untouched.
#[cfg(not(unix))]
mod walk {
    use super::*;

    pub(super) fn run(
        _debug: &Dir,
        _to_target: &Path,
        _durability: Durability,
        _dry_run: bool,
        _budget: &mut Budget,
    ) -> (RelocationReport, io::Result<()>) {
        (RelocationReport::default(), Ok(()))
    }
}

#[cfg(test)]
#[path = "integration_seed_relocate_test.rs"]
mod tests;
