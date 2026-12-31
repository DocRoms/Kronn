//! The bytes of the library, on disk once per content (KT-2074).
//!
//! `<data>/assets/<first two of the hash>/<hash>`. A file is written aside and moved
//! into place, so a reader never sees half of one. The rows are in `db::assets`, whose
//! functions move and remove files on the one write connection: two of them never race.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::models::AssetLimits;

const INCOMING: &str = ".incoming";
/// Free space is asked again after this many bytes.
const SPACE_CHECK_EVERY: u64 = 4 * 1024 * 1024;
/// A file no row names is swept once this old: a younger one may be being added.
pub const ORPHAN_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Why the library does not take a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetRefusal {
    Empty,
    FileTooLarge { limit_mb: u32 },
    SpaceFull { used_mb: u64, limit_mb: u32 },
    DiskFull { min_free_mb: u32 },
}

impl std::fmt::Display for AssetRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the file is empty"),
            Self::FileTooLarge { limit_mb } => write!(
                f,
                "the file is larger than the library takes ({limit_mb} MB, set in Settings)"
            ),
            Self::SpaceFull { used_mb, limit_mb } => write!(
                f,
                "this space of the library is full: {used_mb} MB of {limit_mb} MB used. \
                 Nothing was removed; a person deletes files or raises the limit in Settings"
            ),
            Self::DiskFull { min_free_mb } => write!(
                f,
                "the disk would keep less than {min_free_mb} MB free (set in Settings)"
            ),
        }
    }
}

impl std::error::Error for AssetRefusal {}

/// Where the library lives.
pub fn root() -> Result<PathBuf> {
    Ok(crate::core::data_dir::config_dir()?.join("assets"))
}

fn is_hash(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The file of a content; an ill-formed hash names no path.
pub fn path_of(root: &Path, sha256: &str) -> Result<PathBuf> {
    anyhow::ensure!(is_hash(sha256), "not a content hash");
    Ok(root.join(&sha256[..2]).join(sha256))
}

/// Refuse what would leave the disk under the free space people asked to keep.
pub fn check_space(root: &Path, more: u64, limits: AssetLimits) -> Result<()> {
    // A file system that cannot answer does not block the library.
    let free = crate::core::disk_usage::available_bytes(root).unwrap_or(u64::MAX);
    if free < more.saturating_add(limits.min_free_bytes()) {
        return Err(AssetRefusal::DiskFull {
            min_free_mb: limits.min_free_mb,
        }
        .into());
    }
    Ok(())
}

/// A private file beside the library, removed when dropped; one a crash leaves is swept.
#[derive(Debug)]
pub struct WaitingFile {
    path: PathBuf,
}

impl WaitingFile {
    pub fn create(root: &Path) -> Result<(Self, std::fs::File)> {
        let dir = root.join(INCOMING);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
        let path = dir.join(uuid::Uuid::new_v4().to_string());
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        Ok((Self { path }, file))
    }

    pub fn reader(&self) -> std::io::Result<std::fs::File> {
        std::fs::File::open(&self.path)
    }
}

impl Drop for WaitingFile {
    fn drop(&mut self) {
        // Moved into place, there is nothing left here.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A file being received. Dropped unfinished, it leaves nothing behind.
pub struct Incoming {
    root: PathBuf,
    waiting: WaitingFile,
    file: std::fs::File,
    hash: Sha256,
    head: Vec<u8>,
    size: u64,
    unchecked: u64,
    limits: AssetLimits,
}

/// A file received whole, not yet in the library.
#[derive(Debug)]
pub struct Received {
    root: PathBuf,
    waiting: WaitingFile,
    pub sha256: String,
    pub size: u64,
    /// What its first bytes say it is, when they say it.
    pub recognised: Option<&'static str>,
    pub limits: AssetLimits,
}

impl Incoming {
    pub fn open(root: &Path, limits: AssetLimits) -> Result<Self> {
        let (waiting, file) = WaitingFile::create(root)?;
        let incoming = Self {
            root: root.to_path_buf(),
            waiting,
            file,
            hash: Sha256::new(),
            head: Vec::new(),
            size: 0,
            unchecked: 0,
            limits,
        };
        incoming.check_space(0)?;
        Ok(incoming)
    }

    fn check_space(&self, more: u64) -> Result<()> {
        check_space(&self.root, more, self.limits)
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let more = bytes.len() as u64;
        if self.size + more > self.limits.file_bytes() {
            return Err(AssetRefusal::FileTooLarge {
                limit_mb: self.limits.file_mb,
            }
            .into());
        }
        self.unchecked += more;
        if self.unchecked >= SPACE_CHECK_EVERY {
            self.check_space(more)?;
            self.unchecked = 0;
        }
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        if self.head.len() < 64 {
            let missing = 64 - self.head.len();
            self.head
                .extend_from_slice(&bytes[..bytes.len().min(missing)]);
        }
        self.size += more;
        Ok(())
    }

    pub fn finish(self) -> Result<Received> {
        if self.size == 0 {
            return Err(AssetRefusal::Empty.into());
        }
        self.check_space(0)?;
        self.file.sync_all()?;
        Ok(Received {
            root: self.root,
            waiting: self.waiting,
            sha256: hex(self.hash),
            size: self.size,
            recognised: recognise(&self.head),
            limits: self.limits,
        })
    }
}

impl Received {
    /// Everything a reader gives, through the same checks as an upload.
    pub fn from_reader(
        root: &Path,
        limits: AssetLimits,
        reader: &mut dyn std::io::Read,
    ) -> Result<Self> {
        let mut incoming = Incoming::open(root, limits)?;
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                return incoming.finish();
            }
            incoming.write(&buffer[..read])?;
        }
    }

    pub fn reader(&self) -> std::io::Result<std::fs::File> {
        self.waiting.reader()
    }

    /// Move the bytes to their place. They replace what is there: their hash was just
    /// computed, and a copy damaged on the disk keeps its size. Asked again for another
    /// space, there is nothing left to move.
    pub(crate) fn place(&self) -> Result<()> {
        let target = path_of(&self.root, &self.sha256)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::rename(&self.waiting.path, &target) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && target.is_file() => {
                Ok(())
            }
            moved => Ok(moved?),
        }
    }
}

