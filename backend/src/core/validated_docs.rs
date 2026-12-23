//! Preserve the briefing and record edits to validated files around each audit step.

#[derive(Debug)]
pub struct ValidatedDocsSnapshot {
    files: Vec<(String, String)>,
    briefing: (std::path::PathBuf, Option<Vec<u8>>),
}

/// Every doc an audit may edit, plus the immutable briefing before the step.
pub fn capture_validated_docs(
    project_path: &std::path::Path,
) -> Result<ValidatedDocsSnapshot, String> {
    let files = crate::core::doc_provenance::snapshot_tracked(project_path)?;
    let path = crate::core::scanner::detect_docs_dir(project_path).join("briefing.md");
    crate::core::fs_guard::assert_contained_no_symlink(project_path, &path)?;
    let briefing = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot snapshot briefing: {e}")),
    };
    Ok(ValidatedDocsSnapshot {
        files,
        briefing: (path, briefing),
    })
}

impl ValidatedDocsSnapshot {
    pub fn into_files(self) -> Vec<(String, String)> {
        self.files
    }
}

/// Mark every tracked doc one agent attempt changed "to reconfirm". The
/// write itself stays on disk: human ownership never reverts it (KT-1079).
pub fn mark_validated_doc_writes(
    project_path: &std::path::Path,
    snapshot: &ValidatedDocsSnapshot,
    writer: crate::core::doc_provenance::DocWriter,
) -> Result<usize, String> {
    let protected = restore_step_briefing(project_path, snapshot);
    let marked =
        crate::core::doc_provenance::note_snapshot_writes(project_path, &snapshot.files, writer);
    protected?;
    marked
}

/// An audit step may read the briefing, but only a human briefing review may edit it.
pub fn restore_step_briefing(
    project_path: &std::path::Path,
    snapshot: &ValidatedDocsSnapshot,
) -> Result<(), String> {
    let (path, before) = &snapshot.briefing;
    crate::core::fs_guard::assert_contained_no_symlink(project_path, path)?;
    let after = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot check protected briefing: {e}")),
    };
    if before == &after {
        return Ok(());
    }
    match before {
        Some(bytes) => {
            crate::core::fs_guard::guarded_replace(project_path, path, bytes)
                .map_err(|e| format!("Cannot restore protected briefing: {e}"))?;
        }
        None => crate::core::fs_guard::guarded_remove_file(project_path, path)
            .map_err(|e| format!("Cannot remove unauthorized briefing: {e}"))?,
    }
    Err(
        "The audit step changed the protected briefing; its original contents were restored."
            .into(),
    )
}
