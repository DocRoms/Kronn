//! Takes the heavy parts of an Artifact written as one HTML out into files (KT-2076). The
//! page runs the same: Kronn puts each file back where it was written.

use std::collections::HashMap;

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

use super::page_files as rules;

/// A smaller part stays where it is: a file of its own would gain nothing.
pub const MIN_BYTES: usize = 4 * 1024;
/// What the styles of a page may carry once in files (`MAX_STYLE_ASSETS` of the interface),
/// with room for the text around. Beyond, a picture stays in its style.
const STYLE_ROOM: usize = 7 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub path: String,
    pub bytes: Vec<u8>,
}

struct Parts<'a> {
    found: Vec<Part>,
    /// The files the page has, by path: their SHA-256.
    known: &'a HashMap<&'a str, &'a str>,
    styles: usize,
}

impl Parts<'_> {
    /// The same content is one file, whatever the number of places that use it.
    /// A file edited since it was taken out keeps its name, and its new content.
    fn keep(&mut self, folder: &str, extension: &str, bytes: Vec<u8>) -> Option<String> {
        let sha256: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let hash = &sha256[..12];
        let path = (1..)
            .map(|number| match number {
                1 => format!("{folder}{hash}.{extension}"),
                _ => format!("{folder}{hash}-{number}.{extension}"),
            })
            .find(|path| {
                self.known
                    .get(path.as_str())
                    .is_none_or(|known| *known == sha256)
            })?;
        if !self.found.iter().any(|part| part.path == path) {
            let text = std::str::from_utf8(&bytes).is_ok_and(|text| !text.contains('\0'));
            rules::media_type(&path, &bytes[..bytes.len().min(64)], text).ok()?;
            self.found.push(Part {
                path: path.clone(),
                bytes,
            });
        }
        Some(path)
    }

    fn data(&mut self, uri: &str) -> Option<String> {
        let (bytes, extension) = decode(uri)?;
        self.keep(folder_of(extension), extension, bytes)
    }

    /// `css` with its embedded files named.
    fn style(&mut self, css: &str) -> String {
        let mut out = String::with_capacity(css.len().min(1 << 20));
        let mut rest = css;
        while let Some(at) = find(rest, "url(") {
            let (before, after) = rest.split_at(at + 4);
            out.push_str(before);
            let Some(end) = after.find(')') else {
                rest = after;
                break;
            };
            let written = &after[..end];
            let uri = written.trim().trim_matches(['"', '\'']);
            let fits = self.styles + uri.len() <= STYLE_ROOM;
            match (uri.len() >= MIN_BYTES && fits)
                .then(|| self.data(uri))
                .flatten()
            {
                Some(path) => {
                    self.styles += uri.len();
                    out.push_str(&format!("\"{path}\""));
                }
                None => out.push_str(written),
            }
            rest = &after[end..];
        }
        out.push_str(rest);
        out
    }
}

/// The bytes of a base64 `data:` address and the extension they deserve.
pub fn decode(uri: &str) -> Option<(Vec<u8>, &'static str)> {
    let head = uri.get(..5)?;
    if !head.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (kind, body) = uri[5..].split_once(',')?;
    if !kind.to_ascii_lowercase().ends_with(";base64") {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()?;
    let extension = extension_of(&bytes, kind)?;
    Some((bytes, extension))
}

/// Whether a text is a recognised file in base64, without the `data:` that would say so.
pub fn bare(text: &str) -> bool {
    text.len() >= MIN_BYTES
        && text
            .get(..88)
            .and_then(|head| base64::engine::general_purpose::STANDARD.decode(head).ok())
            .is_some_and(|head| extension_of(&head, "").is_some())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
}

/// The bytes of base64 files a value carries, with their `data:` or without.
pub fn embedded(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::String(text) if text.len() >= MIN_BYTES => {
            let file = bare(text) || (text.starts_with("data:") && text.contains(";base64,"));
            if file {
                text.len()
            } else {
                0
            }
        }
        serde_json::Value::Array(items) => items.iter().map(embedded).sum(),
        serde_json::Value::Object(fields) => fields.values().map(embedded).sum(),
        _ => 0,
    }
}

