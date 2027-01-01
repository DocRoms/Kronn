//! KT-2523 — the page of an export opens without Kronn: it brings `window.kronn`, which answers
//! that Kronn is not there, and the files of the library it shows. An import takes both away,
//! and gives back the page that left.

use std::collections::BTreeSet;
use std::ops::Range;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Map, Value};

use super::page_files::path_key;
use super::page_split::tag;

/// The contract a page relies on, and what stands for Kronn where it is not.
pub const TYPES: &str = include_str!("page_runtime/core.d.ts");
const CORE: &str = include_str!("page_runtime/core.js");
const FOLDER: &str = "js/kronn";
const CORE_PATH: &str = "js/kronn/core.js";
const TAG: &str = r#"<script src="js/kronn/core.js" data-kronn-export></script>"#;
/// What was added to a page, in its definition.
const ADDED: &str = "outside_kronn";
/// Files of the library the pages of an export show: `[{id, name, base64}]`, and until they
/// leave, `pages`: the places, in the order of [`pages`], of those that may read each one.
pub const SHARED: &str = "shared_files";
/// What a page shows that is only in Kronn: `[{page, file, id}]`, for the README.
pub const ONLY_HERE: &str = "only_in_kronn";
/// The `core.js` of the export is not the one of this Kronn, which uses its own.
pub const OTHER_RUNTIME: &str = "page_runtime_left_out";
const LIBRARY: &str = "kronn-asset:";

/// Whether `path` is where the runtime goes: no file of a page is there.
pub fn reserved(path: &str) -> bool {
    let key = path_key(path.trim());
    let key = key.trim_start_matches("./");
    key == FOLDER
        || key
            .strip_prefix(FOLDER)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The Artifacts an export holds.
pub fn pages(bundle: &mut Value) -> impl Iterator<Item = &mut Map<String, Value>> {
    let fields = bundle.as_object_mut().into_iter().flatten();
    fields
        .flat_map(|(name, value)| match name.as_str() {
            "artifact" => std::slice::from_mut(value).iter_mut(),
            "referenced_artifacts" | "referenced_pages" => value
                .as_array_mut()
                .map(Vec::as_mut_slice)
                .unwrap_or_default()
                .iter_mut(),
            _ => [].iter_mut(),
        })
        .filter_map(Value::as_object_mut)
}

/// How a text names a file: from the page, from itself, or both for a module.
#[derive(Clone, Copy, PartialEq)]
enum Speaks {
    Html,
    Style,
    Script,
}

fn speaks(path: &str) -> Option<Speaks> {
    match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "css" => Some(Speaks::Style),
        "js" | "mjs" => Some(Speaks::Script),
        _ => None,
    }
}

fn decoded(file: &Value) -> Option<(String, String)> {
    let path = file["path"].as_str()?;
    let bytes = BASE64.decode(file["base64"].as_str()?).ok()?;
    Some((path.to_string(), String::from_utf8(bytes).ok()?))
}

/// Changes the texts of a page that can name a file, as `change` says: its path, then its text.
fn each_text(
    page: &mut Map<String, Value>,
    mut change: impl FnMut(&str, Speaks, &str) -> Option<String>,
) {
    if let Some(Value::String(html)) = page.get_mut("html") {
        if let Some(new) = change("index.html", Speaks::Html, html) {
            *html = new;
        }
    }
    let files = page.get_mut("files").and_then(Value::as_array_mut);
    for file in files.into_iter().flatten() {
        let speaks = file["path"].as_str().and_then(speaks);
        let (Some(speaks), Some((path, text))) = (speaks, decoded(file)) else {
            continue;
        };
        if let Some(new) = change(&path, speaks, &text) {
            file["base64"] = json!(BASE64.encode(new));
        }
    }
}

