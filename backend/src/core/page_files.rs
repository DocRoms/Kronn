//! What a file of an Artifact may be called and may hold (KT-2521). One set of rules for
//! a save, an import and a split.

use unicode_normalization::UnicodeNormalization;

use super::asset_store::recognise;

/// The entry point: it is the HTML of the revision, never a row of its files.
pub const INDEX: &str = "index.html";
pub const MAX_FILES: usize = 1000;
/// The largest `index.html`.
pub const MAX_HTML_BYTES: usize = 24 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 200;

/// Names Windows keeps for itself, with or without an extension.
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// The path of a file beside `index.html`, or why it is refused.
pub fn clean_path(asked: &str) -> Result<String, String> {
    let path = clean_path_within(asked, MAX_PATH_BYTES)?;
    let lower = path.to_lowercase();
    if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml") {
        return Err(format!(
            "'{path}': index.html is the only HTML file, sent as `html`"
        ));
    }
    Ok(path)
}

/// A relative path of at most `longest` bytes that names the same file on every system,
/// or why it is refused.
pub fn clean_path_within(asked: &str, longest: usize) -> Result<String, String> {
    let refuse = |why: &str| Err(format!("'{}': {why}", asked.escape_debug()));
    let path: String = asked.trim().nfc().collect();
    let path = path.strip_prefix("./").unwrap_or(&path);
    if path.is_empty() {
        return Err("a file needs a path".into());
    }
    if path.len() > longest {
        return refuse(&format!("the path is longer than {longest} bytes"));
    }
    if path.starts_with('/') {
        return refuse("the path must be relative");
    }
    if let Some(bad) = path
        .chars()
        .find(|c| c.is_control() || "\\:*?\"<>|#%".contains(*c))
    {
        return refuse(&format!("the path holds '{}'", bad.escape_debug()));
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return refuse("the path has an empty, '.' or '..' part");
        }
        if part.starts_with('.') {
            return refuse("a hidden name is not accepted");
        }
        if part.ends_with(['.', ' ']) || part.starts_with(' ') {
            return refuse("a name ends with a dot, or starts or ends with a space");
        }
        let stem = part.split('.').next().unwrap_or(part).to_lowercase();
        if RESERVED.contains(&stem.trim_end()) {
            return refuse("this name is reserved on Windows");
        }
    }
    Ok(path.to_string())
}

/// Two paths a system that ignores case would write over each other share this key.
pub fn path_key(path: &str) -> String {
    path.nfkc().flat_map(char::to_lowercase).nfc().collect()
}

/// The type a file is served with: its extension names it, its first bytes prove it.
/// `text` says whether the whole content is UTF-8 without a NUL.
pub fn media_type(path: &str, head: &[u8], text: bool) -> Result<&'static str, String> {
    let extension = path.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
    let extension = extension.as_deref().unwrap_or_default();
    let as_text = match extension {
        "css" => Some("text/css"),
        "js" | "mjs" => Some("text/javascript"),
        "json" | "map" => Some("application/json"),
        "gltf" => Some("model/gltf+json"),
        "svg" => Some("image/svg+xml"),
        "txt" | "md" | "glsl" | "vert" | "frag" | "wgsl" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "xml" => Some("application/xml"),
        "vtt" => Some("text/vtt"),
        _ => None,
    };
    if let Some(media_type) = as_text {
        return if text {
            Ok(media_type)
        } else {
            Err(format!("'{path}' is not UTF-8 text"))
        };
    }
    let font = match head.get(..4) {
        Some(b"wOFF") => Some("font/woff"),
        Some(b"wOF2") => Some("font/woff2"),
        Some(b"\x00\x01\x00\x00" | b"true") => Some("font/ttf"),
        Some(b"OTTO") => Some("font/otf"),
        _ => None,
    };
    let expected: &[&str] = match extension {
        "png" => &["image/png"],
        "jpg" | "jpeg" => &["image/jpeg"],
        "gif" => &["image/gif"],
        "webp" => &["image/webp"],
        "avif" => &["image/avif"],
        "wav" => &["audio/wav"],
        "mp3" => &["audio/mpeg"],
        "m4a" => &["audio/mp4", "video/mp4"],
        "ogg" | "oga" | "opus" => &["audio/ogg"],
        "flac" => &["audio/flac"],
        "mp4" | "m4v" => &["video/mp4"],
        "webm" => &["video/webm"],
        "glb" => &["model/gltf-binary"],
        "woff" => &["font/woff"],
        "woff2" => &["font/woff2"],
        "ttf" => &["font/ttf"],
        "otf" => &["font/otf"],
        // The buffer a .gltf names: nothing proves it, and nothing shows it.
        "bin" => return Ok("application/octet-stream"),
        _ => {
            return Err(format!(
                "'{path}': this type is not accepted. Pictures, sounds, videos, fonts, 3D models, \
                 CSS, JavaScript, JSON, SVG and plain text are"
            ))
        }
    };
    let found = font.or_else(|| recognise(head));
    match found.filter(|found| expected.contains(found)) {
        // An .m4a whose brand says mp4 is still a sound.
        Some(_) => Ok(expected[0]),
        None => Err(format!(
            "'{path}' does not hold what its extension says{}",
            found.map_or(String::new(), |found| format!(": it is {found}"))
        )),
    }
}

/// Whether an agent reads and edits it as text.
pub fn is_text(media_type: &str) -> bool {
    media_type.starts_with("text/")
        || matches!(
            media_type,
            "application/json" | "application/xml" | "model/gltf+json" | "image/svg+xml"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_names_the_same_file_everywhere_or_is_refused() {
        assert_eq!(clean_path("./img/wall 1.png").unwrap(), "img/wall 1.png");
        assert_eq!(clean_path("e\u{301}te.css").unwrap(), "\u{e9}te.css");
        for bad in [
            "",
            "/a.css",
            "../a.css",
            "a/../b.css",
            "a//b.css",
            "a\\b.css",
            "C:/a.css",
            ".env",
            "a/.git/x.js",
            "con.css",
            "a/NUL.txt",
            "a.css.",
            "a /b.css",
            "x?.js",
            "a%2e.css",
            "index.html",
            "b.HTM",
            "a\u{0}.css",
        ] {
            assert!(clean_path(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(clean_path(&"a".repeat(201)).is_err());
        assert_eq!(
            path_key("Img/ÉTÉ.png"),
            path_key("img/e\u{301}te\u{301}.PNG")
        );
    }

    #[test]
    fn the_extension_names_the_type_and_the_bytes_prove_it() {
        let png = b"\x89PNG\r\n\x1a\n____";
        assert_eq!(media_type("a.PNG", png, false), Ok("image/png"));
        assert!(media_type("a.jpg", png, false)
            .unwrap_err()
            .contains("image/png"));
        assert_eq!(media_type("a.css", b"p{}", true), Ok("text/css"));
        assert!(media_type("a.css", png, false).is_err());
        assert_eq!(media_type("f.woff2", b"wOF2....", false), Ok("font/woff2"));
        assert!(media_type("f.woff2", b"<html>  ", true).is_err());
        assert_eq!(
            media_type("s.m4a", b"\0\0\0\x20ftypisom", false),
            Ok("audio/mp4")
        );
        for unknown in ["a.exe", "a.php", "noextension", "a.wasm"] {
            assert!(media_type(unknown, b"MZ", false).is_err(), "{unknown}");
        }
    }
}