/// The bytes of long base64 texts in a script.
pub fn written_base64(script: &[u8]) -> usize {
    script
        .split(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')))
        .map(<[u8]>::len)
        .filter(|length| *length >= MIN_BYTES)
        .sum()
}

pub(super) fn extension_of(bytes: &[u8], declared: &str) -> Option<&'static str> {
    let head = &bytes[..bytes.len().min(64)];
    Some(match super::asset_store::recognise(head) {
        Some("image/png") => "png",
        Some("image/jpeg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        Some("image/avif") => "avif",
        Some("audio/wav") => "wav",
        Some("audio/mpeg") => "mp3",
        Some("audio/mp4") => "m4a",
        Some("audio/ogg") => "ogg",
        Some("audio/flac") => "flac",
        Some("video/mp4") => "mp4",
        Some("video/webm") => "webm",
        Some("model/gltf-binary") => "glb",
        _ if head.starts_with(b"wOF2") => "woff2",
        _ if head.starts_with(b"wOFF") => "woff",
        _ if head.starts_with(b"OTTO") => "otf",
        _ if head.starts_with(b"\x00\x01\x00\x00") => "ttf",
        _ if declared.to_ascii_lowercase().starts_with("image/svg+xml") => "svg",
        _ => return None,
    })
}

fn folder_of(extension: &str) -> &'static str {
    match extension {
        "png" | "jpg" | "gif" | "webp" | "avif" | "svg" => "img/",
        "woff" | "woff2" | "otf" | "ttf" => "fonts/",
        _ => "media/",
    }
}

fn find(text: &str, what: &str) -> Option<usize> {
    text.as_bytes()
        .windows(what.len())
        .position(|window| window.eq_ignore_ascii_case(what.as_bytes()))
}

/// One attribute: its lower-case name, its value and where the value is in the tag.
pub(super) struct Attribute<'a> {
    pub(super) name: String,
    pub(super) value: &'a str,
    span: std::ops::Range<usize>,
}

/// The tag `text` starts with: its lower-case name, its attributes, its length.
pub(super) fn tag(text: &str) -> Option<(String, Vec<Attribute<'_>>, usize)> {
    let bytes = text.as_bytes();
    let name_end = bytes
        .iter()
        .skip(1)
        .position(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))?
        + 1;
    let name = text[1..name_end].to_ascii_lowercase();
    let mut attributes = Vec::new();
    let mut at = name_end;
    loop {
        while bytes
            .get(at)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'/')
        {
            at += 1;
        }
        if *bytes.get(at)? == b'>' {
            return Some((name, attributes, at + 1));
        }
        let start = at;
        at += 1;
        while !matches!(bytes.get(at)?, b'=' | b'>' | b'/') && !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let attribute = text[start..at].to_ascii_lowercase();
        let mut next = at;
        while bytes.get(next)?.is_ascii_whitespace() {
            next += 1;
        }
        let mut span = at..at;
        if bytes[next] == b'=' {
            next += 1;
            while bytes.get(next)?.is_ascii_whitespace() {
                next += 1;
            }
            let quote = bytes[next];
            if matches!(quote, b'"' | b'\'') {
                let from = next + 1;
                let to = from + text[from..].find(quote as char)?;
                span = from..to;
                at = to + 1;
            } else {
                let from = next;
                while !matches!(bytes.get(next)?, b'>') && !bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                span = from..next;
                at = next;
            }
        }
        attributes.push(Attribute {
            name: attribute,
            value: &text[span.clone()],
            span,
        });
    }
}

fn runs(kind: Option<&str>) -> bool {
    matches!(
        kind.map(|kind| kind.trim().to_ascii_lowercase()).as_deref(),
        None | Some("" | "module" | "text/javascript" | "application/javascript")
    )
}

/// Where the text of `name` ends: `</name` then what ends a name, not `</scripture>`.
fn closed(text: &str, name: &str) -> Option<usize> {
    let end = format!("</{name}");
    let mut from = 0;
    loop {
        let at = from + find(&text[from..], &end)?;
        from = at + end.len();
        match text.as_bytes().get(from) {
            Some(byte) if byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>') => {
                return Some(at)
            }
            Some(_) => {}
            None => return None,
        }
    }
}

