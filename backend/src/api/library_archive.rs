//! The library inside a whole-Kronn archive (KT-2074): `library.json`, with its own
//! version, and each content once under `library/<hash>`. Every file is checked against
//! its size and its hash before the import changes anything, and an import adds to the
//! library: it never removes a file.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::asset_store::{self, Received};
use crate::models::{Asset, AssetLimits};

pub const MANIFEST: &str = "library.json";
const PREFIX: &str = "library/";
const VERSION: u32 = 1;
const MANIFEST_CAP: u64 = 256 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    assets: Vec<Asset>,
}

/// The library as it leaves: the rows whose bytes are on disk.
#[derive(Default)]
pub struct LibraryExport {
    assets: Vec<Asset>,
    held: HashSet<String>,
    /// Rows left out: their bytes are missing or damaged on this disk.
    pub missing: usize,
}

impl LibraryExport {
    pub fn new(root: &Path, assets: Vec<Asset>) -> Self {
        let all = assets.len();
        // Read whole: one damaged file would make the import refuse the archive.
        let mut intact: HashMap<String, bool> = HashMap::new();
        let assets: Vec<Asset> = assets
            .into_iter()
            .filter(|asset| {
                *intact
                    .entry(asset.sha256.clone())
                    .or_insert_with(|| whole(root, &asset.sha256, asset.size))
            })
            .collect();
        Self {
            missing: all - assets.len(),
            held: assets.iter().map(|asset| asset.sha256.clone()).collect(),
            assets,
        }
    }

    fn contents(&self) -> Vec<(&str, u64)> {
        let mut seen = HashSet::new();
        self.assets
            .iter()
            .filter(|asset| seen.insert(asset.sha256.as_str()))
            .map(|asset| (asset.sha256.as_str(), asset.size))
            .collect()
    }

    /// Whether the archive holds this content for the library.
    pub fn holds(&self, sha256: &str) -> bool {
        self.held.contains(sha256)
    }

    /// What it adds to the archive.
    pub fn bytes(&self) -> u64 {
        self.contents().iter().map(|(_, size)| size).sum()
    }

    pub fn write<W: Write + Seek>(
        &self,
        root: &Path,
        zip: &mut zip::ZipWriter<W>,
    ) -> Result<(), String> {
        if self.assets.is_empty() {
            return Ok(());
        }
        let failed = |e: &dyn std::fmt::Display| format!("library: {e}");
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(
            MANIFEST,
            options.compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(|e| failed(&e))?;
        serde_json::to_writer(
            &mut *zip,
            &serde_json::json!({ "version": VERSION, "assets": self.assets }),
        )
        .map_err(|e| failed(&e))?;
        for (sha256, size) in self.contents() {
            write_content(root, zip, sha256, size)?;
        }
        Ok(())
    }
}

/// Whether the store holds this content as its name says.
pub fn whole(root: &Path, sha256: &str, size: u64) -> bool {
    asset_store::path_of(root, sha256)
        .ok()
        .and_then(|path| asset_store::hash_of(&path, size).ok()?)
        .is_some_and(|found| found == sha256)
}

pub fn write_content<W: Write + Seek>(
    root: &Path,
    zip: &mut zip::ZipWriter<W>,
    sha256: &str,
    size: u64,
) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("library: {e}");
    let path = asset_store::path_of(root, sha256).map_err(|e| failed(&e))?;
    let mut file = std::fs::File::open(path).map_err(|e| failed(&e))?;
    // Pictures and videos are compressed already.
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(size >= u64::from(u32::MAX));
    zip.start_file(format!("{PREFIX}{sha256}"), options)
        .map_err(|e| failed(&e))?;
    if !asset_store::copy_checked(&mut file, zip, sha256).map_err(|e| failed(&e))? {
        return Err(format!("library: {sha256} changed while it was read"));
    }
    Ok(())
}

/// One's own files come back whatever the limits of the library: only the disk decides.
pub fn only_the_disk(limits: AssetLimits) -> AssetLimits {
    AssetLimits {
        file_mb: u32::MAX,
        scope_mb: u32::MAX,
        ..limits
    }
}

/// One content of the archive, checked against its name and the size announced for it.
pub fn receive<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    root: &Path,
    limits: AssetLimits,
    sha256: &str,
    size: u64,
) -> Result<Received, String> {
    let entry = archive
        .by_name(&format!("{PREFIX}{sha256}"))
        .map_err(|e| format!("The archive lacks a file of its library ({sha256}): {e}"))?;
    // One byte more than announced is enough to refuse.
    let received = Received::from_reader(root, limits, &mut entry.take(size.saturating_add(1)))
        .map_err(|e| format!("Library file {sha256}: {e}"))?;
    if received.size != size || received.sha256 != sha256 {
        return Err(format!(
            "Library file {sha256} is damaged in this archive. Nothing was changed"
        ));
    }
    Ok(received)
}

/// The library of an archive, its files received and checked, nothing changed yet.
#[derive(Default)]
pub struct LibraryImport {
    pub assets: Vec<Asset>,
    pub files: HashMap<String, Received>,
}

/// An archive without a library, an older one for instance, gives an empty one.
pub fn read<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    root: &Path,
    limits: AssetLimits,
) -> Result<LibraryImport, String> {
    let mut text = String::new();
    match archive.by_name(MANIFEST) {
        Ok(entry) => entry
            .take(MANIFEST_CAP + 1)
            .read_to_string(&mut text)
            .map_err(|e| format!("Failed to read {MANIFEST}: {e}"))?,
        Err(zip::result::ZipError::FileNotFound) => return Ok(LibraryImport::default()),
        Err(e) => return Err(format!("Failed to read {MANIFEST}: {e}")),
    };
    if text.len() as u64 > MANIFEST_CAP {
        return Err(format!("{MANIFEST} is over its {MANIFEST_CAP}-byte limit"));
    }
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| format!("Invalid {MANIFEST}: {e}"))?;
    if manifest.version > VERSION {
        return Err(format!(
            "This library was written by a newer Kronn (format {}, this one reads {VERSION})",
            manifest.version
        ));
    }
    let mut sizes: HashMap<&str, u64> = HashMap::new();
    for asset in &manifest.assets {
        if *sizes.entry(&asset.sha256).or_insert(asset.size) != asset.size {
            return Err(format!("{MANIFEST} gives two sizes for {}", asset.sha256));
        }
    }
    // One's own files come back whatever this library's limits: only the disk decides.
    let limits = only_the_disk(limits);
    let total = sizes
        .values()
        .fold(0u64, |sum, size| sum.saturating_add(*size));
    asset_store::check_space(root, total, limits).map_err(|e| e.to_string())?;
    let mut files = HashMap::new();
    for (sha256, size) in sizes {
        let received = receive(archive, root, limits, sha256, size)?;
        files.insert(sha256.to_string(), received);
    }
    Ok(LibraryImport {
        assets: manifest.assets,
        files,
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "library_archive_test.rs"]
mod library_archive_test;
