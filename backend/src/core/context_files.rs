//! Context file text extraction and prompt building.
//!
//! Extracts readable text from uploaded files (text, xlsx, docx, pptx, pdf)
//! and builds the `=== CONTEXT FILES ===` prompt section.

use anyhow::{bail, Result};

/// Max extracted text size (500KB) — applies to OFFICE docs whose binary is
/// converted to text inline. Plain files go to disk (no inline cap), see
/// `ExtractedContent::DiskFile`.
const MAX_EXTRACTED_SIZE: usize = 512_000;
/// How many bytes of a disk-backed file to surface as an inline PREVIEW in the
/// agent's context (the full file lives on disk; the agent reads it with its
/// tools). Small files (≤ this) are therefore fully visible inline.
const PREVIEW_BYTES: usize = 8 * 1024;
const NO_TEXT_PREVIEW: &str = "Binary or invalid text — no text preview. The original attachment is preserved; read its file path with an appropriate decoder.";
/// Office/binary docs that are converted to text inline (the raw binary is not
/// useful to read on disk; the extracted text is).
const OFFICE_DOC_EXTENSIONS: &[&str] = &["xlsx", "xls", "docx", "pptx", "pdf"];
/// Hard cap on the RAW bytes of an office doc before we hand it to a parser.
/// Bounds the work an untrusted spreadsheet/doc can force on the underlying
/// parsers. `calamine` now uses the patched `quick-xml` 0.42 line; this cap
/// remains useful defense in depth for parser CPU and memory consumption.
/// 10 MB is comfortably above any legitimate context spreadsheet.
const MAX_OFFICE_DOC_SIZE: usize = 10 * 1024 * 1024;
/// Max files that may be staged in a discussion composer at once. Files
/// already pinned to historical messages are durable attachments and must not
/// consume the staging budget forever.
pub const MAX_PENDING_FILES_PER_DISCUSSION: usize = 20;

/// Image extensions (saved to disk, referenced by path in prompt)
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tiff", "ico",
];

/// Text file extensions (stored as-is)
const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "md",
    "json",
    "csv",
    "yaml",
    "yml",
    "toml",
    "sql",
    "xml",
    "html",
    "htm",
    "css",
    "js",
    "ts",
    "jsx",
    "tsx",
    "py",
    "rs",
    "go",
    "java",
    "c",
    "cpp",
    "h",
    "hpp",
    "rb",
    "sh",
    "bash",
    "zsh",
    "fish",
    "log",
    "env",
    "ini",
    "cfg",
    "conf",
    "properties",
    "swift",
    "kt",
    "kts",
    "scala",
    "clj",
    "ex",
    "exs",
    "vue",
    "svelte",
    "astro",
    "php",
    "r",
    "jl",
    "lua",
    "tf",
    "hcl",
    "dockerfile",
    "makefile",
    "cmake",
    "gitignore",
    "editorconfig",
    "prettierrc",
    "eslintrc",
];

/// Result of processing an uploaded file.
pub enum ExtractedContent {
    /// Text content (office docs converted to text) — stored inline in the DB
    /// and injected into the agent's context. Capped at `MAX_EXTRACTED_SIZE`.
    Text(String),
    /// Image — saved to disk, agents reference by path.
    Image { data: Vec<u8>, ext: String },
    /// Any other file (text, code, log, HAR, JSON, …) — the RAW bytes are saved
    /// to disk and only a short `preview` goes into context. The agent reads /
    /// parses the full file with its tools (or loads it in a browser) — no
    /// whole-file token cost. No inline-size cap (bounded by the upload body
    /// limit). This is the "attach a file on disc, don't inline it" path.
    DiskFile { data: Vec<u8>, preview: String },
}

/// Check if a file is an image based on extension.
pub fn is_image(filename: &str) -> bool {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

/// Save image bytes to a target directory (project work_dir or temp).
/// Returns the absolute path of the saved file.
pub fn save_image_to_dir(
    dir: &std::path::Path,
    id: &str,
    filename: &str,
    _ext: &str,
    data: &[u8],
) -> Result<String> {
    // Save in .kronn/context-files/ within the target directory
    let ctx_dir = dir.join(".kronn").join("context-files");
    std::fs::create_dir_all(&ctx_dir)?;
    // Ensure .kronn/context-files/ is gitignored
    if let Some(dir_str) = dir.to_str() {
        crate::core::mcp_scanner::ensure_local_exclude(dir_str, ".kronn/context-files/");
    }
    // Use original filename for readability (agent sees a meaningful name)
    let safe_name = format!("{}_{}", &id[..8], filename.replace(['/', '\\', ' '], "_"));
    let path = ctx_dir.join(&safe_name);
    std::fs::write(&path, data)?;
    Ok(path.to_string_lossy().to_string())
}

/// Save arbitrary attachment bytes to the discussion's on-disk context-file
/// dir (same location/scheme as images — `.kronn/context-files/`). The agent
/// reads the file by the returned path. Generic over file type.
pub fn save_file_to_dir(
    dir: &std::path::Path,
    id: &str,
    filename: &str,
    data: &[u8],
) -> Result<String> {
    save_image_to_dir(dir, id, filename, "", data)
}

/// `save_file_to_dir`, falling back to the persistent config dir when `dir`
/// refuses the write.
pub fn save_file_to_dir_or_disk(
    dir: &std::path::Path,
    id: &str,
    filename: &str,
    data: &[u8],
) -> Result<String> {
    save_file_to_dir(dir, id, filename, data).or_else(|error| {
        save_file_to_disk(id, filename, data)
            .map_err(|fallback| anyhow::anyhow!("{error} / fallback: {fallback}"))
    })
}

/// Where a discussion keeps its attachments, and where its agent can read them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentDirs {
    /// The canonical copy the UI serves: the project's main checkout, which no
    /// worktree removal deletes, else Kronn's data dir.
    pub durable: std::path::PathBuf,
    /// The agent's worktree when it differs from `durable`: it gets a mirror it
    /// can open. A project-less discussion's folder is mirrored at prompt time.
    pub agent: Option<std::path::PathBuf>,
}

/// `AttachmentDirs` from the discussion's recorded paths; `fallback` is the
/// durable dir without a project.
pub(crate) fn attachment_dirs_for(
    workspace_path: Option<&str>,
    project_path: Option<&str>,
    fallback: std::path::PathBuf,
) -> AttachmentDirs {
    let project = project_path
        .filter(|path| !path.is_empty())
        .and_then(|project| crate::agents::runner::resolve_agent_work_dir(None, project).ok());
    let Some(project) = project else {
        return AttachmentDirs {
            durable: fallback,
            agent: None,
        };
    };
    let agent = workspace_path
        .filter(|path| !path.is_empty())
        .and_then(|workspace| {
            crate::agents::runner::resolve_agent_work_dir(Some(workspace), "").ok()
        })
        .filter(|workspace| *workspace != project);
    AttachmentDirs {
        durable: project,
        agent,
    }
}