/// The page and its parts. Nothing is found twice: a page split once comes back unchanged.
/// `known`: the files it has, and their SHA-256.
pub fn split(html: &str, known: &HashMap<&str, &str>) -> (String, Vec<Part>) {
    let mut parts = Parts {
        found: Vec::new(),
        known,
        styles: 0,
    };
    let mut out = String::with_capacity(html.len().min(1 << 20));
    let mut rest = html;
    // What a template or a drawing holds is not read by the page as written.
    let mut inside: Vec<&'static str> = Vec::new();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |end| end + 3);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let closing = rest.starts_with("</");
        let named = rest.as_bytes().get(1 + usize::from(closing));
        if !named.is_some_and(u8::is_ascii_alphabetic) {
            out.push('<');
            rest = &rest[1..];
            continue;
        }
        if closing {
            let end = rest.find('>').map_or(rest.len(), |end| end + 1);
            if inside.last().is_some_and(|open| {
                rest[2..end]
                    .trim_end_matches('>')
                    .trim()
                    .eq_ignore_ascii_case(open)
            }) {
                inside.pop();
            }
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let Some((name, attributes, length)) = tag(rest) else {
            break;
        };
        let written = &rest[..length];
        rest = &rest[length..];
        let raw = matches!(
            name.as_str(),
            "script"
                | "style"
                | "textarea"
                | "title"
                | "iframe"
                | "noscript"
                | "xmp"
                | "noembed"
                | "noframes"
        );
        let body = if raw {
            // Left open, or a script that writes `<!-- <script>`, which ends elsewhere: the
            // rest of the page is not read.
            let end = closed(rest, &name).filter(|end| {
                name != "script"
                    || !(rest[..*end].contains("<!--") && find(&rest[..*end], "<script").is_some())
            });
            let Some(end) = end else {
                out.push_str(written);
                break;
            };
            let (body, after) = rest.split_at(end);
            rest = after;
            body
        } else {
            ""
        };
        let of = |wanted: &str| {
            attributes
                .iter()
                .find(|attribute| attribute.name == wanted)
                .map(|attribute| attribute.value)
        };
        let template = inside.contains(&"template");
        match name.as_str() {
            "script" if !template && inside.is_empty() => {
                let moved = (body.len() >= MIN_BYTES
                    && runs(of("type"))
                    // On a script without `src` they mean nothing; with one, they would.
                    && ["src", "defer", "async"].iter().all(|name| of(name).is_none())
                    && !body.contains("<!--"))
                .then(|| parts.keep("js/", "js", body.as_bytes().to_vec()))
                .flatten();
                match moved {
                    Some(path) => {
                        out.push_str(&written[..written.len() - 1]);
                        out.push_str(&format!(" src=\"{path}\">"));
                    }
                    None => {
                        out.push_str(written);
                        out.push_str(body);
                    }
                }
            }
            "style" if !template => {
                let whole = inside.is_empty()
                    && body.len() >= MIN_BYTES
                    && attributes.iter().all(|attribute| {
                        matches!(attribute.name.as_str(), "id" | "media" | "type")
                    })
                    && of("type").is_none_or(|kind| {
                        kind.trim().is_empty() || kind.trim().eq_ignore_ascii_case("text/css")
                    });
                let moved = whole
                    .then(|| {
                        // At the root, as the page: what it names there keeps its address.
                        let css = parts.style(body);
                        parts.keep("style-", "css", css.into_bytes())
                    })
                    .flatten();
                match moved {
                    Some(path) => {
                        let kept: String = ["id", "media"]
                            .iter()
                            .filter_map(|name| {
                                let value = of(name)?.replace('"', "&quot;");
                                Some(format!(" {name}=\"{value}\""))
                            })
                            .collect();
                        out.push_str(&format!("<link rel=\"stylesheet\"{kept} href=\"{path}\">"));
                        let end = rest.find('>').map_or(rest.len(), |end| end + 1);
                        rest = &rest[end..];
                    }
                    None => {
                        out.push_str(written);
                        out.push_str(&parts.style(body));
                    }
                }
            }
            _ => {
                let mut from = 0;
                for attribute in attributes.iter().filter(|_| !template) {
                    let shown = match name.as_str() {
                        "img" | "source" | "audio" => attribute.name == "src",
                        "video" => matches!(attribute.name.as_str(), "src" | "poster"),
                        "image" => matches!(attribute.name.as_str(), "href" | "xlink:href"),
                        _ => false,
                    };
                    if !shown || attribute.value.len() < MIN_BYTES {
                        continue;
                    }
                    if let Some(path) = parts.data(attribute.value.trim()) {
                        out.push_str(&written[from..attribute.span.start]);
                        out.push_str(&path);
                        from = attribute.span.end;
                    }
                }
                out.push_str(&written[from..]);
                out.push_str(body);
                let open = match name.as_str() {
                    "template" => Some("template"),
                    "svg" => Some("svg"),
                    _ => None,
                };
                inside.extend(open.filter(|_| !written.ends_with("/>")));
            }
        }
    }
    out.push_str(rest);
    (out, parts.found)
}

#[cfg(test)]
#[path = "page_split_test.rs"]
mod tests;
