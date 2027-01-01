//! The Artifacts inside a whole-Kronn archive (KT-2202, #1495): `artifacts.json` names them
//! and has its own version, each page is `artifacts/pages/<id>.json`, and each HTML is
//! `artifacts/html/<hash>`. The files of pages are in `library/<hash>` with those of the
//! library, once per content. Everything is checked before the import changes anything, and
//! an import adds pages: it never removes nor changes one.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, Write};
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::api::library_archive::{self, LibraryExport};
use crate::core::asset_store::{self, Received};
use crate::db::page_archive::{self as pages, Added, ArchivedPage, ArchivedRevision};
use crate::models::AssetLimits;

pub const MANIFEST: &str = "artifacts.json";
const PAGES: &str = "artifacts/pages/";
const HTML: &str = "artifacts/html/";
const VERSION: u32 = 1;
const JSON_CAP: u64 = 512 * 1024 * 1024;
/// A page saved before HTML had a limit may be over it.
const HTML_CAP: u64 = 512 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    pages: Vec<String>,
}

fn failed(e: &dyn std::fmt::Display) -> String {
    format!("artifacts: {e}")
}

/// Writes every page, one at a time. Gives how many files were left out, their bytes missing
/// or damaged on this disk.
pub fn write<W: Write + Seek>(
    conn: &Connection,
    root: &Path,
    library: &LibraryExport,
    zip: &mut zip::ZipWriter<W>,
) -> Result<usize, String> {
    let ids = pages::ids(conn).map_err(|e| failed(&e))?;
    if ids.is_empty() {
        return Ok(0);
    }
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let (mut missing, mut texts) = (0, HashSet::new());
    // Whether each content is whole, and so in the archive.
    let mut contents: HashMap<String, bool> = HashMap::new();
    for id in &ids {
        let mut page = pages::read(conn, id).map_err(|e| failed(&e))?;
        for archived in &mut page.revisions {
            let html = pages::html(conn, &archived.revision.id).map_err(|e| failed(&e))?;
            archived.html_sha256 = crate::core::repository_resources::sha256(html.as_bytes());
            if texts.insert(archived.html_sha256.clone()) {
                zip.start_file(format!("{HTML}{}", archived.html_sha256), options)
                    .map_err(|e| failed(&e))?;
                zip.write_all(html.as_bytes()).map_err(|e| failed(&e))?;
            }
            let mut kept = Vec::new();
            for file in std::mem::take(&mut archived.revision.files) {
                let whole = match contents.get(&file.sha256) {
                    Some(whole) => *whole,
                    None => {
                        let (sha, size) = (&file.sha256, file.size_bytes);
                        let whole = library.holds(sha) || library_archive::whole(root, sha, size);
                        if whole && !library.holds(sha) {
                            library_archive::write_content(root, zip, sha, size)?;
                        }
                        contents.insert(sha.clone(), whole);
                        whole
                    }
                };
                if whole {
                    kept.push(file);
                } else {
                    missing += 1;
                    archived.missing_files.push(file.path);
                }
            }
            archived.revision.files = kept;
        }
        zip.start_file(format!("{PAGES}{id}.json"), options)
            .map_err(|e| failed(&e))?;
        serde_json::to_writer(&mut *zip, &page).map_err(|e| failed(&e))?;
    }
    zip.start_file(MANIFEST, options).map_err(|e| failed(&e))?;
    let manifest = Manifest {
        version: VERSION,
        pages: ids,
    };
    serde_json::to_writer(&mut *zip, &manifest).map_err(|e| failed(&e))?;
    Ok(missing)
}

fn text<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    cap: u64,
) -> Result<String, String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("The archive lacks {name}: {e}"))?;
    let mut text = String::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read {name}: {e}"))?;
    if text.len() as u64 > cap {
        return Err(format!("{name} is over its {cap}-byte limit"));
    }
    Ok(text)
}

fn page<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    id: &str,
) -> Result<ArchivedPage, String> {
    let name = format!("{PAGES}{id}.json");
    let page: ArchivedPage = serde_json::from_str(&text(archive, &name, JSON_CAP)?)
        .map_err(|e| format!("Invalid {name}: {e}"))?;
    if page.page.id != id {
        return Err(format!("{name} holds another Artifact"));
    }
    Ok(page)
}

fn html<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    revision: &ArchivedRevision,
) -> Result<String, String> {
    let name = format!("{HTML}{}", revision.html_sha256);
    let html = text(archive, &name, revision.html_bytes.min(HTML_CAP))?;
    if crate::core::repository_resources::sha256(html.as_bytes()) != revision.html_sha256 {
        return Err(format!("{name} is damaged in this archive"));
    }
    Ok(html)
}

