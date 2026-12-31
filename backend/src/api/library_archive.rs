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
    /// Rows left out: their bytes are missing or damaged on this disk.
    pub missing: usize,
}

impl LibraryExport {
    pub fn new(root: &Path, assets: Vec<Asset>) -> Self {
        let all = assets.len();
        // Read whole: one damaged file would make the import refuse the archive.
        let mut whole: HashMap<String, bool> = HashMap::new();
        let assets: Vec<Asset> = assets
            .into_iter()
            .filter(|asset| {
                *whole.entry(asset.sha256.clone()).or_insert_with(|| {
                    let read = || {
                        let path = asset_store::path_of(root, &asset.sha256)?;
                        let mut file = std::fs::File::open(path)?;
                        let same_size = file.metadata()?.len() == asset.size;
                        anyhow::Ok(
                            same_size
                                && asset_store::copy_checked(
                                    &mut file,
                                    &mut std::io::sink(),
                                    &asset.sha256,
                                )?,
                        )
                    };
                    read().unwrap_or(false)
                })
            })
            .collect();
        Self {
            missing: all - assets.len(),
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
            let path = asset_store::path_of(root, sha256).map_err(|e| failed(&e))?;
            let mut file = std::fs::File::open(path).map_err(|e| failed(&e))?;
            // Pictures and videos are compressed already.
            zip.start_file(
                format!("{PREFIX}{sha256}"),
                options
                    .compression_method(zip::CompressionMethod::Stored)
                    .large_file(size >= u64::from(u32::MAX)),
            )
            .map_err(|e| failed(&e))?;
            if !asset_store::copy_checked(&mut file, zip, sha256).map_err(|e| failed(&e))? {
                return Err(format!("library: {sha256} changed while it was read"));
            }
        }
        Ok(())
    }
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
    let limits = AssetLimits {
        file_mb: u32::MAX,
        scope_mb: u32::MAX,
        ..limits
    };
    let total = sizes
        .values()
        .fold(0u64, |sum, size| sum.saturating_add(*size));
    asset_store::check_space(root, total, limits).map_err(|e| e.to_string())?;
    let mut files = HashMap::new();
    for (sha256, size) in sizes {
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
