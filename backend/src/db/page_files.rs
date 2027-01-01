//! The files a revision of an Artifact holds beside its `index.html` (KT-2521).
//!
//! A revision names all its files, so it is read alone and never changes. Their bytes are
//! in the store of the library, once per content: a revision that edits one file adds one.

use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension};

use crate::core::asset_store::{self, Received};
use crate::core::page_files::{self as rules, INDEX};
use crate::models::{
    ArtifactBundleFile, AssetLimits, LivePageFile, LivePageFileChange, TextReplacement,
};

/// Why a change is refused, in words for the one who asked.
#[derive(Debug)]
pub struct PageFileRefusal(pub String);

impl std::fmt::Display for PageFileRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PageFileRefusal {}

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(PageFileRefusal(why.into()).into())
}

/// Where the bytes go, and how many may.
#[derive(Clone, Copy)]
pub struct Store<'a> {
    pub root: &'a Path,
    pub limits: AssetLimits,
}

pub fn list(conn: &Connection, revision_id: &str) -> rusqlite::Result<Vec<LivePageFile>> {
    conn.prepare_cached(
        "SELECT path, media_type, size_bytes, sha256 FROM live_page_revision_files
         WHERE revision_id = ?1 ORDER BY path",
    )?
    .query_map([revision_id], file_row)?
    .collect()
}

fn file_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LivePageFile> {
    Ok(LivePageFile {
        path: row.get(0)?,
        media_type: row.get(1)?,
        size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
        sha256: row.get(3)?,
    })
}

