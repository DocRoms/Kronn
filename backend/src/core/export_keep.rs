//! KT-2580 — the values an export masks that a human may keep, one by one.
//!
//! The file is built with everything masked, as always. The values kept are
//! written back at the very end, over that masked file, at their own place: no
//! report, count or other occurrence is ever computed from one. An offer names
//! places and shows the masked text around each, never a value.
//!
//! The export masks a script, a command or a prompt whole. Keeping one value of
//! it writes the rest of that text too, so it is offered only when the masks find
//! nothing left in that rest ([`opened`]), and the offer shows it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::export_literals::{literals, reads_once, with_kept, Literal, MARKERS};
use super::export_secrets::{
    hmac_sha256, keep_key, kind, lower_hex, redact_quick_api, redact_quick_exec,
    redact_quick_prompt, redact_workflow, RedactedField, RedactionError, Resource, REDACTED,
};
use super::redact::redact_for_audit_artifact_extended;
use super::script_code;

/// Values offered for one export; the ones after are counted, and stay masked.
const MAX_CHOICES: usize = 500;
/// Characters shown on each side of a masked value.
const CONTEXT_CHARS: usize = 60;
/// What the text around a value shows in place of any masked one.
const HIDDEN: &str = "•••";
/// What the audit reader writes in place of a value.
const AUDIT_MASK: &str = "***REDACTED***";
/// What the masks read as a reference, not as a value.
const REFERENCE: &str = "{{secret}}";

/// Where an export's file holds the resources of a kind.
const PLACES: &[(&str, &str, &str)] = &[
    ("workflow", "workflow", "referenced_workflows"),
    ("quick_prompt", "quick_prompt", "referenced_quick_prompts"),
    ("quick_api", "quick_api", "referenced_quick_apis"),
    ("quick_exec", "quick_exec", "referenced_quick_execs"),
];

struct Original {
    kind: &'static str,
    id: String,
    name: String,
    value: Value,
    /// Masks another content of this resource, as the export masked this one.
    redact: fn(Value) -> Option<Value>,
}

/// The resources of an export as they were before the masks. It holds secrets:
/// it is never printed nor serialized.
#[derive(Default)]
pub struct Originals(Vec<Original>);

macro_rules! mask {
    ($name:ident, $kind:ty, $label:literal, $redact:path) => {
        /// Masks an item, and remembers it as it was.
        pub fn $name<T: Resource<$kind>>(
            &mut self,
            item: &mut T,
            found: &mut Vec<RedactedField>,
        ) -> Result<(), RedactionError> {
            let value = serde_json::to_value(&*item)
                .map_err(|error| RedactionError::new($label, item.name(), error))?;
            self.0.push(Original {
                kind: $label,
                id: item.id().to_owned(),
                name: item.name().to_owned(),
                value,
                redact: |value| {
                    let mut item: T = serde_json::from_value(value).ok()?;
                    $redact(&mut item, &mut Vec::new()).ok()?;
                    serde_json::to_value(item).ok()
                },
            });
            let before = found.len();
            $redact(item, found)?;
            let original = self.0.last().expect("just pushed");
            narrow_scripts(original, item, found, before)
        }
    };
}

impl Originals {
    mask!(mask_workflow, kind::Workflow, "workflow", redact_workflow);
    mask!(
        mask_quick_prompt,
        kind::QuickPrompt,
        "quick_prompt",
        redact_quick_prompt
    );
    mask!(
        mask_quick_api,
        kind::QuickApi,
        "quick_api",
        redact_quick_api
    );
    mask!(
        mask_quick_exec,
        kind::QuickExec,
        "quick_exec",
        redact_quick_exec
    );
}