fn in_id(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

/// The ids of the library `text` names, however it writes the scheme.
fn named_in(text: &str) -> BTreeSet<String> {
    let lower = text.to_ascii_lowercase();
    lower
        .match_indices(LIBRARY)
        .filter_map(|(at, _)| {
            let rest = &text[at + LIBRARY.len()..];
            let end = rest.bytes().position(|byte| !in_id(byte));
            let id = &rest[..end.unwrap_or(rest.len())];
            (!id.is_empty()).then(|| id.to_string())
        })
        .collect()
}

/// Whether the text of this file can name another one.
pub fn names_files(path: &str) -> bool {
    speaks(path).is_some()
}

/// The ids of the library a page names where a browser looks for a file.
pub fn shown(page: &Map<String, Value>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    each_text(&mut page.clone(), |_, _, text| {
        found.extend(named_in(text));
        None
    });
    found
}

/// Whether the name at `place` is neither the end of a longer path, nor its start.
fn whole(text: &str, place: Range<usize>) -> bool {
    let inside = |byte: u8| in_id(byte) || matches!(byte, b'.' | b'/');
    let bytes = text.as_bytes();
    let before = place.start.checked_sub(1);
    let before = before.is_some_and(|at| inside(bytes[at]));
    let after = bytes.get(place.end).is_some_and(|byte| in_id(*byte))
        || bytes.get(place.end) == Some(&b'.')
            && bytes
                .get(place.end + 1)
                .is_some_and(u8::is_ascii_alphanumeric);
    !before && !after
}

/// `from` as a whole name becomes `to`.
fn swapped(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut kept = 0;
    for (at, _) in text.match_indices(from) {
        let end = at + from.len();
        if whole(text, at..end) {
            out.push_str(&text[kept..at]);
            out.push_str(to);
            kept = end;
        }
    }
    out.push_str(&text[kept..]);
    out
}

/// Where the file at `path` is from the folder of `from`.
fn from_there(from: &str, path: &str) -> String {
    format!("{}{path}", "../".repeat(from.matches('/').count()))
}

/// The places where a module names `what` from itself: `new URL('…', import.meta.url)`.
fn from_module(text: &str, what: &str) -> Vec<Range<usize>> {
    text.match_indices(what)
        .filter(|(at, _)| {
            let before = text[..*at].trim_end_matches(['\'', '"', '`']).trim_end();
            let rest = &text[at + what.len()..];
            let quote = rest.find(['\'', '"', '`']);
            let after = quote.map_or("", |quote| &rest[quote + 1..]).trim_start();
            let after = after.strip_prefix(',').unwrap_or_default().trim_start();
            before.ends_with("URL(") && after.starts_with("import.meta.url")
        })
        .map(|(at, _)| at..at + what.len())
        .collect()
}

fn outward(from: &str, speaks: Speaks, text: &str, id: &str, path: &str) -> String {
    let reference = format!("{LIBRARY}{id}");
    let near = from_there(from, path);
    match speaks {
        Speaks::Html => swapped(text, &reference, path),
        Speaks::Style => swapped(text, &reference, &near),
        Speaks::Script => {
            let mut text = text.to_string();
            for place in from_module(&text, &reference).into_iter().rev() {
                text.replace_range(place, &near);
            }
            swapped(&text, &reference, path)
        }
    }
}

fn inward(from: &str, speaks: Speaks, text: &str, id: &str, path: &str) -> String {
    let reference = format!("{LIBRARY}{id}");
    let near = from_there(from, path);
    let forms = match speaks {
        Speaks::Style => vec![near],
        Speaks::Html => vec![format!("./{path}"), path.to_string()],
        Speaks::Script => vec![near, format!("./{path}"), path.to_string()],
    };
    forms.iter().fold(text.to_string(), |text, form| {
        swapped(&text, form, &reference)
    })
}

/// A name any server and any address takes as it is.
fn plain_name(name: &str, bytes: &[u8]) -> String {
    let name: String = name
        .chars()
        .map(
            |c| match c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                true => c,
                false => '-',
            },
        )
        .collect();
    let name = name.trim_matches(['.', '-']);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, extension),
        None => {
            let head = &bytes[..bytes.len().min(64)];
            (
                name,
                super::page_split::extension_of(head, "").unwrap_or("bin"),
            )
        }
    };
    let stem = &stem[..stem.len().min(60)];
    format!("{stem}.{extension}")
}

/// Where the tag of the runtime goes, before anything of the page runs, and whether the page
/// loads the runtime itself.
fn read_html(html: &str) -> (usize, bool) {
    let mut at = if html.starts_with('\u{feff}') { 3 } else { 0 };
    let (mut place, mut before, mut loads) = (at, true, false);
    while let Some(next) = html[at..].find('<').map(|next| at + next) {
        before &= html[at..next].trim().is_empty();
        let rest = &html[next..];
        let end = |mark: &str| {
            rest.find(mark)
                .map_or(html.len(), |end| next + end + mark.len())
        };
        if rest.starts_with("<!--") {
            at = end("-->");
            continue;
        }
        if rest.starts_with("<!") {
            at = end(">");
            if before {
                place = at;
            }
            continue;
        }
        let Some((name, attributes, length)) = tag(rest) else {
            at = next + 1;
            continue;
        };
        at = next + length;
        match name.as_str() {
            "html" | "head" if before => {
                place = at;
                before = name == "html";
            }
            _ => before = false,
        }
        if name == "script" {
            let source = attributes.iter().find(|attribute| attribute.name == "src");
            loads |= source.is_some_and(|source| {
                let path = source.value.trim();
                path.strip_prefix("./").unwrap_or(path) == CORE_PATH
            });
        }
        // Their content is text, whatever it looks like.
        if matches!(name.as_str(), "script" | "style" | "textarea" | "title") {
            let close = format!("</{name}");
            let text = html[at..].to_ascii_lowercase();
            at = text.find(&close).map_or(html.len(), |end| at + end);
        }
    }
    (place, loads)
}