/// `attachment_dirs_for` read from the discussion. Without a project the
/// durable copy goes to the persistent data dir: the system temp dir is wiped
/// on every Docker restart.
pub async fn discussion_attachment_dirs(
    db: &crate::db::Database,
    discussion_id: &str,
) -> AttachmentDirs {
    let did = discussion_id.to_string();
    let paths = db
        .with_read_conn(move |conn| {
            use rusqlite::OptionalExtension;
            Ok(conn
                .query_row(
                    "SELECT d.workspace_path, p.path FROM discussions d
                     LEFT JOIN projects p ON p.id = d.project_id WHERE d.id = ?1",
                    rusqlite::params![did],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                        ))
                    },
                )
                .optional()?)
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let fallback = crate::core::config::config_dir().unwrap_or_else(|_| std::env::temp_dir());
    attachment_dirs_for(paths.0.as_deref(), paths.1.as_deref(), fallback)
}

/// Where `canonical` is mirrored inside `work_dir`; `None` when it already
/// sits there.
pub fn mirror_path_for(
    canonical: &std::path::Path,
    work_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let inside = |dir: &std::path::Path| {
        canonical.starts_with(dir)
            || std::fs::canonicalize(dir).is_ok_and(|dir| {
                std::fs::canonicalize(canonical).is_ok_and(|file| file.starts_with(dir))
            })
    };
    if inside(work_dir) {
        return None;
    }
    Some(
        work_dir
            .join(".kronn")
            .join("context-files")
            .join(canonical.file_name()?),
    )
}

/// The path the agent should open for `canonical` from `work_dir`: the file
/// itself when it sits there, else a git-excluded mirror under
/// `<work_dir>/.kronn/context-files/`. A failed mirror is logged and the
/// canonical path returned, never an error.
pub fn agent_readable_path(canonical: &str, work_dir: &std::path::Path) -> String {
    let source = std::path::Path::new(canonical);
    let Some(mirror) = mirror_path_for(source, work_dir) else {
        return canonical.to_string();
    };
    let copied = (|| -> std::io::Result<()> {
        // Attachments are immutable under their unique name: same size = done.
        let len = std::fs::metadata(source)?.len();
        let exclude = || {
            if let Some(work_dir) = work_dir.to_str() {
                crate::core::mcp_scanner::ensure_local_exclude(work_dir, ".kronn/context-files/");
            }
        };
        // KT-2131 — the work dir may be a worker's: never written through a link.
        #[cfg(unix)]
        {
            let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
            let name = mirror.file_name().ok_or_else(missing)?;
            let dir = crate::core::rooted_fd::Dir::open_path(
                work_dir,
                std::path::Path::new(".kronn/context-files"),
                true,
            )?
            .ok_or_else(missing)?;
            if let Ok(Some(current)) = dir.open_regular(name) {
                if current.metadata().is_ok_and(|meta| meta.len() == len) {
                    return Ok(());
                }
            }
            exclude();
            dir.write_from(name, &mut std::fs::File::open(source)?)
        }
        #[cfg(not(unix))]
        {
            if std::fs::metadata(&mirror).is_ok_and(|meta| meta.len() == len) {
                return Ok(());
            }
            if let Some(dir) = mirror.parent() {
                std::fs::create_dir_all(dir)?;
            }
            exclude();
            std::fs::copy(source, &mirror).map(|_| ())
        }
    })();
    match copied {
        Ok(()) => mirror.to_string_lossy().into_owned(),
        Err(error) => {
            tracing::warn!(canonical, mirror = %mirror.display(), %error, "attachment mirror not written");
            canonical.to_string()
        }
    }
}

/// Fallback save (persistent config dir) when no project work_dir resolves —
/// keeps the original filename so the agent sees a meaningful path.
pub fn save_file_to_disk(id: &str, filename: &str, data: &[u8]) -> Result<String> {
    let dir = crate::core::config::config_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("/tmp"))
        .join("context-files");
    std::fs::create_dir_all(&dir)?;
    let safe_name = format!("{}_{}", &id[..8], filename.replace(['/', '\\', ' '], "_"));
    let path = dir.join(&safe_name);
    std::fs::write(&path, data)?;
    Ok(path.to_string_lossy().to_string())
}

/// A peer's attachment written to a staging file in its discussion's own
/// directory, published under its full file id only once authorized. The
/// staging file is removed when the value is dropped unpublished.
#[derive(Debug)]
pub struct StagedFile {
    staging: std::path::PathBuf,
    target: std::path::PathBuf,
}

impl StagedFile {
    /// Atomically move the bytes to their final name; never overwrites.
    pub fn publish(self) -> Result<String> {
        if self.target.exists() {
            bail!("{} already exists", self.target.display());
        }
        std::fs::rename(&self.staging, &self.target)?;
        Ok(self.target.to_string_lossy().to_string())
    }

    pub fn target(&self) -> &std::path::Path {
        &self.target
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.staging);
    }
}

/// An id a peer sent, usable as one path component.
fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `<file id>_<sanitized name>`: the full id keeps names collision-free.
pub(crate) fn federated_file_name(file_id: &str, filename: &str) -> Result<String> {
    if !safe_component(file_id) {
        bail!("invalid file id");
    }
    let name: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_start_matches('.')
        .chars()
        .take(100)
        .collect();
    let name = if name.is_empty() {
        "file".to_string()
    } else {
        name
    };
    Ok(format!("{file_id}_{name}"))
}

/// Stage a peer's attachment under `<base>/federated/<discussion id>/`.
pub fn stage_federated_file_in(
    base: &std::path::Path,
    discussion_id: &str,
    file_id: &str,
    filename: &str,
    data: &[u8],
) -> Result<StagedFile> {
    if !safe_component(discussion_id) {
        bail!("invalid discussion id");
    }
    let dir = base.join("federated").join(discussion_id);
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(federated_file_name(file_id, filename)?);
    let staged = StagedFile {
        staging: dir.join(format!(".staging-{}", uuid::Uuid::new_v4())),
        target,
    };
    std::fs::write(&staged.staging, data)?;
    Ok(staged)
}

/// `stage_federated_file_in` under the persistent context-file store.
pub fn stage_federated_file(
    discussion_id: &str,
    file_id: &str,
    filename: &str,
    data: &[u8],
) -> Result<StagedFile> {
    let base = crate::core::config::config_dir()?.join("context-files");
    stage_federated_file_in(&base, discussion_id, file_id, filename, data)
}

/// Save image bytes to disk. Returns the absolute path.
/// Fallback when no project work_dir is available.
pub fn save_image_to_disk(id: &str, ext: &str, data: &[u8]) -> Result<String> {
    let dir = crate::core::config::config_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("/tmp"))
        .join("context-files");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.{}", id, ext));
    std::fs::write(&path, data)?;
    Ok(path.to_string_lossy().to_string())
}

/// Delete an image file from disk.
pub fn delete_image_from_disk(disk_path: &str) {
    let _ = std::fs::remove_file(disk_path);
}