/// One masked value of an export, by its place: never the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportKeepChoice {
    /// What to send back to keep it; absent when it cannot be kept. It holds
    /// for this place and this value only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// `workflow`, `workflow_step`, `quick_prompt`, `quick_api` or `quick_exec`.
    pub kind: String,
    pub resource_id: String,
    pub name: String,
    /// Dotted location, as in `RedactedField::field`.
    pub field: String,
    /// The number of the step, from 1, among the steps or the rollback steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step: Option<u32>,
    #[serde(default)]
    pub rollback: bool,
    /// The line, from 1, of a field that holds several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    /// Its rank, from 1, among the values the field holds, when there are several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub occurrence: Option<u32>,
    /// The text of the masked line on each side of the value.
    pub before: String,
    pub after: String,
    /// The file masks the whole text that holds this value: keeping it writes
    /// the rest too, as `ExportKeepOffer::opened` shows at this rank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opens: Option<u32>,
    /// `uncertain_bounds`, `too_large` or `not_text`: why it stays masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
}

/// A value the file holds in clear because its owner kept it, by its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct KeptField {
    pub kind: String,
    pub resource_id: String,
    pub name: String,
    pub field: String,
    /// The number of the step, from 1, among the steps or the rollback steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step: Option<u32>,
    #[serde(default)]
    pub rollback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    /// Its rank, from 1, among the values the field holds, when there are several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub occurrence: Option<u32>,
}

/// What an export offers to keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportKeepOffer {
    pub choices: Vec<ExportKeepChoice>,
    /// The texts a choice opens, every value in them masked.
    pub opened: Vec<String>,
    /// Masked values beyond the ones listed: they stay masked.
    pub not_listed: u32,
    /// The entries asked for that are still offered.
    pub kept: Vec<String>,
    /// Stands for this very content and `kept`: an export that keeps values
    /// names it, and is refused once either changed.
    pub approval: String,
}

/// Why an export that keeps values is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepRefusal {
    /// It names no value to keep.
    Nothing,
    /// The content or the selection is no longer the one shown.
    Changed,
}

impl std::fmt::Display for KeepRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Nothing => "No value to keep was named",
            Self::Changed => {
                "What this export holds, or the values to keep, changed since it was shown"
            }
        })
    }
}

/// The masked values of `file`, and what approves keeping `asked`.
pub fn offer(file: &Value, originals: &Originals, asked: &BTreeSet<String>) -> ExportKeepOffer {
    let mut found = placed(file, originals);
    let mut opened: Vec<String> = Vec::new();
    let mut last = None;
    for placed in found.iter_mut().take(MAX_CHOICES) {
        let Some(text) = placed.opens.take() else {
            continue;
        };
        let place = Some((placed.original, placed.pointer.clone()));
        if place != last {
            opened.push(
                MARKERS
                    .iter()
                    .fold(text, |text, marker| text.replace(marker, HIDDEN)),
            );
            last = place;
        }
        placed.choice.opens = u32::try_from(opened.len() - 1).ok();
    }
    let kept: Vec<String> = found
        .iter()
        .take(MAX_CHOICES)
        .filter_map(|placed| placed.choice.id.clone())
        .filter(|id| asked.contains(id))
        .collect();
    ExportKeepOffer {
        approval: approval(file, originals, &kept),
        kept,
        opened,
        not_listed: found.len().saturating_sub(MAX_CHOICES) as u32,
        choices: found
            .into_iter()
            .take(MAX_CHOICES)
            .map(|placed| placed.choice)
            .collect(),
    }
}