fn names_kronn(page: &Map<String, Value>) -> bool {
    let mut found = false;
    each_text(&mut page.clone(), |_, _, text| {
        found |= text
            .to_ascii_lowercase()
            .replace(LIBRARY, "")
            .contains("kronn");
        None
    });
    found
}

fn add(page: &mut Map<String, Value>, path: &str, bytes: &[u8]) {
    let files = page.entry("files").or_insert_with(|| json!([]));
    if let Some(files) = files.as_array_mut() {
        files.push(json!({ "path": path, "base64": BASE64.encode(bytes) }));
    }
}

/// Every page of `bundle` gets what it needs to open without Kronn. The files of the library
/// are those of [`SHARED`], which goes: each page carries its own.
pub fn leave(bundle: &mut Value) {
    let shared = bundle
        .as_object_mut()
        .and_then(|all| all.remove(SHARED))
        .unwrap_or_default();
    let shared = shared.as_array().cloned().unwrap_or_default();
    let mut only_here = Vec::new();
    for (place, page) in pages(bundle).enumerate() {
        let mut taken = BTreeSet::new();
        if let Some(files) = page.get_mut("files").and_then(Value::as_array_mut) {
            files.retain(|file| !file["path"].as_str().is_some_and(reserved));
            taken.extend(
                files
                    .iter()
                    .filter_map(|f| f["path"].as_str().map(path_key)),
            );
        }
        // As the folder writes it: a place in the text stays right.
        if let Some(Value::String(html)) = page.get_mut("html") {
            *html = html.replace("\r\n", "\n");
        }
        let asked = shown(page);
        // A path the page already writes would come back as the file of the library.
        let mut texts = String::new();
        each_text(page, |_, _, text| {
            texts.push_str(text);
            texts.push('\n');
            None
        });
        let mut brought = Map::new();
        for file in &shared {
            let id = file["id"].as_str().unwrap_or_default();
            let content = file["base64"].as_str().unwrap_or_default();
            let mut allowed = file["pages"].as_array().into_iter().flatten();
            let its = allowed.any(|page| *page == json!(place)) && asked.contains(id);
            let (true, Ok(bytes)) = (its, BASE64.decode(content)) else {
                continue;
            };
            let hash = super::repository_resources::sha256(&bytes);
            let name = plain_name(file["name"].as_str().unwrap_or_default(), &bytes);
            let path = (1..)
                .map(|number| match number {
                    1 => format!("assets/shared/{}-{name}", &hash[..12]),
                    _ => format!("assets/shared/{}-{number}-{name}", &hash[..12]),
                })
                .find(|path| !texts.contains(path.as_str()) && taken.insert(path_key(path)))
                .unwrap_or_default();
            let mut used = false;
            each_text(page, |from, speaks, text| {
                let out = outward(from, speaks, text, id, &path);
                // A text that would not come back as it was keeps its own.
                let fits = out != text && inward(from, speaks, &out, id, &path) == text;
                used |= fits;
                fits.then_some(out)
            });
            if used {
                add(page, &path, &bytes);
                brought.insert(path, json!({ "id": id, "name": file["name"] }));
            }
        }
        let title = page.get("title").cloned().unwrap_or_default();
        let mut missing = |file: &str, text: &str| {
            for id in named_in(text) {
                only_here.push(json!({ "page": title, "file": file, "id": id }));
            }
        };
        missing("index.html", page["html"].as_str().unwrap_or_default());
        for list in ["files", "datasets"] {
            for item in page
                .get(list)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                match decoded(item) {
                    Some((path, text)) => missing(&path, &text),
                    None if list == "datasets" => missing(
                        item["name"].as_str().unwrap_or_default(),
                        &json!([item["current"], item["points"]]).to_string(),
                    ),
                    None => {}
                }
            }
        }
        let mut added = Map::new();
        if !brought.is_empty() {
            added.insert("shared".into(), Value::Object(brought));
        }
        let (place, loads) = read_html(page["html"].as_str().unwrap_or_default());
        if loads || names_kronn(page) {
            add(page, CORE_PATH, CORE.as_bytes());
            add(page, "js/kronn/core.d.ts", TYPES.as_bytes());
            added.insert("runtime".into(), json!(true));
            if let (false, Some(Value::String(html))) = (loads, page.get_mut("html")) {
                html.insert_str(place, TAG);
                added.insert("tag_at".into(), json!(place));
            }
        }
        if !added.is_empty() {
            page.insert(ADDED.into(), Value::Object(added));
        }
    }
    if let (false, Some(all)) = (only_here.is_empty(), bundle.as_object_mut()) {
        all.insert(ONLY_HERE.into(), Value::Array(only_here));
    }
}

