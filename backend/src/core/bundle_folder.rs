//! An export as one folder a person can review (KT-2202): code, prompts, page and data in
//! files of their own, what it uses in folders below it, and a manifest that names them.
//! Two exports never share a file, so a repository keeps several side by side.
//! It sits over the JSON an export gives and an import reads: [`unpack`] gives back what
//! [`pack`] was given, without what belongs to one Kronn only (dates, pins, project) and
//! with LF line ends.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Map, Value};

use super::bundle_readme::{self, Carried, Kept};
use super::data_format;
use super::page_files::{clean_path_within, path_key, INDEX};
use super::page_outside;
use super::workflow_folder::{self, file_stem, script_argument};

/// Path to bytes.
pub type Files = BTreeMap<String, Vec<u8>>;

struct Kind {
    /// Where the JSON export lists them.
    list: &'static str,
    folder: &'static str,
    file: &'static str,
    /// The field that holds a text, and the file it becomes.
    text: Option<(&'static str, &'static str)>,
    /// What only one Kronn decides: left out.
    local: &'static [&'static str],
}

const SAVED: &[&str] = &["created_at", "updated_at", "pinned", "project_id"];

const ARTIFACTS: &str = "artifacts";
const WORKFLOWS: &str = "workflows";
const QUICK_EXECS: &str = "quick-execs";

const KINDS: [Kind; 9] = [
    Kind {
        list: "referenced_workflows",
        folder: WORKFLOWS,
        file: workflow_folder::DEFINITION,
        text: None,
        local: &[
            "created_at",
            "updated_at",
            "pinned",
            "project_id",
            "project_scope",
            "enabled",
        ],
    },
    Kind {
        list: "referenced_artifacts",
        folder: ARTIFACTS,
        file: "artifact.json",
        text: None,
        local: &[],
    },
    Kind {
        list: "referenced_quick_prompts",
        folder: "quick-prompts",
        file: "prompt.json",
        text: Some(("prompt_template", "prompt.md")),
        local: SAVED,
    },
    Kind {
        list: "referenced_quick_apis",
        folder: "quick-apis",
        file: "api.json",
        text: None,
        local: SAVED,
    },
    Kind {
        list: "referenced_quick_execs",
        folder: QUICK_EXECS,
        file: "exec.json",
        text: None,
        local: SAVED,
    },
    Kind {
        list: "referenced_skills",
        folder: "skills",
        file: "skill.json",
        text: Some(("content", "SKILL.md")),
        local: &[],
    },
    Kind {
        list: "referenced_directives",
        folder: "directives",
        file: "directive.json",
        text: Some(("content", "directive.md")),
        local: &[],
    },
    Kind {
        list: "referenced_profiles",
        folder: "profiles",
        file: "profile.json",
        text: Some(("persona_prompt", "profile.md")),
        local: &[],
    },
    // The name the export of a workflow gives its Artifacts.
    Kind {
        list: "referenced_pages",
        folder: ARTIFACTS,
        file: "artifact.json",
        text: None,
        local: &[],
    },
];

/// What an export is about: its field, its manifest, and where its kind is described.
const ROOTS: [(&str, &str, usize); 5] = [
    ("workflow", "kronn-workflow.json", 0),
    ("artifact", "kronn-artifact.json", 1),
    ("quick_prompt", "kronn-quick-prompt.json", 2),
    ("quick_api", "kronn-quick-api.json", 3),
    ("quick_exec", "kronn-quick-exec.json", 4),
];

/// What the manifest asks of the Kronn that opens it: the first version that reads this
/// shape. To raise only with a shape that older ones would misread.
const MINIMUM: &str = "0.16.0";
const MINIMUM_FIELD: &str = "minimum_kronn_version";
/// The language of the README, kept from Kronn to Kronn.
const LANGUAGE_FIELD: &str = "language";

/// The export asks for a later Kronn, whose version is given.
#[derive(Debug)]
pub struct NeedsKronn(pub String);

impl std::fmt::Display for NeedsKronn {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "This export needs Kronn {} or later", self.0)
    }
}

impl std::error::Error for NeedsKronn {}

/// `x.y.z`, and nothing else.
fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.').map(|part| {
        let digits = part.bytes().all(|byte| byte.is_ascii_digit());
        part.parse().ok().filter(|_| digits)
    });
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