/// Copy a content and say whether it is the one its name announces.
pub fn copy_checked(
    file: &mut std::fs::File,
    to: &mut dyn std::io::Write,
    sha256: &str,
) -> std::io::Result<bool> {
    Ok(copy_hashed(file, to)? == sha256)
}

fn copy_hashed(
    file: &mut dyn std::io::Read,
    to: &mut dyn std::io::Write,
) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex(hash));
        }
        hash.update(&buffer[..read]);
        to.write_all(&buffer[..read])?;
    }
}

/// The hash of a file that holds `size` bytes, read piece by piece. `None`: it holds
/// another number of them, and at most one more was read.
pub fn hash_of(path: &Path, size: u64) -> std::io::Result<Option<String>> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() != size {
        return Ok(None);
    }
    let mut bounded = std::io::Read::take(file, size.saturating_add(1));
    let hash = copy_hashed(&mut bounded, &mut std::io::sink())?;
    Ok((bounded.limit() == 1).then_some(hash))
}

fn hex(hash: Sha256) -> String {
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The type the first bytes prove. A name or a header sent with the file proves nothing.
pub fn recognise(head: &[u8]) -> Option<&'static str> {
    let at = |from: usize, mark: &[u8]| head.get(from..from + mark.len()) == Some(mark);
    if at(0, b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if at(0, b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Some("image/gif")
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some("image/webp")
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        Some("audio/wav")
    } else if at(4, b"ftyp") {
        Some(match head.get(8..12) {
            Some(b"avif") => "image/avif",
            Some(b"M4A ") => "audio/mp4",
            Some(b"qt  ") => "video/quicktime",
            Some(b"heic" | b"heix" | b"mif1") => return None,
            _ => "video/mp4",
        })
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        Some("video/webm")
    } else if at(0, b"OggS") {
        Some("audio/ogg")
    } else if at(0, b"fLaC") {
        Some("audio/flac")
    } else if at(0, b"ID3") || (head.len() > 1 && head[0] == 0xff && head[1] & 0xe6 == 0xe2) {
        Some("audio/mpeg")
    } else if at(0, b"glTF") {
        Some("model/gltf-binary")
    } else if at(0, b"%PDF-") {
        Some("application/pdf")
    } else {
        None
    }
}

/// Whether a browser may show it in place: pictures, sound and video only. A PDF, an
/// SVG, a page or an unknown type is always downloaded.
pub fn shown_in_place(media_type: &str) -> bool {
    matches!(
        media_type,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "video/mp4"
            | "video/quicktime"
            | "video/webm"
            | "audio/wav"
            | "audio/mp4"
            | "audio/ogg"
            | "audio/flac"
            | "audio/mpeg"
    )
}

/// Whether an export writes it in a project: media only, whose type its bytes proved.
pub fn placed_in_a_project(media_type: &str) -> bool {
    shown_in_place(media_type) || matches!(media_type, "model/gltf-binary" | "application/pdf")
}

/// The hashes of files older than `age`, and the abandoned uploads, which go at once.
pub fn old_files(root: &Path, age: std::time::Duration) -> Vec<String> {
    let old = |entry: &std::fs::DirEntry| {
        entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|elapsed| elapsed >= age)
    };
    let mut found = Vec::new();
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let incoming = dir.file_name() == INCOMING;
        for file in std::fs::read_dir(dir.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            if !old(&file) {
                continue;
            }
            let name = file.file_name().to_string_lossy().into_owned();
            if incoming {
                let _ = std::fs::remove_file(file.path());
            } else if is_hash(&name) {
                found.push(name);
            }
        }
    }
    found
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "asset_store_test.rs"]
mod asset_store_test;