/// Writes the values `asked` back in `file`, each at its place, and lists them
/// by it. Nothing is written unless `approved` stands for this very content
/// and these values.
pub fn keep(
    file: &mut Value,
    originals: &Originals,
    asked: &BTreeSet<String>,
    approved: &str,
) -> Result<(), KeepRefusal> {
    if asked.is_empty() {
        return Err(KeepRefusal::Nothing);
    }
    let found = placed(file, originals);
    let is_kept = |placed: &Placed| {
        let id = placed.choice.id.as_ref();
        id.is_some_and(|id| asked.contains(id))
    };
    let kept: Vec<&Placed> = found
        .iter()
        .take(MAX_CHOICES)
        .filter(|placed| is_kept(placed))
        .collect();
    let ids: Vec<String> = kept
        .iter()
        .filter_map(|placed| placed.choice.id.clone())
        .collect();
    if ids.len() != asked.len() || approval(file, originals, &ids) != approved {
        return Err(KeepRefusal::Changed);
    }
    let mut by_resource: BTreeMap<usize, BTreeSet<(String, usize)>> = BTreeMap::new();
    for placed in &kept {
        by_resource
            .entry(placed.original)
            .or_default()
            .insert((placed.pointer.clone(), placed.rank));
    }
    let mut written = file.clone();
    for (at, values) in &by_resource {
        let original = &originals.0[*at];
        let place = place_of(file, original).ok_or(KeepRefusal::Changed)?;
        let mut masked = file.pointer(&place).ok_or(KeepRefusal::Changed)?.clone();
        for placed in kept.iter().filter(|placed| placed.original == *at) {
            if let (Some(text), Some(field)) = (&placed.opens, masked.pointer_mut(&placed.pointer))
            {
                *field = Value::String(text.clone());
            }
        }
        let restored = with_kept(&original.value, &masked, values).ok_or(KeepRefusal::Changed)?;
        *written.pointer_mut(&place).ok_or(KeepRefusal::Changed)? = restored;
    }
    let listed: Vec<KeptField> = kept.iter().map(|placed| placed.kept_field()).collect();
    let Value::Object(fields) = &mut written else {
        return Err(KeepRefusal::Changed);
    };
    if let Some(Value::Array(rows)) = fields.get_mut("redacted_fields") {
        rows.retain(|row| {
            let mut of_row = found.iter().filter(|placed| placed.is_in(row)).peekable();
            of_row.peek().is_none() || !of_row.all(is_kept)
        });
    }
    let listed = serde_json::to_value(listed).map_err(|_| KeepRefusal::Changed)?;
    fields.insert("kept_fields".to_owned(), listed);
    *file = written;
    Ok(())
}

/// A masked value and where it is.
struct Placed {
    /// Its resource, by its rank in [`Originals`].
    original: usize,
    pointer: String,
    rank: usize,
    /// The masked text to write in place of a field masked whole.
    opens: Option<String>,
    choice: ExportKeepChoice,
}

impl Placed {
    fn kept_field(&self) -> KeptField {
        KeptField {
            kind: self.choice.kind.clone(),
            resource_id: self.choice.resource_id.clone(),
            name: self.choice.name.clone(),
            field: self.choice.field.clone(),
            step: self.choice.step,
            rollback: self.choice.rollback,
            line: self.choice.line,
            occurrence: self.choice.occurrence,
        }
    }