/// Refuses what only a later Kronn reads. A build before a release already reads its shape.
fn check_minimum(asked: &Value) -> Result<()> {
    let build = env!("CARGO_PKG_VERSION").split(['-', '+']).next();
    let here = build.and_then(version).max(version(MINIMUM));
    match asked.as_str().and_then(version) {
        None => bail!("{MINIMUM_FIELD} is not a version"),
        asked if asked <= here => Ok(()),
        Some([major, minor, patch]) => Err(NeedsKronn(format!("{major}.{minor}.{patch}")).into()),
    }
}

/// The export with its README: what `kept` says of it, never found in `bundle`, which a
/// browser sends. Only the language goes in the manifest.
pub fn pack_with_readme(mut bundle: Value, kept: &Kept) -> Result<(String, Files)> {
    let envelope = bundle.as_object_mut().context("an export is an object")?;
    envelope.remove(bundle_readme::FIELD);
    envelope.insert(LANGUAGE_FIELD.into(), json!(kept.language));
    page_outside::leave(&mut bundle);
    let field = root_field(&bundle).context("This is no export of Kronn")?;
    let readme = bundle_readme::write(field, &bundle, &kept.language, &kept.around);
    if let Some(envelope) = bundle.as_object_mut() {
        envelope.remove(page_outside::ONLY_HERE);
    }
    let (root, mut files) = pack(bundle)?;
    files.insert(
        format!("{root}/{}", bundle_readme::FILE),
        readme.into_bytes(),
    );
    Ok((root, files))
}

/// The field that holds what the export is about.
pub fn root_field(bundle: &Value) -> Option<&'static str> {
    let mut roots = ROOTS.iter().map(|(field, ..)| *field);
    roots.find(|field| bundle.get(field).is_some())
}

/// The field of the object a file is the manifest of.
pub fn manifest_field(file: &str) -> Option<&'static str> {
    let (field, ..) = ROOTS.iter().find(|(_, manifest, _)| *manifest == file)?;
    Some(field)
}

/// What an import reads where a local field was left out.
fn default_of(field: &str) -> Value {
    match field {
        "created_at" | "updated_at" => json!("1970-01-01T00:00:00Z"),
        "enabled" | "pinned" => json!(false),
        _ => Value::Null,
    }
}

fn json_bytes(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// A checkout may write CRLF: a text is compared and stored with LF.
pub(super) fn with_lf(path: &str, bytes: Vec<u8>) -> Vec<u8> {
    if !bytes.contains(&b'\r') || bytes.contains(&0) || path.ends_with(".bin") {
        return bytes;
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) => text.replace("\r\n", "\n").into_bytes(),
        Err(_) => bytes,
    }
}

/// A file named by the object beside it.
fn named(path: &str) -> Value {
    json!({ "file": path })
}

fn name_of(value: &Value) -> Option<&str> {
    let fields = value.as_object().filter(|fields| fields.len() == 1)?;
    fields.get("file")?.as_str()
}

/// The files of one folder, under names no other file of it has on any system.
#[derive(Default)]
struct Folder {
    files: Files,
    taken: BTreeSet<String>,
}

impl Folder {
    fn put(&mut self, path: &str, bytes: Vec<u8>) -> Value {
        self.files.insert(path.to_string(), with_lf(path, bytes));
        named(path)
    }

    fn free(&mut self, stem: &str) -> String {
        let mut name = stem.to_string();
        for number in 2.. {
            if self.taken.insert(path_key(&name)) {
                break;
            }
            name = format!("{stem}-{number}");
        }
        name
    }

    fn page(&mut self, page: &mut Map<String, Value>) -> Result<()> {
        if let Some(Value::String(html)) = page.get_mut("html") {
            let html = std::mem::take(html).into_bytes();
            page.insert("html".into(), self.put(&format!("page/{INDEX}"), html));
        }
        for file in page
            .get_mut("files")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let path = file["path"].as_str().context("a page file has a path")?;
            let bytes = BASE64
                .decode(file["base64"].as_str().unwrap_or_default())
                .with_context(|| format!("The content of {path} is not valid base64"))?;
            *file = self.put(&format!("page/{path}"), bytes);
        }
        for dataset in page
            .get_mut("datasets")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let stem = self.free(&file_stem(dataset["name"].as_str().unwrap_or_default()));
            // KT-1820 — what it expects is always there, and a file to fill when its values are not.
            if dataset["schema"].is_null() {
                dataset["schema"] = data_format::unknown();
            }
            let series = dataset["kind"] == "time_series";
            let empty = data_format::empty(&dataset["kind"]);
            let points = dataset["points"].as_array().is_some_and(|p| !p.is_empty());
            if dataset["has_current"] != true {
                dataset["current"] = empty.clone();
            }
            if !points {
                dataset["points"] = empty;
            }
            for (field, suffix, kept) in [
                ("schema", ".schema", true),
                ("current", "", !series),
                ("points", ".points", series || points),
            ] {
                if kept {
                    let bytes = json_bytes(&dataset[field])?;
                    dataset[field] = self.put(&format!("data/{stem}{suffix}.json"), bytes);
                } else {
                    dataset[field] = data_format::empty(&Value::from(match field {
                        "points" => "collection",
                        _ => "snapshot",
                    }));
                }
            }
        }
        Ok(())
    }
}