/// What [`leave`] added goes, and the files of the library are listed in [`SHARED`]: the import
/// finds them here, or adds them.
pub fn come_back(bundle: &mut Value) {
    let mut shared: Vec<Value> = Vec::new();
    let mut other = false;
    for page in pages(bundle) {
        let added = page.remove(ADDED).unwrap_or_default();
        if let (Some(at), Some(Value::String(html))) =
            (added["tag_at"].as_u64(), page.get_mut("html"))
        {
            // Where it was put, or where an edit above moved it.
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            let there = html.get(at..).is_some_and(|rest| rest.starts_with(TAG));
            if let Some(at) = there.then_some(at).or_else(|| html.find(TAG)) {
                html.replace_range(at..at + TAG.len(), "");
            }
        }
        let mut taken_out = Vec::new();
        if let Some(files) = page.get_mut("files").and_then(Value::as_array_mut) {
            files.retain(|file| {
                let path = file["path"].as_str().unwrap_or_default();
                if reserved(path) {
                    let same = BASE64.encode(CORE);
                    other |= path_key(path) == CORE_PATH && file["base64"] != same.as_str();
                    return false;
                }
                let from = &added["shared"][path];
                let Some(id) = from["id"].as_str() else {
                    return true;
                };
                taken_out.push((
                    path.to_string(),
                    json!({ "id": id, "name": from["name"], "base64": file["base64"] }),
                ));
                false
            });
            if files.is_empty() {
                page.remove("files");
            }
        }
        for (path, mut file) in taken_out {
            let own = file["id"].as_str().unwrap_or_default().to_string();
            // Two pages may bring it, and one of the two may have been edited.
            let id = (1..)
                .map(|number| match number {
                    1 => own.clone(),
                    _ => format!("{own}-{number}"),
                })
                .find(|id| {
                    let mut known = shared.iter().filter(|known| known["id"] == id.as_str());
                    known.all(|known| known["base64"] == file["base64"])
                })
                .unwrap_or_default();
            each_text(page, |from, speaks, text| {
                Some(inward(from, speaks, text, &id, &path)).filter(|new| new != text)
            });
            file["id"] = json!(id);
            if !shared.contains(&file) {
                shared.push(file);
            }
        }
    }
    let Some(all) = bundle.as_object_mut() else {
        return;
    };
    all.remove(ONLY_HERE);
    if !shared.is_empty() {
        all.insert(SHARED.into(), Value::Array(shared));
    }
    if other {
        all.insert(OTHER_RUNTIME.into(), json!(true));
    }
}

/// `bundle`, its pages naming the files it brings by what they hold.
pub fn by_content(bundle: &Value) -> Option<Value> {
    let files = bundle[SHARED].as_array()?;
    let ids: Vec<_> = files
        .iter()
        .map(|file| {
            let (id, content) = (file["id"].as_str(), file["base64"].as_str());
            let content = content.unwrap_or_default().as_bytes();
            let hash = super::repository_resources::sha256(content);
            (id.unwrap_or_default().to_string(), hash)
        })
        .collect();
    let mut named = bundle.clone();
    pages(&mut named).for_each(|page| with_local_ids(page, &ids));
    Some(named)
}

/// The page names the files of the library by their ids of this Kronn.
pub fn with_local_ids(page: &mut Map<String, Value>, ids: &[(String, String)]) {
    // In one pass: an id of there may be another one here.
    each_text(page, |_, _, text| {
        let mut new = String::with_capacity(text.len());
        let mut kept = 0;
        for (at, _) in text.match_indices(LIBRARY) {
            let start = at + LIBRARY.len();
            let end = text[start..].bytes().position(|byte| !in_id(byte));
            let end = end.map_or(text.len(), |end| start + end);
            let to = ids.iter().find(|(from, _)| *from == text[start..end]);
            if let (Some((_, to)), true) = (to, whole(text, at..end)) {
                new.push_str(&text[kept..start]);
                new.push_str(to);
                kept = end;
            }
        }
        new.push_str(&text[kept..]);
        (new != text).then_some(new)
    });
}

#[cfg(test)]
#[path = "page_outside_test.rs"]
mod tests;