    /// Whether `row` of the masked fields lists this value. A row may name a
    /// place inside the text (JSON in a body) or the object that holds it.
    fn is_in(&self, row: &Value) -> bool {
        let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or_default();
        let (listed, field) = (text("field"), self.choice.field.as_str());
        let under = |path: &str, parent: &str| {
            path.strip_prefix(parent)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        text("kind") == self.choice.kind
            && text("resource_id") == self.choice.resource_id
            && text("name") == self.choice.name
            && row
                .get("line")
                .and_then(Value::as_u64)
                .is_none_or(|line| self.choice.line.map(u64::from) == Some(line))
            && (under(listed, field) || under(field, listed))
    }
}

/// Every masked value of `file`, in the order its resources were masked.
fn placed(file: &Value, originals: &Originals) -> Vec<Placed> {
    let mut found = Vec::new();
    for (at, original) in originals.0.iter().enumerate() {
        let Some(masked) = place_of(file, original).and_then(|place| file.pointer(&place)) else {
            continue;
        };
        let opened = opened(original, masked);
        let values = literals(&original.value, &opened);
        let mut held: BTreeMap<String, usize> = BTreeMap::new();
        for literal in &values {
            *held.entry(literal.pointer.clone()).or_default() += 1;
        }
        for literal in values {
            let mut choice = choice_of(original, &opened, &literal);
            if held[&literal.pointer] > 1 {
                choice.occurrence = u32::try_from(literal.rank + 1).ok();
            }
            let text = opened.pointer(&literal.pointer);
            let opens = text
                .filter(|text| masked.pointer(&literal.pointer) != Some(text))
                .and_then(Value::as_str)
                .map(str::to_owned);
            found.push(Placed {
                original: at,
                pointer: literal.pointer,
                rank: literal.rank,
                opens,
                choice,
            });
        }
    }
    found.sort_by_key(|placed| (placed.original, placed.choice.rollback, placed.choice.step));
    found
}

/// `masked` with, for each text masked whole, the same text where only its
/// values are masked, when both are certain: the audit reader gives the bounds of
/// the values, and the export's own masks, run again on what is left, change
/// nothing of it. Any doubt keeps the text masked whole.
fn opened(original: &Original, masked: &Value) -> Value {
    let mut whole = Vec::new();
    masked_whole(&mut String::new(), &original.value, masked, &mut whole);
    let mut readable: Vec<(String, String)> = whole
        .into_iter()
        .filter_map(|(pointer, text)| {
            let (mut cut, _) = redact_for_audit_artifact_extended(text);
            // `'gh*_•••'` names the kind of token, not the text it replaced.
            if script_code::is_script(&original.value, &pointer) && !reads_once(text, &cut) {
                cut = script_code::whole_texts(&cut, AUDIT_MASK);
            }
            (cut != AUDIT_MASK && reads_once(text, &cut)).then_some((pointer, cut))
        })
        .collect();
    // One text can change how another is read: what is left is asked again.
    while !readable.is_empty() {
        let mut probe = original.value.clone();
        for (pointer, cut) in &readable {
            if let Some(field) = probe.pointer_mut(pointer) {
                *field = Value::String(cut.replace(AUDIT_MASK, REFERENCE));
            }
        }
        let Some(read) = (original.redact)(probe.clone()) else {
            return masked.clone();
        };
        let asked = readable.len();
        readable.retain(|(pointer, _)| read.pointer(pointer) == probe.pointer(pointer));
        if readable.len() == asked {
            break;
        }
    }
    let mut opened = masked.clone();
    for (pointer, cut) in readable {
        if let Some(field) = opened.pointer_mut(&pointer) {
            *field = Value::String(cut.replace(AUDIT_MASK, REDACTED));
        }
    }
    opened
}

/// KT-2126 — a script masked whole keeps its code: only its values are masked,
/// when their bounds are certain ([`opened`], [`script_code::stands_alone`]).
/// `found` names their lines in place of the whole argument.
fn narrow_scripts<T: Serialize + DeserializeOwned>(
    original: &Original,
    item: &mut T,
    found: &mut Vec<RedactedField>,
    before: usize,
) -> Result<(), RedactionError> {
    if found.len() == before {
        return Ok(());
    }
    let failed = |error| RedactionError::new(original.kind, &original.name, error);
    let mut masked = serde_json::to_value(&*item).map_err(failed)?;
    let mut whole = Vec::new();
    masked_whole(&mut String::new(), &original.value, &masked, &mut whole);
    whole.retain(|(pointer, _)| script_code::is_script(&original.value, pointer));
    if whole.is_empty() {
        return Ok(());
    }
    let opened = opened(original, &masked);
    let mut lines: Vec<RedactedField> = Vec::new();
    for (pointer, text) in whole {
        let Some(cut) = opened.pointer(&pointer).and_then(Value::as_str) else {
            continue;
        };
        if cut == REDACTED || !script_code::stands_alone(text, cut, REDACTED) {
            continue;
        }
        let mut rows: Vec<RedactedField> = literals(&original.value, &opened)
            .iter()
            .filter(|literal| literal.pointer == pointer)
            .map(|literal| choice_of(original, &opened, literal))
            .map(|choice| RedactedField {
                kind: choice.kind,
                resource_id: choice.resource_id,
                name: choice.name,
                field: choice.field,
                line: choice.line,
            })
            .collect();
        rows.dedup();
        let (Some(field), false) = (masked.pointer_mut(&pointer), rows.is_empty()) else {
            continue;
        };
        *field = Value::String(cut.to_owned());
        lines.append(&mut rows);
    }
    if lines.is_empty() {
        return Ok(());
    }
    *item = serde_json::from_value(masked).map_err(failed)?;
    let same = |a: &RedactedField, b: &RedactedField| {
        (&a.kind, &a.resource_id, &a.name, &a.field) == (&b.kind, &b.resource_id, &b.name, &b.field)
    };
    let mut listed = found.split_off(before);
    listed.retain(|row| !lines.iter().any(|line| same(row, line)));
    found.append(&mut listed);
    found.append(&mut lines);
    Ok(())
}

/// Every text of `original` that `masked` replaced whole, with its place.
fn masked_whole<'a>(
    pointer: &mut String,
    original: &'a Value,
    masked: &Value,
    found: &mut Vec<(String, &'a str)>,
) {
    let mut under = |token: &str, original: &'a Value, masked: &Value| {
        let length = pointer.len();
        pointer.push('/');
        pointer.push_str(token);
        masked_whole(pointer, original, masked, found);
        pointer.truncate(length);
    };
    match (original, masked) {
        (Value::Object(before), Value::Object(after)) => {
            for (key, value) in before {
                if let Some(masked) = after.get(key) {
                    under(&key.replace('~', "~0").replace('/', "~1"), value, masked);
                }
            }
        }
        (Value::Array(before), Value::Array(after)) => {
            for (index, (value, masked)) in before.iter().zip(after).enumerate() {
                under(&index.to_string(), value, masked);
            }
        }
        (Value::String(text), Value::String(mask)) if mask == REDACTED && text != REDACTED => {
            found.push((pointer.clone(), text));
        }
        _ => {}
    }
}