/// An import gives each step a new id: nothing in an export relies on them.
fn without_step_ids(mut value: Value) -> Value {
    for list in ["steps", "on_failure"] {
        let steps = value.get_mut(list).and_then(Value::as_array_mut);
        for step in steps.into_iter().flatten().filter_map(Value::as_object_mut) {
            step.remove("id");
        }
    }
    value
}

/// One object of an export in files of its own, its definition named as in an export, and
/// what belongs to this Kronn only, apart.
pub fn pack_object(field: &str, value: Value) -> Result<(Files, Value)> {
    let kind = kind_of(field)?;
    let mut local = Map::new();
    for name in kind.local {
        if let Some(value) = value.get(*name) {
            local.insert((*name).into(), value.clone());
        }
    }
    Ok((pack_one(kind, value)?, Value::Object(local)))
}

/// What [`pack_object`] was given, from the files below `base` (empty, or with its `/`).
pub fn unpack_object(field: &str, files: &Files, base: &str, local: &Value) -> Result<Value> {
    let kind = kind_of(field)?;
    let reader = Reader {
        files,
        base: base.to_string(),
        named: RefCell::default(),
    };
    let mut value = reader.one(kind.file, kind, &json!({ "folder": "." }))?;
    // What was not there stays absent: a default put in its place would change the approval.
    if let Some(fields) = value.as_object_mut() {
        for name in kind.local {
            match local.get(*name) {
                Some(local) => fields.insert((*name).into(), local.clone()),
                None => fields.remove(*name),
            };
        }
    }
    Ok(value)
}

/// The file that defines the object of `field`.
pub fn definition_file(field: &str) -> Option<&'static str> {
    kind_of(field).ok().map(|kind| kind.file)
}

fn kind_of(field: &str) -> Result<&'static Kind> {
    let (.., kind) = ROOTS
        .iter()
        .find(|(name, ..)| *name == field)
        .with_context(|| format!("{field} has no folder"))?;
    Ok(&KINDS[*kind])
}

fn pack_one(kind: &Kind, mut value: Value) -> Result<Files> {
    let fields = value
        .as_object_mut()
        .with_context(|| format!("{} holds something else than an object", kind.list))?;
    for name in kind.local {
        fields.remove(*name);
    }
    let mut folder = Folder::default();
    match kind.folder {
        WORKFLOWS => {
            let files = workflow_folder::pack(value)?;
            return Ok(files
                .into_iter()
                .map(|(path, text)| {
                    let bytes = with_lf(&path, text.into_bytes());
                    (path, bytes)
                })
                .collect());
        }
        ARTIFACTS => folder.page(fields)?,
        QUICK_EXECS => {
            let program = fields["command"].as_str().unwrap_or_default().to_string();
            if let Some(Value::Array(arguments)) = fields.get_mut("args") {
                if let Some((at, extension)) = script_argument(&program, arguments) {
                    let code = arguments[at].as_str().unwrap_or_default();
                    let bytes = code.as_bytes().to_vec();
                    arguments[at] = folder.put(&format!("script.{extension}"), bytes);
                }
            }
        }
        _ => {}
    }
    if let Some((field, file)) = kind.text {
        if let Some(Value::String(text)) = fields.get_mut(field) {
            let bytes = std::mem::take(text).into_bytes();
            fields.insert(field.into(), folder.put(file, bytes));
        }
    }
    let bytes = json_bytes(&value)?;
    folder.put(kind.file, bytes);
    Ok(folder.files)
}

fn objects(bundle: &Value) -> impl Iterator<Item = &Value> {
    let root = ROOTS.iter().map(|(field, ..)| &bundle[*field]);
    let lists = KINDS.iter().filter_map(|kind| bundle[kind.list].as_array());
    root.chain(lists.flatten())
}