/// The pages of an archive, checked whole; the files the library did not bring join `files`.
/// An archive without pages, an older one for instance, gives none.
pub fn read<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    root: &Path,
    limits: AssetLimits,
    files: &mut HashMap<String, Received>,
) -> Result<Vec<String>, String> {
    if archive.index_for_name(MANIFEST).is_none() {
        return Ok(Vec::new());
    }
    let manifest: Manifest = serde_json::from_str(&text(archive, MANIFEST, JSON_CAP)?)
        .map_err(|e| format!("Invalid {MANIFEST}: {e}"))?;
    if manifest.version > VERSION {
        return Err(format!(
            "These Artifacts were written by a newer Kronn (format {}, this one reads {VERSION})",
            manifest.version
        ));
    }
    let limits = library_archive::only_the_disk(limits);
    let (mut seen, mut texts, mut html_size) = (HashSet::new(), HashSet::new(), 0u64);
    let mut types: HashMap<(String, String), String> = HashMap::new();
    let mut ids = pages::Ids::default();
    for id in &manifest.pages {
        if !seen.insert(id) {
            return Err(format!("{MANIFEST} names {id} twice"));
        }
        let page = page(archive, id)?;
        let refused = |why: &dyn std::fmt::Display| {
            format!(
                "Artifact « {} » cannot be restored: {why}. Nothing was changed",
                page.page.title
            )
        };
        pages::check(&page, &mut ids).map_err(|e| refused(&e))?;
        // The database takes each HTML in, whatever it shares with others.
        let size = page.revisions.iter().map(|revision| revision.html_bytes);
        html_size = size.fold(html_size, u64::saturating_add);
        asset_store::check_space(root, html_size, limits).map_err(|e| refused(&e))?;
        for revision in &page.revisions {
            if texts.insert((revision.html_sha256.clone(), revision.html_bytes)) {
                html(archive, revision).map_err(|e| refused(&e))?;
            }
            for file in &revision.revision.files {
                if !files.contains_key(&file.sha256) {
                    let received = library_archive::receive(
                        archive,
                        root,
                        limits,
                        &file.sha256,
                        file.size_bytes,
                    )?;
                    files.insert(file.sha256.clone(), received);
                }
                let received = &files[&file.sha256];
                if received.size != file.size_bytes {
                    return Err(refused(&format!("'{}' has two sizes", file.path)));
                }
                // The type a page serves is never the archive's word.
                let named = (file.path.clone(), file.sha256.clone());
                if !types.contains_key(&named) {
                    let mut bytes = Vec::new();
                    received
                        .reader()
                        .and_then(|mut file| file.read_to_end(&mut bytes))
                        .map_err(|e| refused(&e))?;
                    let kind = crate::db::page_files::typed(&file.path, &bytes);
                    types.insert(named.clone(), kind.map_err(|e| refused(&e))?);
                }
                if types[&named] != file.media_type {
                    return Err(refused(&format!("'{}' is of another type", file.path)));
                }
            }
        }
    }
    Ok(manifest.pages)
}

/// What an import did with the pages of its archive.
#[derive(Default)]
pub struct Restored {
    pub added: u32,
    /// Already here: untouched.
    pub kept: Vec<String>,
    pub warnings: Vec<String>,
}

/// Adds the pages [`read`] gave, each in its own transaction, so the others go on working
/// meanwhile. One that fails is named and the next ones are added.
pub async fn restore(
    db: &crate::db::Database,
    upload: std::sync::Arc<Received>,
    ids: Vec<String>,
    files: std::sync::Arc<HashMap<String, Received>>,
) -> Restored {
    let mut done = Restored::default();
    for id in ids {
        let (upload, files, asked) = (upload.clone(), files.clone(), id.clone());
        let one = tokio::task::spawn_blocking(move || {
            let file = upload.reader().map_err(|e| e.to_string())?;
            let mut archive =
                zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
            let page = page(&mut archive, &asked)?;
            Ok::<_, String>((archive, page))
        });
        let (mut archive, page) = match one.await.unwrap_or_else(|e| Err(e.to_string())) {
            Ok(read) => read,
            Err(e) => {
                done.warnings
                    .push(format!("Artifact {id} was not restored: {e}"));
                continue;
            }
        };
        let title = page.page.title.clone();
        let lacking: Vec<String> = page
            .revisions
            .iter()
            .filter(|revision| !revision.missing_files.is_empty())
            .map(|archived| {
                format!(
                    "revision {} ({})",
                    archived.revision.revision,
                    archived.missing_files.join(", ")
                )
            })
            .collect();
        let wanted = if crate::api::live_pages::valid_slug(&page.page.slug) {
            page.page.slug.clone()
        } else {
            crate::api::live_pages::slugify(&page.page.title)
        };
        let asked = wanted.clone();
        let added = db
            .with_conn(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if pages::is_here(&tx, &page.page.id)? {
                    return Ok(Added::AlreadyHere);
                }
                let mut page = page;
                page.aliases
                    .retain(|slug| crate::api::live_pages::valid_slug(slug));
                for archived in &page.revisions {
                    for file in &archived.revision.files {
                        let received = files
                            .get(&file.sha256)
                            .ok_or_else(|| anyhow::anyhow!("no bytes for '{}'", file.path))?;
                        received.place()?;
                    }
                }
                let added = pages::add(&tx, &page, &asked, &mut |revision| {
                    html(&mut archive, revision).map_err(anyhow::Error::msg)
                })?;
                tx.commit()?;
                Ok(added)
            })
            .await;
        match added {
            Ok(Added::AlreadyHere) => done.kept.push(title),
            Ok(Added::As(slug)) => {
                done.added += 1;
                if slug != wanted {
                    done.warnings.push(format!(
                        "Artifact « {title} » is at « {slug} »: another one here holds « {wanted} »"
                    ));
                }
                if !lacking.is_empty() {
                    done.warnings.push(format!(
                        "Artifact « {title} » came back without files that were missing when it \
                         was exported: {}",
                        lacking.join("; ")
                    ));
                }
            }
            Err(e) => done
                .warnings
                .push(format!("Artifact « {title} » was not restored: {e:#}")),
        }
    }
    done
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "page_archive_tests.rs"]
mod tests;