/// Extract content from a file's raw bytes.
/// Returns Text for documents, Image for images, error for unsupported.
pub fn extract_content(filename: &str, data: &[u8]) -> Result<ExtractedContent> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();

    if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        if data.len() > 10 * 1024 * 1024 {
            bail!(
                "Image exceeds 10MB limit ({} MB)",
                data.len() / (1024 * 1024)
            );
        }
        return Ok(ExtractedContent::Image {
            data: data.to_vec(),
            ext,
        });
    }

    if data.is_empty() {
        bail!("File is empty");
    }

    // Office/binary docs → convert to text inline (the raw binary isn't useful
    // to read on disk; the extracted text is). Keeps the inline-size cap.
    if OFFICE_DOC_EXTENSIONS.contains(&ext.as_str()) {
        // Bound the raw input BEFORE parsing — a maliciously-crafted xlsx/doc
        // could otherwise drive the XML parser into a DoS (see
        // MAX_OFFICE_DOC_SIZE). Reject oversized docs up front.
        if data.len() > MAX_OFFICE_DOC_SIZE {
            bail!(
                "Document exceeds {}MB limit ({} MB)",
                MAX_OFFICE_DOC_SIZE / (1024 * 1024),
                data.len() / (1024 * 1024)
            );
        }
        let text = extract_text(filename, data)?;
        return Ok(ExtractedContent::Text(text));
    }

    // Everything else (text, code, logs, HAR, JSON, NDJSON, …) → save the RAW
    // file to disk and surface only a short preview in context. The agent reads
    // the full file with its tools — no whole-file token cost, no 500KB cap.
    let preview = attachment_preview(data);
    if preview == NO_TEXT_PREVIEW {
        tracing::warn!(
            "Attachment preview omitted: binary or invalid text; original bytes preserved"
        );
    }
    Ok(ExtractedContent::DiskFile {
        data: data.to_vec(),
        preview,
    })
}

fn attachment_preview(data: &[u8]) -> String {
    let prefix = &data[..data.len().min(PREVIEW_BYTES)];
    if prefix.starts_with(&[0xff, 0xfe, 0, 0]) || prefix.starts_with(&[0, 0, 0xfe, 0xff]) {
        return NO_TEXT_PREVIEW.into();
    }
    let mut text = if prefix.starts_with(&[0xff, 0xfe]) || prefix.starts_with(&[0xfe, 0xff]) {
        let little_endian = prefix[0] == 0xff;
        let payload = &prefix[2..];
        if !payload.len().is_multiple_of(2) {
            return NO_TEXT_PREVIEW.into();
        }
        let mut units: Vec<_> = payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if little_endian {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        // A bounded preview can end halfway through a valid surrogate pair.
        if data.len() > prefix.len()
            && units
                .last()
                .is_some_and(|unit| (0xd800..=0xdbff).contains(unit))
        {
            units.pop();
        }
        match String::from_utf16(&units) {
            Ok(text) => text,
            Err(_) => return NO_TEXT_PREVIEW.into(),
        }
    } else {
        match std::str::from_utf8(prefix) {
            Ok(text) => text.to_string(),
            Err(error) if error.error_len().is_none() && data.len() > prefix.len() => {
                String::from_utf8_lossy(&prefix[..error.valid_up_to()]).into_owned()
            }
            Err(_) => return NO_TEXT_PREVIEW.into(),
        }
    };
    if text.contains('\0') {
        return NO_TEXT_PREVIEW.into();
    }
    let mut end = text.len().min(PREVIEW_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

/// Execution-only projection: keep stored history untouched and byte budgets
/// stable, but separate words around NUL instead of joining them by deletion.
pub fn nul_safe_prompt(text: String) -> String {
    if text.contains('\0') {
        text.replace('\0', " ")
    } else {
        text
    }
}

/// Extract text content from a file's raw bytes.
/// Returns the extracted text or an error for unsupported/binary files.
pub(crate) fn extract_text(filename: &str, data: &[u8]) -> Result<String> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();

    // Also match extensionless files by known names
    let basename = filename
        .rsplit('/')
        .next()
        .and_then(|n| n.rsplit('\\').next())
        .unwrap_or(filename)
        .to_lowercase();

    let text = if TEXT_EXTENSIONS.contains(&ext.as_str())
        || TEXT_EXTENSIONS.contains(&basename.as_str())
    {
        String::from_utf8(data.to_vec())
            .map_err(|_| anyhow::anyhow!("File is not valid UTF-8 text"))?
    } else if ext == "xlsx" || ext == "xls" {
        extract_xlsx(data)?
    } else if ext == "docx" {
        extract_docx(data)?
    } else if ext == "pptx" {
        extract_pptx(data)?
    } else if ext == "pdf" {
        extract_pdf(data)?
    } else {
        bail!("Unsupported file type: .{ext}. Supported: text files, xlsx, docx, pptx, pdf.");
    };

    if text.len() > MAX_EXTRACTED_SIZE {
        bail!(
            "Extracted text exceeds 500KB limit ({} KB)",
            text.len() / 1024
        );
    }

    if text.trim().is_empty() {
        bail!("File appears to be empty after extraction");
    }

    Ok(text)
}

/// Extract text from xlsx/xls using calamine
fn extract_xlsx(data: &[u8]) -> Result<String> {
    use calamine::{Data, Reader, Xlsx};
    use std::io::Cursor;

    let cursor = Cursor::new(data);
    let mut workbook: Xlsx<_> =
        Xlsx::new(cursor).map_err(|e| anyhow::anyhow!("Failed to open spreadsheet: {e}"))?;

    let mut output = String::new();
    let sheet_names: Vec<String> = workbook.sheet_names().to_vec();

    for name in &sheet_names {
        if let Ok(range) = workbook.worksheet_range(name) {
            if sheet_names.len() > 1 {
                output.push_str(&format!("--- Sheet: {} ---\n", name));
            }
            for row in range.rows() {
                let cells: Vec<String> = row
                    .iter()
                    .map(|cell| match cell {
                        Data::Empty => String::new(),
                        Data::String(s) => s.clone(),
                        Data::Float(f) => format!("{f}"),
                        Data::Int(i) => format!("{i}"),
                        Data::Bool(b) => format!("{b}"),
                        Data::Error(e) => format!("#{e:?}"),
                        Data::DateTime(dt) => format!("{dt}"),
                        Data::DateTimeIso(s) => s.clone(),
                        Data::DurationIso(s) => s.clone(),
                    })
                    .collect();
                output.push_str(&cells.join(","));
                output.push('\n');
            }
            output.push('\n');
        }
    }

    Ok(output)
}

/// Extract text from docx (Office Open XML — zip with word/document.xml)
fn extract_docx(data: &[u8]) -> Result<String> {
    use std::io::Cursor;

    let cursor = Cursor::new(data);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| anyhow::anyhow!("Failed to open docx: {e}"))?;

    let mut xml = String::new();
    if let Ok(mut file) = archive.by_name("word/document.xml") {
        use std::io::Read;
        file.read_to_string(&mut xml)
            .map_err(|e| anyhow::anyhow!("Failed to read document.xml: {e}"))?;
    } else {
        bail!("No word/document.xml found in docx");
    }

    // Simple XML text extraction: get content of <w:t> tags, newline at </w:p>
    let mut output = String::new();
    let mut in_text = false;
    let mut chars = xml.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            for tc in chars.by_ref() {
                if tc == '>' {
                    break;
                }
                tag.push(tc);
            }
            if tag.starts_with("w:t") && !tag.starts_with("w:tbl") {
                in_text = true;
            } else if tag == "/w:t" {
                in_text = false;
                output.push(' ');
            } else if tag == "/w:p" {
                output.push('\n');
            }
        } else if in_text {
            output.push(ch);
        }
    }

    Ok(output)
}