/// The ids of the objects `bundle` carries.
pub fn ids(bundle: &Value) -> BTreeSet<String> {
    objects(bundle)
        .filter_map(|object| Some(object["id"].as_str()?.to_string()))
        .collect()
}

/// `bundle` with each object under its id of `first`, wherever and however a text writes it,
/// and in an order those ids give. Two objects never end under one id.
pub fn with_ids(bundle: &mut Value, first: &BTreeMap<String, String>) {
    let here = ids(bundle);
    let mut used = here.clone();
    // Anything shorter could be a word of a text.
    let written: Vec<(String, &String)> = here
        .iter()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .map(|id| {
            let other = first.get(id).filter(|to| used.insert((*to).clone()));
            (id.to_ascii_lowercase(), other.unwrap_or(id))
        })
        .collect();
    each_text(bundle, &mut |text| {
        for (from, to) in &written {
            let lower = text.to_ascii_lowercase();
            let places: Vec<usize> = lower.match_indices(from).map(|(at, _)| at).collect();
            for at in places.into_iter().rev() {
                text.replace_range(at..at + from.len(), to);
            }
        }
    });
    for list in KINDS.iter().map(|kind| kind.list).chain(["cited"]) {
        if let Some(list) = bundle.get_mut(list).and_then(Value::as_array_mut) {
            list.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        }
    }
}

fn each_text(value: &mut Value, change: &mut impl FnMut(&mut String)) {
    match value {
        Value::String(text) => change(text),
        Value::Array(list) => list.iter_mut().for_each(|value| each_text(value, change)),
        Value::Object(fields) => fields
            .iter_mut()
            .for_each(|(_, value)| each_text(value, change)),
        _ => {}
    }
}

/// The export `bundle` as files, all in the folder given with them.
pub fn pack(mut bundle: Value) -> Result<(String, Files)> {
    let envelope = bundle.as_object_mut().context("an export is an object")?;
    // An export made twice is the same one.
    envelope.remove("exported_at");
    // Nor is the project an object is in, here, anything to another Kronn.
    for cited in envelope
        .get_mut("cited")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        cited.remove("project");
    }
    let mut files = Files::new();
    let (field, manifest, kind) = ROOTS
        .iter()
        .find(|(field, ..)| envelope.contains_key(*field))
        .context("This is no export of Kronn")?;
    let value = without_step_ids(envelope[*field].take());
    let root = label(&value);
    for (path, bytes) in pack_one(&KINDS[*kind], value)? {
        files.insert(format!("{root}/{path}"), bytes);
    }
    envelope.insert((*field).into(), json!({ "folder": "." }));
    envelope.insert(MINIMUM_FIELD.into(), json!(MINIMUM));
    for kind in &KINDS {
        let mut taken = Folder::default();
        let list = envelope.get_mut(kind.list).and_then(Value::as_array_mut);
        for value in list.into_iter().flatten() {
            let object = without_step_ids(value.take());
            let folder = format!("{}/{}", kind.folder, taken.free(&label(&object)));
            for (path, bytes) in pack_one(kind, object)? {
                files.insert(format!("{root}/{folder}/{path}"), bytes);
            }
            *value = json!({ "folder": folder });
        }
    }
    files.insert(format!("{root}/{manifest}"), json_bytes(&bundle)?);
    Ok((root, files))
}

/// The folder an object is named after.
fn label(value: &Value) -> String {
    let name = ["slug", "name", "id"]
        .iter()
        .find_map(|field| value[*field].as_str());
    file_stem(name.unwrap_or_default())
}

struct Reader<'a> {
    files: &'a Files,
    /// The folder of the export, and its `/`.
    base: String,
    /// Every file read because another names it.
    named: RefCell<workflow_folder::Named>,
}