/// The JSON pointer of a resource in an export's file.
fn place_of(file: &Value, original: &Original) -> Option<String> {
    let (_, root, list) = PLACES.iter().find(|(kind, _, _)| *kind == original.kind)?;
    let is_it = |item: &Value| item.get("id").and_then(Value::as_str) == Some(&original.id);
    if file.get(root).is_some_and(is_it) {
        return Some(format!("/{root}"));
    }
    let at = file.get(list)?.as_array()?.iter().position(is_it)?;
    Some(format!("/{list}/{at}"))
}

fn choice_of(original: &Original, masked: &Value, literal: &Literal) -> ExportKeepChoice {
    let tokens: Vec<String> = literal
        .pointer
        .split('/')
        .skip(1)
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect();
    let mut choice = ExportKeepChoice {
        id: None,
        kind: original.kind.to_owned(),
        resource_id: original.id.clone(),
        name: original.name.clone(),
        field: tokens.join("."),
        step: None,
        rollback: false,
        line: None,
        occurrence: None,
        before: String::new(),
        after: String::new(),
        opens: None,
        refused: None,
    };
    if let ("workflow", [list, index, rest @ ..]) = (original.kind, tokens.as_slice()) {
        if matches!(list.as_str(), "steps" | "on_failure") && !rest.is_empty() {
            let step = original.value.get(list).and_then(|steps| {
                let index: usize = index.parse().ok()?;
                steps.get(index)?.get("name")?.as_str()
            });
            choice.kind = "workflow_step".to_owned();
            choice.name = format!("{} › {}", original.name, step.unwrap_or_default());
            choice.field = rest.join(".");
            choice.step = index.parse::<u32>().ok().map(|index| index + 1);
            choice.rollback = list == "on_failure";
        }
    }
    let text = masked.pointer(&literal.pointer).and_then(Value::as_str);
    if let Some((line, before, after)) = text.and_then(|text| around(text, literal.rank)) {
        (choice.line, choice.before, choice.after) = (line, before, after);
    }
    match &literal.value {
        Ok(value) => {
            let rank = literal.rank.to_string();
            let place = [original.kind, &original.id, &literal.pointer, &rank, value];
            choice.id = Some(tag("choice", &place.map(str::as_bytes)));
        }
        Err(refusal) => choice.refused = Some(refusal.as_str().to_owned()),
    }
    choice
}