/// What `change` asks, once it asks one thing only.
enum Asked<'a> {
    Text(&'a str),
    Replace(&'a [TextReplacement]),
    Asset(&'a str),
    Bytes(&'a str),
    Delete,
}

fn asked(change: &LivePageFileChange) -> Result<Asked<'_>> {
    let mut all = Vec::new();
    all.extend(change.content.as_deref().map(Asked::Text));
    all.extend(change.replace.as_deref().map(Asked::Replace));
    all.extend(change.asset_id.as_deref().map(Asked::Asset));
    all.extend(change.base64.as_deref().map(Asked::Bytes));
    all.extend(change.delete.then_some(Asked::Delete));
    match (all.pop(), all.is_empty()) {
        (Some(one), true) => Ok(one),
        _ => refuse(format!(
            "'{}': give exactly one of `content`, `replace`, `asset_id`, `base64` and `delete`",
            change.path
        )),
    }
}

/// `text` with each piece changed, in order. A piece found twice would be a guess.
fn replaced(path: &str, text: &str, pieces: &[TextReplacement]) -> Result<String> {
    let mut text = text.to_string();
    for piece in pieces {
        let found = match piece.old.is_empty() {
            true => 0,
            false => text.matches(&piece.old).take(2).count(),
        };
        if found != 1 {
            let shown: String = piece.old.chars().take(80).collect();
            let why = if found == 0 {
                "is not in it"
            } else {
                "is in it more than once: give more of the text around it"
            };
            return refuse(format!(
                "'{path}': the text to replace {why}: {shown:?}. Nothing was saved"
            ));
        }
        text = text.replacen(&piece.old, &piece.new, 1);
    }
    Ok(text)
}

fn is_index(change: &LivePageFileChange) -> bool {
    change
        .path
        .trim()
        .trim_start_matches("./")
        .eq_ignore_ascii_case(INDEX)
}

/// The `index.html` of the new revision.
pub fn edited_index(
    html: Option<&str>,
    before: Option<&str>,
    changes: &[LivePageFileChange],
) -> Result<String> {
    let mut html = html.or(before).unwrap_or_default().to_string();
    for change in changes.iter().filter(|change| is_index(change)) {
        html = match asked(change)? {
            Asked::Text(text) => text.to_string(),
            Asked::Replace(pieces) => replaced(INDEX, &html, pieces)?,
            Asked::Asset(_) | Asked::Bytes(_) | Asked::Delete => {
                return refuse("index.html takes `content` or `replace` only")
            }
        };
    }
    if html.trim().is_empty() {
        return refuse("Artifact HTML must be non-empty");
    }
    if html.len() > rules::MAX_HTML_BYTES {
        return refuse(format!(
            "index.html is over {} MiB: move its pictures and data to files",
            rules::MAX_HTML_BYTES / (1024 * 1024)
        ));
    }
    Ok(html)
}

/// Name every file of the new revision: those of `before`, changed.
pub fn carry(
    tx: &Connection,
    store: Option<Store<'_>>,
    project: Option<&str>,
    before: Vec<LivePageFile>,
    revision_id: &str,
    changes: &[LivePageFileChange],
    made: &[crate::core::page_split::Part],
) -> Result<Vec<LivePageFile>> {
    let mut files = before;
    for change in changes.iter().filter(|change| !is_index(change)) {
        let Some(store) = store else {
            return refuse("the files of this Artifact cannot be written here");
        };
        let path = rules::clean_path(&change.path).map_err(PageFileRefusal)?;
        if !change.delete && crate::core::page_outside::reserved(&path) {
            return refuse(format!(
                "'{path}': js/kronn/ is kept for what Kronn gives an exported page. window.kronn is there without it"
            ));
        }
        let at = files.iter().position(|file| file.path == path);
        let file = match asked(change)? {
            Asked::Delete => match at {
                Some(at) => {
                    files.remove(at);
                    continue;
                }
                None => return refuse(format!("'{path}' is not in this Artifact")),
            },
            Asked::Text(text) => put(&store, &path, text.as_bytes())?,
            Asked::Replace(pieces) => {
                let Some(known) = at.map(|at| &files[at]) else {
                    return refuse(format!("'{path}' is not in this Artifact"));
                };
                put(
                    &store,
                    &path,
                    replaced(&path, &text_of(store.root, known)?, pieces)?.as_bytes(),
                )?
            }
            Asked::Asset(id) => from_library(tx, &store, project, &path, id)?,
            Asked::Bytes(text) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(text)
                    .map_err(|_| PageFileRefusal(format!("'{path}' is not valid base64")))?;
                put(&store, &path, &bytes)?
            }
        };
        match at {
            Some(at) => files[at] = file,
            None => files.push(file),
        }
    }
    for part in made {
        let Some(store) = store else {
            return refuse("the files of this Artifact cannot be written here");
        };
        let file = put(&store, &part.path, &part.bytes)?;
        files.retain(|known| known.path != file.path);
        files.push(file);
    }
    files.retain(|file| !crate::core::page_outside::reserved(&file.path));
    check_whole(&files, store.map(|store| store.limits))?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    name_all(tx, revision_id, &files)?;
    Ok(files)
}

/// The files of a page as an export carries them.
pub fn exported(files: &[LivePageFile]) -> Result<Vec<ArtifactBundleFile>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let root = asset_store::root()?;
    files
        .iter()
        .map(|file| {
            let bytes = std::fs::read(asset_store::path_of(&root, &file.sha256)?)
                .with_context(|| format!("The file '{}' is missing on disk", file.path))?;
            Ok(ArtifactBundleFile {
                path: file.path.clone(),
                base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
        })
        .collect()
}

/// What `files` weigh in an export, before any is read.
pub fn exported_bytes(files: &[LivePageFile]) -> u64 {
    files
        .iter()
        .map(|file| file.size_bytes.div_ceil(3) * 4)
        .sum()
}

fn decoded(files: &[ArtifactBundleFile]) -> Result<Vec<(String, Vec<u8>)>> {
    files
        .iter()
        .filter(|file| !crate::core::page_outside::reserved(&file.path))
        .map(|file| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&file.base64)
                .with_context(|| format!("The file '{}' is not valid base64", file.path))?;
            Ok((file.path.clone(), bytes))
        })
        .collect()
}

/// [`check_named`] on the files of an export.
pub fn check_exported(files: &[ArtifactBundleFile]) -> Result<()> {
    check_named(&decoded(files)?).map(|_| ())
}

/// [`receive`] on the files of an export.
pub fn receive_exported(files: &[ArtifactBundleFile]) -> Result<Vec<LivePageFile>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    receive(&asset_store::root()?, &decoded(files)?)
}