impl Reader<'_> {
    fn bytes(&self, by: &str, path: &str) -> Result<Vec<u8>> {
        let at = format!("{}{path}", self.base);
        let bytes = self
            .files
            .get(&at)
            .ok_or_else(|| anyhow!("{by} names '{path}', which is not there"))?;
        let mut named = self.named.borrow_mut();
        named.read(bytes.len())?;
        named.paths.insert(at);
        Ok(with_lf(path, bytes.clone()))
    }

    fn text(&self, by: &str, path: &str) -> Result<String> {
        String::from_utf8(self.bytes(by, path)?).map_err(|_| anyhow!("'{path}' is not UTF-8 text"))
    }

    fn json(&self, by: &str, path: &str) -> Result<Value> {
        serde_json::from_str(&self.text(by, path)?)
            .with_context(|| format!("'{path}' is not valid JSON"))
    }

    fn page(&self, by: &str, own: &str, page: &mut Map<String, Value>) -> Result<()> {
        let list = page.get_mut("files").and_then(Value::as_array_mut);
        for file in list.into_iter().flatten() {
            let path = name_of(file).unwrap_or_default();
            let Some(inner) = path.strip_prefix("page/") else {
                bail!("{by} lists a page file outside its page folder: '{path}'");
            };
            let bytes = self.bytes(by, &format!("{own}{path}"))?;
            *file = json!({ "path": inner, "base64": BASE64.encode(bytes) });
        }
        let list = page.get_mut("datasets").and_then(Value::as_array_mut);
        for dataset in list.into_iter().flatten() {
            for field in ["schema", "current", "points"] {
                if let Some(path) = name_of(&dataset[field]).map(|path| format!("{own}{path}")) {
                    dataset[field] = self.json(by, &path)?;
                }
            }
            if dataset["schema"] == data_format::unknown() {
                dataset["schema"] = Value::Null;
            }
            // A value written by hand in the empty file counts as one.
            let current = std::mem::take(&mut dataset["current"]);
            let filled = dataset["has_current"] == true
                || ![Value::Null, data_format::empty(&dataset["kind"])].contains(&current);
            if filled {
                dataset["has_current"] = true.into();
                dataset["current"] = current;
            }
        }
        Ok(())
    }

    fn one(&self, manifest: &str, kind: &Kind, value: &Value) -> Result<Value> {
        let folder = value["folder"]
            .as_str()
            .filter(|folder| !folder.split('/').any(|part| part == ".."))
            .with_context(|| format!("{manifest} names an object without its folder"))?;
        let own = match folder {
            "." => String::new(),
            folder => format!("{folder}/"),
        };
        let by = format!("{own}{}", kind.file);
        let mut value = self.json(manifest, &by)?;
        if kind.folder == WORKFLOWS {
            let prefix = format!("{}{own}", self.base);
            let mut files = workflow_folder::Files::new();
            let mut all = self.named.borrow_mut();
            for (path, bytes) in self.files {
                let Some(path) = path.strip_prefix(&prefix) else {
                    continue;
                };
                all.read(bytes.len())?;
                // A file nothing names may be anything.
                if let Ok(text) = String::from_utf8(with_lf(path, bytes.clone())) {
                    files.insert(path.to_string(), text);
                }
            }
            let before = std::mem::take(&mut all.paths);
            value = workflow_folder::unpack_named(&files, &mut all)
                .with_context(|| folder.to_string())?;
            let named = std::mem::replace(&mut all.paths, before);
            let named = named.into_iter().map(|path| format!("{prefix}{path}"));
            all.paths.extend(named);
        }
        let fields = value
            .as_object_mut()
            .with_context(|| format!("'{by}' is not an object"))?;
        if kind.folder == ARTIFACTS {
            self.page(&by, &own, fields)?;
        }
        let field = match kind.folder {
            ARTIFACTS => Some("html"),
            _ => kind.text.map(|(field, _)| field),
        };
        let mut texts: Vec<&mut Value> = Vec::new();
        for (name, value) in fields.iter_mut() {
            if Some(name.as_str()) == field {
                texts.push(value);
            } else if kind.folder == QUICK_EXECS && name == "args" {
                texts.extend(value.as_array_mut().into_iter().flatten());
            }
        }
        for text in texts {
            if let Some(path) = name_of(text).map(|path| format!("{own}{path}")) {
                *text = Value::String(self.text(&by, &path)?);
            }
        }
        for name in kind.local {
            fields.entry(*name).or_insert_with(|| default_of(name));
        }
        Ok(value)
    }
}

/// The manifests among `files`, but what another export holds.
pub fn manifests(files: &Files) -> Vec<&str> {
    outermost(files.keys().map(String::as_str))
}

