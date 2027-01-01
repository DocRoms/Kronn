//! The README beside a published resource (KT-2202). It is no part of the resource: neither
//! its state, its hash nor its approval depends on it, and a README Kronn cannot rewrite
//! without a doubt stays as it is. What people wrote in the file stays in the file.

use std::path::Path;

use serde_json::{json, Value};

use super::bundle_readme::{self, Kept};

/// A README longer than this is not read: what people write is bounded far below.
const MAX_README: u64 = 1024 * 1024;

/// What is at the place of a README.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Absent,
    /// One with the block of Kronn, and the whole file as it was read.
    Ours(Kept, String),
    /// Anything else: left alone.
    Left,
}

/// The README at `relative`. A link, a folder or a text with no clear block is left alone.
pub fn find(root: &Path, relative: &str) -> Found {
    let path = root.join(relative);
    if super::repository_resources::validate_relative(relative).is_err()
        || super::fs_guard::assert_contained_no_symlink(root, &path).is_err()
    {
        return Found::Left;
    }
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Found::Absent,
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_README => {}
        _ => return Found::Left,
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| Some(Found::Ours(bundle_readme::kept(&text).ok()?, text)))
        .unwrap_or(Found::Left)
}

/// Writes the README of `resource`, held in `field`, over the file as it was `read`, or where
/// there was none. One that changed meanwhile is left to the next publish.
pub fn write(
    root: &Path,
    relative: &str,
    field: &str,
    resource: &Value,
    kept: &Kept,
    read: Option<&str>,
) -> Result<(), String> {
    let bundle = json!({ field: resource });
    let text = bundle_readme::write(field, &bundle, &kept.language, &kept.around);
    let path = root.join(relative);
    match read {
        Some(read) if read == text => Ok(()),
        Some(read) => super::fs_guard::guarded_replace_if_unchanged_keeping_mode(
            root,
            &path,
            &text,
            read.as_bytes(),
        ),
        None => match super::fs_guard::guarded_write_new(root, &path, text.as_bytes())? {
            true => Ok(()),
            false => Err(format!("{relative} appeared meanwhile")),
        },
    }
}

/// Writes `text`, made from the README `read` at `relative`, over that one. One that changed
/// or appeared meanwhile stays.
pub fn place(root: &Path, relative: &str, text: &[u8], read: &Found) -> Result<(), String> {
    let path = root.join(relative);
    match read {
        Found::Left => Ok(()),
        Found::Absent => match super::fs_guard::guarded_write_new(root, &path, text)? {
            true => Ok(()),
            false => Err(format!("{relative} appeared meanwhile")),
        },
        Found::Ours(_, read) => super::fs_guard::guarded_replace_if_unchanged_keeping_mode(
            root,
            &path,
            std::str::from_utf8(text).map_err(|error| error.to_string())?,
            read.as_bytes(),
        ),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_readme_written_meanwhile_is_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("README.md");
        let resource = json!({"name": "Lint"});
        let kept = Kept {
            language: "en".into(),
            around: Default::default(),
        };
        let write = |read: Option<&str>, name: &str| {
            let resource = json!({"name": name, "from": resource});
            write(
                root.path(),
                "README.md",
                "quick_exec",
                &resource,
                &kept,
                read,
            )
        };
        write(None, "Lint").unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(write(None, "Lint 2").is_err(), "it appeared meanwhile");
        let edited = format!("Ours\n{first}");
        std::fs::write(&path, &edited).unwrap();
        assert!(
            write(Some(&first), "Lint 2").is_err(),
            "it changed meanwhile"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        write(Some(&edited), "Lint 2").unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("# Lint 2"));

        let before = find(root.path(), "README.md");
        std::fs::write(&path, &edited).unwrap();
        assert!(place(root.path(), "README.md", b"new", &before).is_err());
        assert!(place(root.path(), "README.md", b"new", &Found::Absent).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    }
}
