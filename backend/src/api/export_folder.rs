//! An export as a zip of files a person can review, and back (KT-2202). Both sides speak
//! the JSON of the exports and imports: what is masked or kept is settled before [`pack`],
//! and what an import checks comes after [`open`].

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use axum::body::Bytes;
use axum::extract::{Multipart, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::core::bundle_folder::{self, Collected, Files};
use crate::core::bundle_readme::Kept;
use crate::core::repository_bundles::MAX_BUNDLE_BYTES;
use crate::models::{ApiErrorCode, ApiResponse, OpenedExport, ProjectRepositoryResourceKind};
use crate::AppState;

/// A page may have a thousand files, and an export several pages.
const MAX_ENTRIES: usize = 10_000;

fn refused<T: serde::Serialize>(why: impl std::fmt::Display) -> Json<ApiResponse<T>> {
    Json(ApiResponse::err_coded(
        ApiErrorCode::ExportFolder,
        format!("{why:#}"),
    ))
}

/// Why an export did not open, the version it needs apart so the screen can say it.
fn unopened<T: serde::Serialize>(error: anyhow::Error) -> Json<ApiResponse<T>> {
    let Some(needed) = error.downcast_ref::<bundle_folder::NeedsKronn>() else {
        return refused(format!("{error:#}"));
    };
    let mut answer = ApiResponse::err_coded(ApiErrorCode::ExportNeedsKronn, needed.to_string());
    answer
        .error_params
        .insert("version".into(), needed.0.clone());
    Json(answer)
}

/// Refuses an export [`open`] would refuse.
fn check_opens(count: usize, bytes: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        count <= MAX_ENTRIES,
        "This export holds more than {MAX_ENTRIES} files: export its Artifacts apart"
    );
    anyhow::ensure!(
        bytes <= MAX_BUNDLE_BYTES,
        "This export exceeds 64 MiB: export its Artifacts apart"
    );
    Ok(())
}

/// The same files give the same bytes: no date, one order.
fn zipped(files: &Files) -> zip::result::ZipResult<Vec<u8>> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    for (path, bytes) in files {
        out.start_file(path.as_str(), options)?;
        out.write_all(bytes)?;
    }
    Ok(out.finish()?.into_inner())
}

/// `POST /api/exports/folder`: the JSON of an export, as `<slug>.zip`.
pub async fn pack(State(state): State<AppState>, body: Bytes) -> Response {
    let mut bundle: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(bundle) => bundle,
        Err(error) => return refused::<()>(error).into_response(),
    };
    crate::db::repository_bundles::without_approvals(&mut bundle);
    let ids = bundle_folder::ids(&bundle);
    let Some(field) = bundle_folder::root_field(&bundle) else {
        return refused::<()>("This is no export of Kronn").into_response();
    };
    // By its local id, before it takes the one of its first export, which copies share.
    let id = bundle[field]["id"].as_str().unwrap_or_default().to_string();
    let exported = id.clone();
    let as_read = crate::db::repository_bundles::exported_state(&bundle, field);
    let (as_read, beside) = as_read.unzip();
    let language = state.config.read().await.ui_language.clone();
    let prepared = state.db.with_conn(move |conn| {
        crate::core::connection_names::name(conn, &mut bundle)?;
        let first = crate::db::resource_identities::first_ids(conn, &ids)?;
        let beside =
            crate::db::bundle_children::exported(&bundle, &first, &beside.unwrap_or_default());
        let kept = crate::db::export_readmes::of(conn, field, &id, &language)?;
        let shared = crate::db::shared_files::wanted(conn, &mut bundle)?;
        Ok((bundle, first, kept, beside, shared))
    });
    let (mut bundle, first, kept, beside, shared) = match prepared.await {
        Ok(read) => read,
        Err(error) => return refused::<()>(error).into_response(),
    };
    let kind = match field {
        "artifact" => Some(ProjectRepositoryResourceKind::Artifact),
        "workflow" => Some(ProjectRepositoryResourceKind::Workflow),
        _ => None,
    };
    let room = MAX_BUNDLE_BYTES.saturating_sub(body.len());
    let packing = tokio::task::spawn_blocking(move || {
        match crate::db::shared_files::bring(&mut bundle, &shared, room) {
            Ok(()) => packed(bundle, field, &first, &kept),
            Err(error) => (refused::<()>(error).into_response(), None),
        }
    });
    let (answer, hash) = match packing.await {
        Ok(packed) => packed,
        Err(error) => return refused::<()>(error).into_response(),
    };
    // What the file is, so the copy that comes back tells which side changed.
    if let (Some(kind), Some(as_read), Some(hash)) = (kind, as_read, hash) {
        let recorded = state.db.with_conn(move |conn| {
            use crate::db::repository_bundles::record_exchange;
            let tx = conn.unchecked_transaction()?;
            record_exchange(&tx, kind, &exported, None, &hash, &as_read)?;
            crate::db::bundle_children::record_export(&tx, &exported, &beside)?;
            Ok(tx.commit()?)
        });
        if let Err(error) = recorded.await {
            tracing::warn!("The export left without being recorded: {error}");
        }
    }
    answer
}