/// The manifests among `paths`, but those below the folder of another.
pub fn outermost<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let folder = |path: &'a str| path.rfind('/').map_or("", |at| &path[..=at]);
    let found: Vec<&str> = paths
        .filter(|path| manifest_field(&path[folder(path).len()..]).is_some())
        .collect();
    let folders: BTreeSet<&str> = found.iter().map(|path| folder(path)).collect();
    found
        .into_iter()
        .filter(|path| {
            let own = folder(path);
            let parent = own.trim_end_matches('/');
            let mut above = parent.match_indices('/').map(|(at, _)| &own[..=at]);
            !above.any(|above| folders.contains(above)) && (own.is_empty() || !folders.contains(""))
        })
        .collect()
}

/// The JSON export whose manifest is at `path`. A file nothing names is ignored.
pub fn unpack(files: &Files, path: &str) -> Result<Value> {
    Ok(unpack_named(files, path)?.0)
}

/// [`unpack`], and every file it read because the manifest or a file it names does.
pub fn unpack_named(files: &Files, path: &str) -> Result<(Value, BTreeSet<String>)> {
    let (base, manifest) = path.split_at(path.rfind('/').map_or(0, |at| at + 1));
    let (field, _, kind) = ROOTS
        .iter()
        .find(|(_, file, _)| *file == manifest)
        .with_context(|| format!("'{path}' is no manifest of an export"))?;
    let reader = Reader {
        files,
        base: base.to_string(),
        named: RefCell::default(),
    };
    let mut bundle = reader.json("This export", manifest)?;
    // Before the rest, which a later Kronn may write otherwise.
    if let Some(asked) = bundle.get(MINIMUM_FIELD) {
        check_minimum(asked)?;
    }
    let envelope = bundle
        .as_object_mut()
        .filter(|envelope| envelope.contains_key(*field))
        .with_context(|| format!("'{path}' names nothing Kronn can import"))?;
    envelope.remove(MINIMUM_FIELD);
    let language = envelope.remove(LANGUAGE_FIELD);
    envelope.remove(bundle_readme::FIELD);
    let readme = format!("{base}{}", bundle_readme::FILE);
    let text = files.get(&readme);
    if text.is_some() || language.is_some() {
        let kept = Carried {
            language: language
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            around: match text {
                Some(bytes) => Some(bundle_readme::read(&readme, bytes)?),
                None => None,
            },
        };
        envelope.insert(bundle_readme::FIELD.into(), json!(kept));
    }
    envelope[*field] = reader.one(manifest, &KINDS[*kind], &json!({ "folder": "." }))?;
    for kind in &KINDS {
        let list = envelope.get_mut(kind.list).and_then(Value::as_array_mut);
        for value in list.into_iter().flatten() {
            *value = reader.one(manifest, kind, value)?;
        }
    }
    envelope.insert("exported_at".into(), default_of("created_at"));
    page_outside::come_back(&mut bundle);
    Ok((bundle, reader.named.into_inner().paths))
}

/// Long enough for the longest path of a page file in its folder.
const LONGEST_PATH: usize = 400;

/// Takes the files of an archive or a directory one by one, and refuses by name what could
/// not be written as is on every system.
#[derive(Default)]
pub struct Collected {
    pub files: Files,
    taken: BTreeMap<String, String>,
    bytes: usize,
}

/// What systems leave beside the files of a person.
fn litter(path: &str) -> bool {
    path.split('/')
        .any(|part| part == "__MACOSX" || part.starts_with('.') && part != "..")
}

impl Collected {
    /// The path to keep, or `None` for a file to leave.
    pub fn accept(&self, asked: &str) -> Result<Option<String>, String> {
        if litter(asked.trim_start_matches("./")) {
            return Ok(None);
        }
        clean_path_within(asked, LONGEST_PATH).map(Some)
    }

    /// The bytes still accepted.
    pub fn room(&self, limit: usize) -> usize {
        limit.saturating_sub(self.bytes)
    }

    pub fn add(&mut self, path: String, bytes: Vec<u8>) -> Result<(), String> {
        let key = path_key(&path);
        if let Some(other) = self.taken.get(&key) {
            return Err(format!(
                "'{path}' and '{other}' are one file on some systems"
            ));
        }
        self.bytes += bytes.len();
        self.taken.insert(key, path.clone());
        self.files.insert(path, bytes);
        Ok(())
    }

    /// Every file, once no path is at once a file and a folder.
    pub fn finish(self) -> Result<Files, String> {
        for (key, path) in &self.taken {
            for (at, _) in key.match_indices('/') {
                if let Some(other) = self.taken.get(&key[..at]) {
                    return Err(format!(
                        "'{other}' is both a file and the folder of '{path}'"
                    ));
                }
            }
        }
        Ok(self.files)
    }
}