/// Extract text from pptx (Office Open XML — zip with ppt/slides/slideN.xml)
fn extract_pptx(data: &[u8]) -> Result<String> {
    use std::io::{Cursor, Read};

    let cursor = Cursor::new(data);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| anyhow::anyhow!("Failed to open pptx: {e}"))?;

    let mut output = String::new();
    let mut slide_names: Vec<String> = Vec::new();

    for i in 0..archive.len() {
        if let Ok(file) = archive.by_index(i) {
            // zip 9 refuses an unsafe entry name: such an entry is not a slide.
            let Ok(name) = file.name().map(|name| name.to_string()) else {
                continue;
            };
            if name.starts_with("ppt/slides/slide") && name.ends_with(".xml") {
                slide_names.push(name);
            }
        }
    }
    slide_names.sort();

    for (idx, name) in slide_names.iter().enumerate() {
        if let Ok(mut file) = archive.by_name(name) {
            let mut xml = String::new();
            file.read_to_string(&mut xml)?;

            output.push_str(&format!("--- Slide {} ---\n", idx + 1));

            // Extract <a:t> text elements
            let mut in_text = false;
            let mut chars = xml.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '<' {
                    let mut tag = String::new();
                    for tc in chars.by_ref() {
                        if tc == '>' {
                            break;
                        }
                        tag.push(tc);
                    }
                    if tag.starts_with("a:t") && !tag.contains('/') {
                        in_text = true;
                    } else if tag == "/a:t" {
                        in_text = false;
                        output.push(' ');
                    } else if tag == "/a:p" {
                        output.push('\n');
                    }
                } else if in_text {
                    output.push(ch);
                }
            }
            output.push('\n');
        }
    }

    Ok(output)
}

/// Extract text from PDF
fn extract_pdf(data: &[u8]) -> Result<String> {
    pdf_extract::extract_text_from_mem(data)
        .map_err(|e| anyhow::anyhow!("PDF extraction failed: {e}"))
}

/// Suggest skill IDs based on file extension.
pub fn suggest_skills(filename: &str) -> Vec<String> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "rs" => vec!["rust".into()],
        "ts" | "tsx" | "js" | "jsx" | "vue" | "svelte" => vec!["frontend".into()],
        "py" => vec!["python".into()],
        "sql" => vec!["sql".into()],
        "go" => vec!["golang".into()],
        "java" | "kt" | "kts" => vec!["java".into()],
        "swift" => vec!["swift".into()],
        "rb" => vec!["ruby".into()],
        "php" => vec!["php".into()],
        _ => vec![],
    }
}

pub use crate::db::discussions::ContextEntry;

/// Build the `=== CONTEXT FILES ===` prompt section.
/// Text files: inline content. Images: reference path for agent to read.
pub fn build_context_prompt(files: &[ContextEntry]) -> String {
    if files.is_empty() {
        return String::new();
    }

    let mut parts = Vec::new();
    for entry in files {
        let text = if entry.text.contains('\0') {
            if entry.disk_path.is_some() {
                NO_TEXT_PREVIEW
            } else {
                "Invalid stored text — no text preview. Ask the user to reattach this file in a supported text encoding."
            }
        } else {
            &entry.text
        };
        match entry.disk_path {
            Some(ref path) if is_image(&entry.filename) => {
                // Image: instruct the agent to read it with its vision/file tool
                parts.push(format!(
                    "--- {} (image) ---\nIMPORTANT: This is an image file attached by the user. You MUST read and analyze it using your file reading tool.\nFile path: {}\nDo NOT describe the image without reading it first.",
                    entry.filename, path
                ));
            }
            Some(ref path) => {
                // File on disk: surface only the preview + the path. The agent
                // reads/parses the FULL file with its tools (Read/grep/jq, or a
                // headless browser) — the whole file is NOT inlined, so a large
                // attachment (e.g. a 5MB HAR) costs no context tokens here.
                parts.push(format!(
                    "--- {} (file on disk) ---\nThis file is attached on disk and NOT fully inlined (to save context). Read or parse the FULL file with your file tools at:\n{}\n\nPreview (first {} chars — read the path above for the rest):\n{}",
                    entry.filename, path, text.chars().count(), text
                ));
            }
            None => {
                parts.push(format!("--- {} ---\n{}", entry.filename, text));
            }
        }
    }
    nul_safe_prompt(parts.join("\n\n"))
}