/// The line of the marker `rank` in a masked text, and what is on each side.
fn around(masked: &str, rank: usize) -> Option<(Option<u32>, String, String)> {
    let (mut from, mut seen) = (0, 0);
    let (start, end) = loop {
        let (at, length) = MARKERS
            .iter()
            .filter_map(|marker| masked[from..].find(marker).map(|at| (at, marker.len())))
            .min()?;
        let (start, end) = (from + at, from + at + length);
        if seen == rank {
            break (start, end);
        }
        (from, seen) = (end, seen + 1);
    };
    let hide = |text: &str| {
        MARKERS
            .iter()
            .fold(text.to_owned(), |text, marker| text.replace(marker, HIDDEN))
    };
    let before = hide(masked[..start].rsplit('\n').next().unwrap_or_default());
    let after = hide(masked[end..].split('\n').next().unwrap_or_default());
    let cut = before.chars().count().saturating_sub(CONTEXT_CHARS);
    let line = masked.contains('\n').then(|| {
        let above = masked[..start].matches('\n').count();
        u32::try_from(above + 1).unwrap_or(u32::MAX)
    });
    Some((
        line,
        before.chars().skip(cut).collect(),
        after.chars().take(CONTEXT_CHARS).collect(),
    ))
}

/// Stands for the content of `file`, the values it masks and the ones kept.
fn approval(file: &Value, originals: &Originals, kept: &[String]) -> String {
    let mut content = Vec::new();
    write_canonical(file, true, &mut content);
    for original in &originals.0 {
        write_text(original.kind, &mut content);
        write_canonical(&original.value, false, &mut content);
    }
    let kept: BTreeSet<&String> = kept.iter().collect();
    let kept: Vec<u8> = kept
        .iter()
        .flat_map(|id| [id.as_bytes(), &[0]].concat())
        .collect();
    tag("approval", &[&content, &kept])
}

/// A keyed tag of `parts`, each with its length: the key is drawn once per
/// process, so a tag confirms no guess of a value and outlives no restart.
fn tag(what: &str, parts: &[&[u8]]) -> String {
    let mut framed = Vec::new();
    for part in std::iter::once(&what.as_bytes()).chain(parts) {
        framed.extend((part.len() as u64).to_le_bytes());
        framed.extend_from_slice(part);
    }
    lower_hex(&hmac_sha256(keep_key(), &[&framed]))
}

fn write_text(text: &str, out: &mut Vec<u8>) {
    out.extend((text.len() as u64).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

/// `value` with its keys in order: two reads of a map give the same bytes. The
/// time of the export, at the `root`, is no part of what it holds.
fn write_canonical(value: &Value, root: bool, out: &mut Vec<u8>) {
    match value {
        Value::Object(fields) => {
            let fields: BTreeMap<&String, &Value> = fields
                .iter()
                .filter(|(key, _)| !(root && *key == "exported_at"))
                .collect();
            out.push(b'{');
            out.extend((fields.len() as u64).to_le_bytes());
            for (key, value) in fields {
                write_text(key, out);
                write_canonical(value, false, out);
            }
        }
        Value::Array(items) => {
            out.push(b'[');
            out.extend((items.len() as u64).to_le_bytes());
            for item in items {
                write_canonical(item, false, out);
            }
        }
        Value::String(text) => {
            out.push(b'"');
            write_text(text, out);
        }
        scalar => {
            out.push(b'#');
            write_text(&scalar.to_string(), out);
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "export_keep_test.rs"]
mod tests;