/// The files of `bundle`, and the hash of the definition they give back once read.
pub(super) fn folder_of(
    mut bundle: serde_json::Value,
    field: &str,
    first: &BTreeMap<String, String>,
    kept: &Kept,
) -> anyhow::Result<(String, Files, String)> {
    bundle_folder::with_ids(&mut bundle, first);
    let (root, files) = bundle_folder::pack_with_readme(bundle, kept)?;
    check_opens(files.len(), files.values().map(Vec::len).sum())?;
    let manifests = bundle_folder::manifests(&files);
    let manifest = manifests.first().copied().unwrap_or_default();
    let back = bundle_folder::unpack(&files, manifest)?;
    let hash = crate::db::repository_bundles::definition_hash(&back, field)?;
    Ok((root, files, hash))
}

/// The answer, with the hash of what it holds.
fn packed(
    bundle: serde_json::Value,
    field: &str,
    first: &BTreeMap<String, String>,
    kept: &Kept,
) -> (Response, Option<String>) {
    let packed = folder_of(bundle, field, first, kept)
        .and_then(|(root, files, hash)| Ok((root, zipped(&files)?, hash)));
    let (root, bytes, hash) = match packed {
        Ok(packed) => packed,
        Err(error) => return (refused::<()>(error).into_response(), None),
    };
    let answer = (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                super::attachment::attachment(&format!("{root}.zip")),
            ),
            // It may hold a value its owner chose to keep.
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response();
    (answer, Some(hash))
}

fn too_large(path: &str) -> String {
    format!("'{path}' takes this export over 64 MiB")
}

fn unzipped(bytes: &[u8]) -> Result<Files, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("This file is not a readable zip: {error}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("This zip holds more than {MAX_ENTRIES} files"));
    }
    let mut collected = Collected::default();
    for at in 0..archive.len() {
        let mut entry = archive.by_index(at).map_err(|error| error.to_string())?;
        let asked = entry
            .name()
            .map_err(|error| error.to_string())?
            .into_owned();
        if entry.is_dir() {
            continue;
        }
        let Some(path) = collected.accept(&asked)? else {
            continue;
        };
        if entry.is_symlink() || !entry.is_file() {
            return Err(format!("'{path}' is a link, not a file"));
        }
        // The size an entry announces proves nothing: what it gives is counted.
        let room = collected.room(MAX_BUNDLE_BYTES);
        let mut content = Vec::new();
        entry
            .by_ref()
            .take(room as u64 + 1)
            .read_to_end(&mut content)
            .map_err(|error| format!("'{path}' cannot be read: {error}"))?;
        if content.len() > room {
            return Err(too_large(&path));
        }
        collected.add(path, content)?;
    }
    collected.finish()
}

/// The JSON of the one export `files` holds.
fn opened(files: &Files) -> anyhow::Result<String> {
    let manifest = match bundle_folder::manifests(files)[..] {
        [manifest] => manifest,
        [] => {
            anyhow::bail!("This is not a folder exported by Kronn: its kronn-….json is missing")
        }
        ref several => {
            anyhow::bail!(
                "Several exports are here ({}): open one at a time",
                several.join(", ")
            )
        }
    };
    Ok(serde_json::to_string(&bundle_folder::unpack(
        files, manifest,
    )?)?)
}

/// `POST /api/exports/open`: one zip in the field `zip`, or the files of a folder, each in a
/// field named by its path.
pub async fn open(mut form: Multipart) -> Json<ApiResponse<OpenedExport>> {
    let mut collected = Collected::default();
    let mut archive = None;
    loop {
        let mut field = match form.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => return refused(format!("unreadable upload: {error}")),
        };
        let asked = field.name().unwrap_or_default().to_string();
        let path = match collected.accept(&asked) {
            Ok(Some(path)) => path,
            Ok(None) => continue,
            Err(why) => return refused(why),
        };
        if collected.files.len() == MAX_ENTRIES {
            return refused(format!("This folder holds more than {MAX_ENTRIES} files"));
        }
        let room = collected.room(MAX_BUNDLE_BYTES);
        let mut content = Vec::new();
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => content.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(error) => return refused(format!("unreadable upload: {error}")),
            }
            if content.len() > room {
                return refused(too_large(&path));
            }
        }
        if path == "zip" {
            archive = Some(content);
            break;
        }
        if let Err(why) = collected.add(path, content) {
            return refused(why);
        }
    }
    let read = tokio::task::spawn_blocking(move || {
        let files = match archive {
            Some(bytes) => unzipped(&bytes),
            None => collected.finish(),
        };
        opened(&files.map_err(anyhow::Error::msg)?)
    })
    .await;
    match read {
        Ok(Ok(content)) => Json(ApiResponse::ok(OpenedExport { content })),
        Ok(Err(why)) => unopened(why),
        Err(error) => refused(error),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "export_folder_tests.rs"]
mod tests;
