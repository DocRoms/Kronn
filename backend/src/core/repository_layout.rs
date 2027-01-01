//! How a published resource lies in a repository (KT-2202). A workflow, an Artifact and a
//! Quick Exec are a folder whose code, prompts and page are files a person can review, as
//! in an export; the rest is one file. Kronn wrote one file for all of them before: an
//! entry keeps the form and the folder it has until it is published again.
//!
//! Only the files change. A resource is still compared, approved and named by its document,
//! whatever its form: what is read here gives back that document.

use std::collections::BTreeMap;

use serde_json::Value;

use super::bundle_folder::{self, Files};
use super::repository_resources::{
    RenderedRepositoryResource, RepositoryDocument, RepositoryLockResource,
};
use crate::models::ProjectRepositoryResourceKind as Kind;

/// Where a project keeps its resources unless it says otherwise.
pub const DEFAULT_BASE: &str = "kronn/";
/// What Kronn records of a resource beside its definition.
pub const DETAILS: &str = "resource.json";

/// The folder of a kind, and how an export names it when it has files of its own.
fn place(kind: Kind) -> Option<(&'static str, Option<&'static str>)> {
    match kind {
        Kind::Skill => None,
        Kind::Workflow => Some(("workflows", Some("workflow"))),
        Kind::Artifact => Some(("artifacts", Some("artifact"))),
        Kind::QuickExec => Some(("quick-execs", Some("quick_exec"))),
        Kind::QuickPrompt => Some(("prompts", None)),
        Kind::QuickApi => Some(("quick-apis", None)),
    }
}

/// Whether `entry` is a folder of files, not the one file of before.
pub fn is_folder(entry: &RepositoryLockResource) -> bool {
    place(entry.kind).is_some_and(|(_, field)| field.is_some())
        && entry
            .paths
            .iter()
            .any(|path| path.ends_with(&format!("/{}/{DETAILS}", entry.slug)))
}

/// The README of the folder of `entry` and the field that holds the resource in an export.
/// It is not one of its `paths`.
pub fn readme(entry: &RepositoryLockResource) -> Option<(&'static str, String)> {
    let (folder, field) = place(entry.kind)?;
    let base = base_of(entry).filter(|_| is_folder(entry))?;
    let file = super::bundle_readme::FILE;
    Some((field?, format!("{base}{folder}/{}/{file}", entry.slug)))
}

/// What comes before the folder of its kind in the paths of `entry`.
pub fn base_of(entry: &RepositoryLockResource) -> Option<&str> {
    let (folder, _) = place(entry.kind)?;
    let own = format!("{folder}/{}", entry.slug);
    let whole = |base: &&str| base.is_empty() || base.ends_with('/');
    // The base may hold the same names as the resource: only the end of a path tells.
    let details = format!("{own}/{DETAILS}");
    if let Some(base) = entry
        .paths
        .iter()
        .filter_map(|path| path.strip_suffix(&details))
        .filter(whole)
        .min_by_key(|base| base.len())
    {
        return Some(base);
    }
    let path = entry.paths.first()?;
    path.rmatch_indices(&own)
        .filter(|(at, _)| path[at + own.len()..].starts_with(['/', '.']))
        .map(|(at, _)| &path[..at])
        .find(whole)
}

/// The files that publish `rendered` below `base` (empty, or ending with `/`).
pub fn files(rendered: &RenderedRepositoryResource, base: &str) -> Result<Files, String> {
    let document = &rendered.document;
    let Some((folder, field)) = place(document.kind) else {
        return Ok(Files::clone(&rendered.files));
    };
    let Some(field) = field else {
        return Ok(moved(&rendered.files, DEFAULT_BASE, base));
    };
    let (packed, local) = bundle_folder::pack_object(field, document.resource.clone())
        .map_err(|error| format!("{error:#}"))?;
    let details = RepositoryDocument {
        resource: local,
        ..RepositoryDocument::clone(document)
    };
    let own = format!("{base}{folder}/{}/", document.slug);
    let mut files: Files = packed
        .into_iter()
        .map(|(path, bytes)| (format!("{own}{path}"), bytes))
        .collect();
    files.insert(
        format!("{own}{DETAILS}"),
        super::repository_resources::json_file(&details)?,
    );
    Ok(files)
}

/// The files of `rendered` in the form and the folder `entry` has: what compares with it.
pub fn files_as(
    rendered: &RenderedRepositoryResource,
    entry: &RepositoryLockResource,
) -> Result<Files, String> {
    let base = base_of(entry).unwrap_or(DEFAULT_BASE);
    if is_folder(entry) {
        return files(rendered, base);
    }
    Ok(moved(&rendered.files, DEFAULT_BASE, base))
}

/// The file of `entry` a person reads first.
pub fn main_path(entry: &RepositoryLockResource) -> Option<&String> {
    let main = match place(entry.kind) {
        Some((_, Some("artifact"))) => "index.html",
        Some((_, Some(field))) => bundle_folder::definition_file(field).unwrap_or_default(),
        _ => "",
    };
    let named = |path: &&String| path.rsplit('/').next() == Some(main);
    entry
        .paths
        .iter()
        .find(named)
        .or_else(|| entry.paths.first())
}

fn moved(files: &BTreeMap<String, Vec<u8>>, from: &str, to: &str) -> Files {
    files
        .iter()
        .map(|(path, bytes)| {
            let path = match path.strip_prefix(from) {
                Some(rest) if from != to => format!("{to}{rest}"),
                _ => path.clone(),
            };
            (path, bytes.clone())
        })
        .collect()
}

/// `files` of `entry` under the paths its hash is made of.
pub(super) fn at_default_base(entry: &RepositoryLockResource, files: Files) -> Files {
    match base_of(entry) {
        Some(base) if base != DEFAULT_BASE => files
            .into_iter()
            .map(|(path, bytes)| {
                let path = match path.strip_prefix(base) {
                    Some(rest) => format!("{DEFAULT_BASE}{rest}"),
                    None => path,
                };
                (path, bytes)
            })
            .collect(),
        _ => files,
    }
}

/// The document the folder of `entry` holds; `None` for the one file of before.
pub(super) fn read(
    entry: &RepositoryLockResource,
    files: &Files,
) -> Result<Option<RepositoryDocument>, String> {
    let (Some((folder, Some(field))), true) = (place(entry.kind), is_folder(entry)) else {
        return Ok(None);
    };
    // An entry's paths come from the repository: `base_of` finds the folder in them.
    let base = base_of(entry).unwrap_or(DEFAULT_BASE);
    let own = format!("{base}{folder}/{}/", entry.slug);
    let details = files
        .get(&format!("{own}{DETAILS}"))
        .ok_or_else(|| format!("resource {} has no {DETAILS}", entry.slug))?;
    let mut document: RepositoryDocument = serde_json::from_slice(details)
        .map_err(|error| format!("invalid {DETAILS} of {}: {error}", entry.slug))?;
    let local: Value = std::mem::take(&mut document.resource);
    document.resource = bundle_folder::unpack_object(field, files, &own, &local)
        .map_err(|error| format!("{error:#}"))?;
    Ok(Some(document))
}