/// Detect MIME type from extension (simple mapping for display).
pub fn mime_from_extension(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "txt" | "md" | "log" => "text/plain",
        "json" => "application/json",
        "csv" => "text/csv",
        "xml" | "html" | "htm" => "text/html",
        "yaml" | "yml" => "text/yaml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "xlsx" | "xls" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        // Images — these MUST be real types, not text/plain: the
        // context-file content route serves these bytes for in-bubble
        // thumbnails (0.8.8), and the browser renders by Content-Type.
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        // Video and audio, for the same reason as images: a generated clip
        // served as `text/plain` cannot be played by a browser, and a check
        // that reads the recorded type sees a text file where a video is.
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "text/plain",
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn extract_text_plain() {
        let text = extract_text("hello.txt", b"Hello world").unwrap();
        assert_eq!(text, "Hello world");
    }

    #[test]
    fn extract_text_csv() {
        let text = extract_text("data.csv", b"a,b,c\n1,2,3").unwrap();
        assert_eq!(text, "a,b,c\n1,2,3");
    }

    #[test]
    fn extract_text_code_file() {
        let text = extract_text("main.rs", b"fn main() {}").unwrap();
        assert_eq!(text, "fn main() {}");
    }

    #[test]
    fn extract_text_unsupported() {
        let result = extract_text("image.png", b"\x89PNG\r\n");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Unsupported"));
    }

    #[test]
    fn extract_text_non_utf8() {
        let result = extract_text("bad.txt", &[0xFF, 0xFE, 0x00, 0x01]);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("UTF-8"));
    }

    #[test]
    fn extract_text_empty_file() {
        let result = extract_text("empty.txt", b"   ");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[test]
    fn build_context_prompt_empty() {
        assert_eq!(build_context_prompt(&[]), "");
    }

    #[test]
    fn build_context_prompt_single() {
        let files = vec![ContextEntry {
            id: String::new(),
            filename: "test.sql".into(),
            text: "SELECT 1".into(),
            disk_path: None,
        }];
        let prompt = build_context_prompt(&files);
        assert!(prompt.contains("--- test.sql ---"));
        assert!(prompt.contains("SELECT 1"));
    }

    #[test]
    fn build_context_prompt_multiple() {
        let files = vec![
            ContextEntry {
                id: String::new(),
                filename: "a.txt".into(),
                text: "AAA".into(),
                disk_path: None,
            },
            ContextEntry {
                id: String::new(),
                filename: "b.txt".into(),
                text: "BBB".into(),
                disk_path: None,
            },
        ];
        let prompt = build_context_prompt(&files);
        assert!(prompt.contains("--- a.txt ---"));
        assert!(prompt.contains("--- b.txt ---"));
        assert!(prompt.contains("AAA"));
        assert!(prompt.contains("BBB"));
    }

    #[test]
    fn build_context_prompt_with_image() {
        let files = vec![
            ContextEntry {
                id: String::new(),
                filename: "data.csv".into(),
                text: "a,b\n1,2".into(),
                disk_path: None,
            },
            ContextEntry {
                id: String::new(),
                filename: "screenshot.png".into(),
                text: "[Image: screenshot.png]".into(),
                disk_path: Some("/tmp/abc.png".into()),
            },
        ];
        let prompt = build_context_prompt(&files);
        assert!(prompt.contains("data.csv"));
        assert!(prompt.contains("a,b"));
        assert!(prompt.contains("screenshot.png"));
        assert!(prompt.contains("/tmp/abc.png"));
    }

    #[test]
    fn build_context_prompt_disk_file_is_reference_not_inline() {
        // A non-image file with a disk_path → referenced by path + preview,
        // NOT treated as an image, NOT fully inlined.
        let files = vec![ContextEntry {
            id: String::new(),
            filename: "trace.har".into(),
            text: "{\"log\":{\"entries\":[".into(), // the preview, not the whole file
            disk_path: Some("/work/.kronn/context-files/ab_trace.har".into()),
        }];
        let prompt = build_context_prompt(&files);
        assert!(prompt.contains("file on disk"), "got: {prompt}");
        assert!(prompt.contains("/work/.kronn/context-files/ab_trace.har"));
        assert!(prompt.contains("Preview"));
        assert!(
            !prompt.contains("image"),
            "a .har must not be described as an image"
        );
    }

    #[test]
    fn extract_content_routes_har_to_disk_with_preview() {
        let body = b"{\"log\":{\"version\":\"1.2\",\"entries\":[]}}";
        match extract_content("session.har", body).unwrap() {
            ExtractedContent::DiskFile { data, preview } => {
                assert_eq!(data, body, "raw bytes preserved for disk write");
                assert!(preview.contains("\"log\""));
            }
            _ => panic!("a .har must route to DiskFile, not Text/Image"),
        }
    }

    #[test]
    fn extract_content_large_text_not_rejected_goes_to_disk() {
        // 5MB of text would have tripped the old 500KB inline cap; now it just
        // goes to disk with a bounded preview.
        let big = vec![b'x'; 5 * 1024 * 1024];
        match extract_content("huge.log", &big).unwrap() {
            ExtractedContent::DiskFile { data, preview } => {
                assert_eq!(data.len(), big.len());
                assert_eq!(
                    preview.len(),
                    PREVIEW_BYTES,
                    "preview bounded to PREVIEW_BYTES"
                );
            }
            _ => panic!("large text must route to DiskFile"),
        }
    }

    #[test]
    fn extract_content_small_text_preview_is_full_content() {
        match extract_content("notes.txt", b"short note").unwrap() {
            ExtractedContent::DiskFile { preview, .. } => assert_eq!(preview, "short note"),
            _ => panic!("expected DiskFile"),
        }
    }

    fn disk_preview(bytes: &[u8]) -> String {
        match extract_content("fixture.json", bytes).unwrap() {
            ExtractedContent::DiskFile { data, preview } => {
                assert_eq!(
                    data, bytes,
                    "preview conversion must preserve original bytes"
                );
                preview
            }
            _ => panic!("expected a disk-backed file"),
        }
    }

    #[test]
    fn kt633_utf16_bom_previews_decode_both_byte_orders_without_changing_files() {
        let text = "{\"hello\":\"été 中文 😀\"}";
        for little_endian in [true, false] {
            let mut bytes = if little_endian {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for unit in text.encode_utf16() {
                bytes.extend(if little_endian {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            assert_eq!(disk_preview(&bytes), text);
        }
    }

    #[test]
    fn kt633_binary_and_bomless_nul_previews_are_explicitly_unavailable() {
        for bytes in [vec![0; 100], vec![0xff, 0x80, 0x01], b"{\0\"\0x\0".to_vec()] {
            let preview = disk_preview(&bytes);
            assert!(!preview.contains('\0'));
            assert!(preview.contains("no text preview"), "{preview:?}");
        }
    }

    #[test]
    fn kt633_utf8_preview_cut_does_not_invent_a_replacement_character() {
        let text = format!("{}😀rest", "x".repeat(PREVIEW_BYTES - 1));
        let preview = disk_preview(text.as_bytes());
        assert_eq!(preview, "x".repeat(PREVIEW_BYTES - 1));
        assert!(preview.len() <= PREVIEW_BYTES);
    }

    #[test]
    fn kt633_utf16_preview_is_bounded_in_decoded_bytes_and_handles_a_split_surrogate() {
        let text = format!("{}😀rest", "a".repeat((PREVIEW_BYTES - 2) / 2 - 1));
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(
            disk_preview(&bytes),
            "a".repeat((PREVIEW_BYTES - 2) / 2 - 1)
        );

        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(
            "界"
                .repeat(PREVIEW_BYTES)
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let preview = disk_preview(&bytes);
        assert!(preview.len() <= PREVIEW_BYTES);
        assert!(preview.chars().all(|c| c == '界'));
    }

    #[test]
    fn kt633_malformed_utf16_and_utf32_are_not_misrepresented_as_text() {
        for bytes in [
            vec![0xff, 0xfe, 0x00, 0xd8],
            vec![0xff, 0xfe, 0x7b],
            vec![0xff, 0xfe, 0, 0, 0x7b, 0, 0, 0],
            vec![0, 0, 0xfe, 0xff],
        ] {
            assert!(disk_preview(&bytes).contains("no text preview"));
        }
    }

    #[test]
    fn kt633_legacy_context_is_safe_without_mutating_stored_text() {
        for disk_path in [Some("/tmp/legacy.json".to_string()), None] {
            let entries = vec![ContextEntry {
                id: String::new(),
                filename: "legacy\0.json".into(),
                text: "x\0y".into(),
                disk_path,
            }];
            let prompt = build_context_prompt(&entries);
            assert!(!prompt.contains('\0'), "{prompt:?}");
            assert!(prompt.contains("no text preview"));
            assert_eq!(entries[0].text, "x\0y");
            if entries[0].disk_path.is_none() {
                assert!(prompt.contains("reattach"));
                assert!(!prompt.contains("read its file path"));
            }
        }
    }

    #[test]
    fn kt633_execution_projection_preserves_byte_budget_unicode_and_word_boundaries() {
        for text in [
            "été 中文 😀\r\n\t".to_string(),
            "hello\0world".repeat(PREVIEW_BYTES),
        ] {
            let original = text.clone();
            let safe = nul_safe_prompt(text);
            assert_eq!(safe.len(), original.len());
            assert_eq!(safe, original.replace('\0', " "));
            assert!(std::ffi::CString::new(safe).is_ok());
        }
        let entries = [ContextEntry {
            id: String::new(),
            filename: "legacy\0.png".into(),
            text: String::new(),
            disk_path: Some("/tmp/legacy\0.png".into()),
        }];
        let prompt = build_context_prompt(&entries);
        assert!(std::ffi::CString::new(prompt).is_ok());
        assert_eq!(entries[0].disk_path.as_deref(), Some("/tmp/legacy\0.png"));
    }

    #[test]
    fn kt633_preview_caption_counts_characters_not_utf8_bytes() {
        let prompt = build_context_prompt(&[ContextEntry {
            id: String::new(),
            filename: "unicode.txt".into(),
            text: "été😀".into(),
            disk_path: Some("/tmp/unicode.txt".into()),
        }]);
        assert!(prompt.contains("first 4 chars"), "{prompt}");
        assert!(prompt.contains("été😀"));
    }

    #[test]
    fn mime_from_extension_maps_video_and_audio_not_text() {
        // A generated clip served as `text/plain` cannot be played by a
        // browser, and a server-side check that reads the recorded type sees a
        // text file where a video is — which is how "keep the last frame"
        // refused a real clip.
        assert_eq!(mime_from_extension("seedance.mp4"), "video/mp4");
        assert_eq!(mime_from_extension("clip.webm"), "video/webm");
        assert_eq!(mime_from_extension("clip.MOV"), "video/quicktime");
        assert_eq!(mime_from_extension("voice.mp3"), "audio/mpeg");
        assert_eq!(mime_from_extension("voice.wav"), "audio/wav");
        // Unknown extensions still fall back, deliberately.
        assert_eq!(mime_from_extension("notes.unknownext"), "text/plain");
    }

    #[test]
    fn mime_from_extension_maps_images_not_text() {
        // Regression: images must NOT fall through to text/plain, or the
        // content route serves them so the browser renders bytes as text.
        assert_eq!(mime_from_extension("a.png"), "image/png");
        assert_eq!(mime_from_extension("Photo.JPG"), "image/jpeg");
        assert_eq!(mime_from_extension("x.jpeg"), "image/jpeg");
        assert_eq!(mime_from_extension("anim.gif"), "image/gif");
        assert_eq!(mime_from_extension("p.webp"), "image/webp");
        assert_eq!(mime_from_extension("logo.svg"), "image/svg+xml");
        // Non-images keep their mapping.
        assert_eq!(mime_from_extension("notes.txt"), "text/plain");
        assert_eq!(mime_from_extension("data.csv"), "text/csv");
    }

    #[test]
    fn is_image_detection() {
        assert!(is_image("photo.png"));
        assert!(is_image("CHART.JPG"));
        assert!(is_image("icon.webp"));
        assert!(is_image("diagram.svg"));
        assert!(!is_image("data.csv"));
        assert!(!is_image("notes.txt"));
        assert!(!is_image("report.pdf"));
    }

    #[test]
    fn extract_content_image() {
        let result = extract_content("test.png", b"\x89PNG fake image data").unwrap();
        assert!(matches!(result, ExtractedContent::Image { .. }));
    }

    #[test]
    fn extract_content_text() {
        // Plain text now routes to disk (raw file + preview), not inline Text.
        // Inline `Text` is reserved for office docs converted from binary.
        let result = extract_content("hello.txt", b"Hello").unwrap();
        assert!(matches!(result, ExtractedContent::DiskFile { .. }));
    }

    #[test]
    fn suggest_skills_rust() {
        assert_eq!(suggest_skills("main.rs"), vec!["rust"]);
    }

    #[test]
    fn suggest_skills_typescript() {
        assert!(suggest_skills("App.tsx").contains(&"frontend".into()));
    }

    #[test]
    fn suggest_skills_unknown() {
        assert!(suggest_skills("notes.txt").is_empty());
    }

    #[test]
    fn mime_detection() {
        assert_eq!(
            mime_from_extension("data.xlsx"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(mime_from_extension("doc.pdf"), "application/pdf");
        assert_eq!(mime_from_extension("pack.ZIP"), "application/zip");
        assert_eq!(mime_from_extension("readme.md"), "text/plain");
    }

    #[test]
    fn extensionless_files_detected() {
        // Dockerfile, Makefile etc. should be treated as text
        let text = extract_text("Makefile", b"all: build").unwrap();
        assert_eq!(text, "all: build");
    }

    #[test]
    fn extract_text_oversized_text_rejected() {
        // Text bigger than 500KB must trip the MAX_EXTRACTED_SIZE guard.
        let big = vec![b'a'; MAX_EXTRACTED_SIZE + 16];
        let result = extract_text("huge.txt", &big);
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("500KB"),
            "expected 500KB limit error, got {err}"
        );
    }

    #[test]
    fn extract_content_image_oversized_rejected() {
        // 11 MB fake-PNG payload — image branch caps at 10 MB.
        let big = vec![0u8; 11 * 1024 * 1024];
        let err = match extract_content("huge.png", &big) {
            Ok(_) => panic!("11 MB image should be rejected"),
            Err(e) => format!("{e}"),
        };
        assert!(err.contains("10MB"), "expected 10MB limit error, got {err}");
    }

    #[test]
    fn extract_content_image_just_under_limit_ok() {
        // Right under 10 MB stays accepted (boundary check).
        let data = vec![0u8; 10 * 1024 * 1024 - 10];
        let out = extract_content("ok.png", &data).expect("should pass");
        match out {
            ExtractedContent::Image { ext, .. } => assert_eq!(ext, "png"),
            _ => panic!("expected Image"),
        }
    }

    #[test]
    fn extract_content_oversized_office_doc_is_rejected() {
        // Reject oversized documents before invoking either parser.
        let big = vec![0u8; MAX_OFFICE_DOC_SIZE + 1];
        for name in ["huge.xlsx", "huge.pdf"] {
            let err = match extract_content(name, &big) {
                Ok(_) => panic!("{name} should be rejected"),
                Err(e) => e.to_string(),
            };
            assert!(err.contains("Document exceeds"), "{name}: {err}");
        }
    }

    /// KT-1202 — the canonical copy stays in the project's main checkout, which
    /// no worktree removal deletes; only the worktree gets a mirror.
    #[test]
    fn attachment_dirs_keep_the_durable_copy_out_of_the_worktree() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let worktree = root.path().join("worktree");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let (project_s, worktree_s) = (project.to_str().unwrap(), worktree.to_str().unwrap());
        let gone = root.path().join("removed-worktree");
        let data = root.path().join("data");
        let dirs = |workspace: Option<&str>, project: Option<&str>| {
            attachment_dirs_for(workspace, project, data.clone())
        };

        assert_eq!(
            dirs(Some(worktree_s), Some(project_s)),
            AttachmentDirs {
                durable: project.clone(),
                agent: Some(worktree.clone())
            }
        );
        let direct = AttachmentDirs {
            durable: project.clone(),
            agent: None,
        };
        assert_eq!(dirs(None, Some(project_s)), direct);
        assert_eq!(dirs(Some(project_s), Some(project_s)), direct);
        assert_eq!(dirs(gone.to_str(), Some(project_s)), direct);
        let no_project = AttachmentDirs {
            durable: data.clone(),
            agent: None,
        };
        assert_eq!(dirs(Some(worktree_s), None), no_project);
        assert_eq!(dirs(None, Some("")), no_project);
        assert_eq!(dirs(None, gone.to_str()), no_project);
    }

    /// KT-1202 — the agent is handed a path inside its own work dir; a file
    /// already there is not copied, and a failed mirror falls back quietly.
    #[test]
    fn the_agent_reads_attachments_from_inside_its_work_dir() {
        let root = tempfile::tempdir().unwrap();
        let durable = root.path().join("project/.kronn/context-files");
        let work_dir = root.path().join("worktree");
        std::fs::create_dir_all(&durable).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();
        let canonical = durable.join("abcd1234_shot.png");
        std::fs::write(&canonical, b"png").unwrap();
        let canonical_s = canonical.to_str().unwrap();

        let given = agent_readable_path(canonical_s, &work_dir);
        assert!(
            std::path::Path::new(&given).starts_with(work_dir.join(".kronn/context-files")),
            "{given}"
        );
        assert_eq!(std::fs::read(&given).unwrap(), b"png");
        assert_eq!(
            agent_readable_path(canonical_s, &work_dir),
            given,
            "idempotent"
        );

        let project = root.path().join("project");
        assert_eq!(agent_readable_path(canonical_s, &project), canonical_s);
        let missing = durable.join("gone.png");
        let missing = missing.to_str().unwrap();
        assert_eq!(agent_readable_path(missing, &work_dir), missing);
    }

    #[test]
    fn save_image_to_dir_writes_and_returns_path() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "abc12345-rest-of-uuid-here";
        let payload = b"\x89PNG fake";
        let path = save_image_to_dir(tmp.path(), id, "screen shot.png", "png", payload).unwrap();
        assert!(
            std::path::Path::new(&path).exists(),
            "file should exist at {path}"
        );
        let written = std::fs::read(&path).unwrap();
        assert_eq!(written, payload);
        // Replacing spaces and the id prefix should appear in the basename.
        let basename = std::path::Path::new(&path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(basename.starts_with("abc12345_"));
        assert!(basename.contains("screen_shot.png"));
    }

    #[test]
    fn save_image_to_disk_writes_under_config_dir_or_tmp() {
        let id = "9999aaaa-test";
        let payload = b"\x89PNG body";
        let path = save_image_to_disk(id, "png", payload).unwrap();
        assert!(std::path::Path::new(&path).exists());
        assert!(path.ends_with(".png"));
        // cleanup so the test doesn't litter config_dir
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_image_from_disk_is_silent_on_missing() {
        // delete_image_from_disk is fire-and-forget — must NOT panic if the path is bogus.
        let tmp = tempfile::tempdir().unwrap();
        delete_image_from_disk(&tmp.path().join("does-not-exist.png").to_string_lossy());
        // Sanity: it does actually remove a real file too.
        let p = tmp.path().join("tobe-deleted.png");
        std::fs::write(&p, b"x").unwrap();
        delete_image_from_disk(&p.to_string_lossy());
        assert!(!p.exists());
    }

    #[test]
    fn is_image_unknown_extension_false() {
        assert!(!is_image("noext"));
        assert!(!is_image(""));
        assert!(!is_image("trailing.dot."));
    }

    #[test]
    fn mime_unknown_extension_defaults_text_plain() {
        assert_eq!(mime_from_extension("file.unknownext"), "text/plain");
        assert_eq!(mime_from_extension("noext"), "text/plain");
        assert_eq!(mime_from_extension("script.py"), "text/plain");
    }

    #[test]
    fn mime_all_known_branches() {
        assert_eq!(mime_from_extension("a.txt"), "text/plain");
        assert_eq!(mime_from_extension("a.log"), "text/plain");
        assert_eq!(mime_from_extension("a.json"), "application/json");
        assert_eq!(mime_from_extension("a.csv"), "text/csv");
        assert_eq!(mime_from_extension("a.html"), "text/html");
        assert_eq!(mime_from_extension("a.xml"), "text/html");
        assert_eq!(mime_from_extension("a.htm"), "text/html");
        assert_eq!(mime_from_extension("a.yaml"), "text/yaml");
        assert_eq!(mime_from_extension("a.yml"), "text/yaml");
        assert_eq!(
            mime_from_extension("a.docx"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert_eq!(
            mime_from_extension("a.pptx"),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        );
        assert_eq!(mime_from_extension("a.xls"), mime_from_extension("a.xlsx"));
    }

    #[test]
    fn suggest_skills_all_known_branches() {
        assert_eq!(suggest_skills("a.rs"), vec!["rust"]);
        assert_eq!(suggest_skills("a.ts"), vec!["frontend"]);
        assert_eq!(suggest_skills("a.jsx"), vec!["frontend"]);
        assert_eq!(suggest_skills("a.vue"), vec!["frontend"]);
        assert_eq!(suggest_skills("a.svelte"), vec!["frontend"]);
        assert_eq!(suggest_skills("a.py"), vec!["python"]);
        assert_eq!(suggest_skills("a.sql"), vec!["sql"]);
        assert_eq!(suggest_skills("a.go"), vec!["golang"]);
        assert_eq!(suggest_skills("a.kts"), vec!["java"]);
        assert_eq!(suggest_skills("a.java"), vec!["java"]);
        assert_eq!(suggest_skills("a.kt"), vec!["java"]);
        assert_eq!(suggest_skills("a.swift"), vec!["swift"]);
        assert_eq!(suggest_skills("a.rb"), vec!["ruby"]);
        assert_eq!(suggest_skills("a.php"), vec!["php"]);
    }

    #[test]
    fn extract_docx_minimal_zip_roundtrip() {
        // Build a minimal docx in memory: a zip with one word/document.xml entry.
        use std::io::Write;
        let mut buf: Vec<u8> = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file("word/document.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?>
<w:document xmlns:w="urn:schemas">
  <w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t>World</w:t></w:r></w:p>
    <w:p><w:r><w:t>Line2</w:t></w:r></w:p>
  </w:body>
</w:document>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let text = extract_text("doc.docx", &buf).expect("docx must parse");
        assert!(text.contains("Hello"));
        assert!(text.contains("World"));
        assert!(text.contains("Line2"));
        // Paragraph break must add a newline.
        assert!(text.contains('\n'));
    }

    #[test]
    fn extract_docx_missing_document_xml_errors() {
        use std::io::Write;
        let mut buf: Vec<u8> = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file("other.xml", opts).unwrap();
            zip.write_all(b"<x/>").unwrap();
            zip.finish().unwrap();
        }
        let err = extract_text("bad.docx", &buf).unwrap_err().to_string();
        assert!(err.contains("document.xml"));
    }

    #[test]
    fn extract_docx_garbage_bytes_errors() {
        let result = extract_text("garbage.docx", b"not a zip at all");
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Failed to open docx"), "got {err}");
    }

    #[test]
    fn extract_pptx_minimal_zip_lists_slides_in_order() {
        use std::io::Write;
        let mut buf: Vec<u8> = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            // Intentionally out-of-order to verify sort
            zip.start_file("ppt/slides/slide2.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?>
<p:sld xmlns:a="urn:a"><a:p><a:r><a:t>Second</a:t></a:r></a:p></p:sld>"#,
            )
            .unwrap();
            zip.start_file("ppt/slides/slide1.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?>
<p:sld xmlns:a="urn:a"><a:p><a:r><a:t>First</a:t></a:r></a:p></p:sld>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let text = extract_text("deck.pptx", &buf).expect("pptx must parse");
        assert!(text.contains("--- Slide 1 ---"));
        assert!(text.contains("--- Slide 2 ---"));
        assert!(text.contains("First"));
        assert!(text.contains("Second"));
        // slide1 must come BEFORE slide2 even though we zipped in reverse.
        let i1 = text.find("First").unwrap();
        let i2 = text.find("Second").unwrap();
        assert!(i1 < i2, "Slide 1 content should appear before Slide 2");
    }

    #[test]
    fn extract_pptx_garbage_bytes_errors() {
        let err = extract_text("bad.pptx", b"not a zip")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Failed to open pptx"), "got {err}");
    }

    #[test]
    fn extract_pdf_maps_embedded_subset_to_unicode() {
        // ReportLab embeds a synthetic TrueType subset with geometric glyphs.
        // The text comes from the ToUnicode map, independent of system fonts.
        let pdf = include_bytes!("fixtures/multilingual.pdf");
        let text = extract_text("subset.pdf", pdf).expect("embedded font");
        assert_eq!(text.trim(), "Café Élève · Noël Ελληνικά Кириллица 日本語");
    }

    #[test]
    fn extract_pdf_keeps_text_inside_form_xobjects() {
        // The title lives on the page. A Do operator paints the rest from a
        // Form XObject, so checking only for non-empty output misses data loss.
        let pdf = include_bytes!("fixtures/mixed.pdf");
        let text = extract_text("mixed.pdf", pdf).expect("page with a form");
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            ["Title", "Embedded", "form", "text"]
        );
    }

    #[test]
    fn extract_pdf_graphics_only_page_reports_empty_text() {
        let pdf = include_bytes!("fixtures/empty.pdf");
        let err = extract_text("rectangle.pdf", pdf).unwrap_err();
        assert_eq!(err.to_string(), "File appears to be empty after extraction");
    }

    #[test]
    fn extract_pdf_garbage_bytes_errors() {
        let err = extract_text("bad.pdf", b"definitely not a pdf")
            .unwrap_err()
            .to_string();
        assert!(err.contains("PDF extraction failed"), "got {err}");
    }

    #[test]
    fn extract_xlsx_minimal_zip_reads_cells_from_every_sheet() {
        // Build a minimal two-sheet xlsx in memory so the calamine parse path
        // (shared strings, numbers, booleans, sheet headers) is exercised for real.
        use std::io::Write;
        let parts: [(&str, &str); 6] = [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
<Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
</Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="Alpha" sheetId="1" r:id="rId1"/><sheet name="Beta" sheetId="2" r:id="rId2"/></sheets>
</workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#,
            ),
            (
                "xl/sharedStrings.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="2" uniqueCount="2">
<si><t>Hello</t></si><si><t>World</t></si>
</sst>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2"><v>42</v></c><c r="B2" t="b"><v>1</v></c></row>
</sheetData></worksheet>"#,
            ),
        ];
        let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1"><v>3.5</v></c></row>
</sheetData></worksheet>"#;

        let mut buf: Vec<u8> = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, body) in parts {
                zip.start_file(name, opts).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.start_file("xl/worksheets/sheet2.xml", opts).unwrap();
            zip.write_all(sheet2.as_bytes()).unwrap();
            zip.finish().unwrap();
        }

        let text = extract_text("book.xlsx", &buf).expect("xlsx must parse");
        // More than one sheet: each one gets a header, in workbook order.
        let alpha = text.find("--- Sheet: Alpha ---").expect("Alpha header");
        let beta = text.find("--- Sheet: Beta ---").expect("Beta header");
        assert!(alpha < beta, "sheets out of order: {text}");
        assert!(text.contains("Hello,World\n"), "shared strings: {text}");
        assert!(text.contains("42,true\n"), "numbers and bools: {text}");
        assert!(text.contains("3.5\n"), "second sheet cell: {text}");
    }

    #[test]
    fn extract_xlsx_garbage_bytes_errors() {
        let err = extract_text("bad.xlsx", b"not a real xlsx")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Failed to open spreadsheet"), "got {err}");
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod federated_storage_tests {
    use super::*;

    #[test]
    fn ids_with_the_same_prefix_never_share_a_file() {
        let base = tempfile::TempDir::new().unwrap();
        let first =
            stage_federated_file_in(base.path(), "disc-a", "abcdefgh-1111", "doc.pdf", b"one")
                .unwrap()
                .publish()
                .unwrap();
        let second =
            stage_federated_file_in(base.path(), "disc-a", "abcdefgh-2222", "doc.pdf", b"two")
                .unwrap()
                .publish()
                .unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        // The same full id never overwrites a published file.
        let again =
            stage_federated_file_in(base.path(), "disc-a", "abcdefgh-1111", "doc.pdf", b"evil")
                .unwrap();
        assert!(again.publish().is_err());
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
    }

    #[test]
    fn an_unpublished_staging_file_is_removed_and_ids_cannot_escape() {
        let base = tempfile::TempDir::new().unwrap();
        let staged = stage_federated_file_in(base.path(), "disc-a", "f-1", "x.txt", b"x").unwrap();
        let target = staged.target().to_path_buf();
        drop(staged);
        let dir = base.path().join("federated").join("disc-a");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "nothing left behind"
        );
        assert!(!target.exists());
        assert!(stage_federated_file_in(base.path(), "../up", "f", "x", b"x").is_err());
        assert!(stage_federated_file_in(base.path(), "d", "../f", "x", b"x").is_err());
        assert_eq!(
            federated_file_name("f", "../../etc/passwd").unwrap(),
            "f__.._etc_passwd"
        );
    }
}