/// The files of an exported page, named and typed as a save would, before anything is
/// written.
pub fn check_named(files: &[(String, Vec<u8>)]) -> Result<Vec<LivePageFile>> {
    let named = files
        .iter()
        .map(|(path, bytes)| {
            let path = rules::clean_path(path).map_err(PageFileRefusal)?;
            let media_type = typed(&path, bytes)?;
            Ok(LivePageFile {
                path,
                media_type,
                size_bytes: bytes.len() as u64,
                sha256: String::new(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    check_whole(&named, None)?;
    if named.len() > rules::MAX_FILES {
        return refuse(format!(
            "an Artifact holds at most {} files",
            rules::MAX_FILES
        ));
    }
    Ok(named)
}

/// Put the files of an exported page in the store. One's own files come back whatever the
/// limits here: the file they came in is bounded already, and only the disk decides.
pub fn receive(root: &Path, files: &[(String, Vec<u8>)]) -> Result<Vec<LivePageFile>> {
    let limits = AssetLimits {
        file_mb: u32::MAX,
        ..AssetLimits::default()
    };
    let mut named = check_named(files)?;
    for (file, (_, bytes)) in named.iter_mut().zip(files) {
        let received = Received::from_reader(root, limits, &mut &bytes[..])?;
        received.place()?;
        file.sha256 = received.sha256.clone();
    }
    named.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(named)
}

/// Write the names; their bytes are in place already.
pub fn name_all(tx: &Connection, revision_id: &str, files: &[LivePageFile]) -> Result<()> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO live_page_revision_files (revision_id, path, sha256, size_bytes, media_type)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for file in files {
        insert.execute(params![
            revision_id,
            file.path,
            file.sha256,
            file.size_bytes as i64,
            file.media_type
        ])?;
    }
    Ok(())
}

/// The names of the files of a revision, as another Kronn gives them.
pub fn check_names(files: &[LivePageFile]) -> Result<()> {
    for file in files {
        if rules::clean_path(&file.path).map_err(PageFileRefusal)? != file.path {
            return refuse(format!("'{}' is not written as Kronn does", file.path));
        }
    }
    if files.len() > rules::MAX_FILES {
        return refuse(format!(
            "an Artifact holds at most {} files",
            rules::MAX_FILES
        ));
    }
    check_whole(files, None)
}

/// What no single file shows: two names one system confuses, and the whole weight.
fn check_whole(files: &[LivePageFile], limits: Option<AssetLimits>) -> Result<()> {
    let mut keys = std::collections::HashMap::new();
    for file in files {
        if let Some(other) = keys.insert(rules::path_key(&file.path), &file.path) {
            return refuse(format!(
                "'{}' and '{other}' are the same file on some systems",
                file.path
            ));
        }
    }
    for file in files {
        // A folder and a file cannot share a name.
        let mut parent = file.path.as_str();
        while let Some((above, _)) = parent.rsplit_once('/') {
            if keys.contains_key(&rules::path_key(above)) {
                return refuse(format!(
                    "'{above}' is a file and the folder of '{}'",
                    file.path
                ));
            }
            parent = above;
        }
    }
    let Some(limits) = limits else { return Ok(()) };
    if files.len() > rules::MAX_FILES {
        return refuse(format!(
            "an Artifact holds at most {} files",
            rules::MAX_FILES
        ));
    }
    let total: u64 = files.iter().map(|file| file.size_bytes).sum();
    if total > limits.page_bytes() {
        return refuse(format!(
            "the files of this Artifact would weigh {} MB, over {} MB (set in Settings › System › Disk)",
            total.div_ceil(AssetLimits::MB),
            limits.page_mb
        ));
    }
    Ok(())
}

fn too_large(path: &str, limits: AssetLimits) -> PageFileRefusal {
    PageFileRefusal(format!(
        "'{path}' is over {} MB, the largest file of an Artifact (set in Settings › System › Disk)",
        limits.page_file_mb
    ))
}

/// Its type, from its name and its bytes.
/// The type a file is served with, from its name and its whole content.
pub fn typed(path: &str, bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
        return refuse(format!("'{path}' is empty"));
    }
    let text = std::str::from_utf8(bytes).is_ok_and(|text| !text.contains('\0'));
    let kind = rules::media_type(path, &bytes[..bytes.len().min(64)], text);
    Ok(kind.map_err(PageFileRefusal)?.to_string())
}

fn put(store: &Store<'_>, path: &str, bytes: &[u8]) -> Result<LivePageFile> {
    let limits = AssetLimits {
        file_mb: store.limits.page_file_mb,
        ..store.limits
    };
    if bytes.len() as u64 > limits.file_bytes() {
        return Err(too_large(path, store.limits).into());
    }
    let media_type = typed(path, bytes)?;
    let received = Received::from_reader(store.root, limits, &mut &bytes[..])?;
    received.place()?;
    Ok(LivePageFile {
        path: path.to_string(),
        media_type,
        size_bytes: received.size,
        sha256: received.sha256.clone(),
    })
}

/// A file of the library, by name: its bytes are there already. The Artifact keeps them
/// when the library's own is deleted.
fn from_library(
    tx: &Connection,
    store: &Store<'_>,
    project: Option<&str>,
    path: &str,
    id: &str,
) -> Result<LivePageFile> {
    let found: Option<(Option<String>, String, i64)> = tx
        .query_row(
            "SELECT project_id, sha256, size FROM assets WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((_, sha256, size)) = found.filter(|(of, ..)| of.is_none() || of.as_deref() == project)
    else {
        return refuse(format!(
            "'{path}': no file '{id}' in the library of this Artifact's project, nor in General"
        ));
    };
    let size_bytes = size.max(0) as u64;
    let limits = store.limits;
    if size_bytes > u64::from(limits.page_file_mb) * AssetLimits::MB {
        return Err(too_large(path, limits).into());
    }
    let bytes = std::fs::read(asset_store::path_of(store.root, &sha256)?)?;
    let media_type = typed(path, &bytes)?;
    Ok(LivePageFile {
        path: path.to_string(),
        media_type,
        size_bytes,
        sha256,
    })
}

/// What a page writes before the id of a file of the library.
pub const LIBRARY: &str = "kronn-asset:";

pub enum Found {
    /// The `index.html` of the revision.
    Index(String),
    File(LivePageFile),
}

/// One file of a page, in one of its own revisions.
pub fn find(
    conn: &Connection,
    page_ref: &str,
    revision_id: Option<&str>,
    path: &str,
) -> Result<Option<Found>> {
    let Some(page_id) = super::live_pages::resolve_live_page_id(conn, page_ref)? else {
        return Ok(None);
    };
    let shown: Option<String> = conn
        .query_row(
            "SELECT r.id FROM live_page_revisions r
             JOIN live_pages p ON p.id = r.page_id
             WHERE p.id = ?1 AND r.id = COALESCE(?2, p.current_revision_id)",
            params![page_id, revision_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(revision) = shown else {
        return Ok(None);
    };
    let path = path.trim().trim_start_matches("./");
    if path.eq_ignore_ascii_case(INDEX) {
        let html = conn.query_row(
            "SELECT html FROM live_page_revisions WHERE id = ?1",
            [&revision],
            |row| row.get(0),
        )?;
        return Ok(Some(Found::Index(html)));
    }
    if let Some(id) = path.strip_prefix(LIBRARY) {
        return library_file(conn, &page_id, path, id);
    }
    let Ok(path) = rules::clean_path(path) else {
        return Ok(None);
    };
    Ok(conn
        .prepare_cached(
            "SELECT path, media_type, size_bytes, sha256 FROM live_page_revision_files
             WHERE revision_id = ?1 AND path = ?2",
        )?
        .query_row([&revision, &path], file_row)
        .optional()?
        .map(Found::File))
}

/// A file of the library a page names: of its project, or of General.
fn library_file(conn: &Connection, page_id: &str, path: &str, id: &str) -> Result<Option<Found>> {
    Ok(conn
        .query_row(
            "SELECT a.media_type, a.size, a.sha256 FROM assets a
             JOIN live_pages p ON p.id = ?1
             WHERE a.id = ?2 AND (a.project_id IS NULL OR a.project_id = p.project_id)",
            [page_id, id],
            |row| {
                Ok(LivePageFile {
                    path: path.to_string(),
                    media_type: row.get(0)?,
                    size_bytes: row.get::<_, i64>(1)?.max(0) as u64,
                    sha256: row.get(2)?,
                })
            },
        )
        .optional()?
        .map(Found::File))
}

/// The text of a file an agent reads or edits.
pub fn text_of(root: &Path, file: &LivePageFile) -> Result<String> {
    if !rules::is_text(&file.media_type) {
        return refuse(format!("'{}' is not text ({})", file.path, file.media_type));
    }
    Ok(std::fs::read_to_string(asset_store::path_of(
        root,
        &file.sha256,
    )?)?)
}

/// Delete an Artifact and the bytes only it named.
pub fn delete_page(conn: &Connection, root: &Path, page_id: &str) -> Result<bool> {
    let Some(id) = super::live_pages::resolve_live_page_id(conn, page_id)? else {
        return Ok(false);
    };
    let hashes: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT f.sha256 FROM live_page_revision_files f
             JOIN live_page_revisions r ON r.id = f.revision_id WHERE r.page_id = ?1",
        )?
        .query_map([&id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let deleted = super::live_pages::delete_live_page(conn, &id)?;
    for sha256 in &hashes {
        super::assets::drop_unnamed(conn, root, sha256)?;
    }
    Ok(deleted)
}

#[cfg(test)]
#[path = "page_files_test.rs"]
mod tests;
