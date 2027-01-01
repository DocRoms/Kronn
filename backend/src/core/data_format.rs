//! KT-1820 (#1068) — what data an Artifact expects, read from the data it holds: names and types,
//! never a value, an example or a constant.
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// An object with more keys than that is taken for a map: its keys are its data.
const MOST_FIELDS: usize = 60;

/// A field the format names, for the person to read before the file leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Where it is: its names joined by `/`, `*` for an item of a list or of a map.
    pub path: String,
    pub types: Vec<String>,
    /// An object whose keys are data: none of them is in the format.
    pub map: bool,
}

#[derive(Default)]
struct Shape {
    types: BTreeSet<&'static str>,
    fields: BTreeMap<String, Shape>,
    items: Option<Box<Shape>>,
    entries: Option<Box<Shape>>,
}

/// The JSON Schema of `values`, which are all of one dataset. `maps` are the paths a person says
/// are maps.
pub fn infer<'a>(values: impl IntoIterator<Item = &'a Value>, maps: &BTreeSet<String>) -> Value {
    shape(values, maps).schema()
}

/// What a folder says of a dataset whose format nobody knows: a program exported it, and no one
/// was shown the names its values hold.
pub fn unknown() -> Value {
    json!({ "$comment": "No format is declared for this dataset" })
}

/// A dataset of this kind without any value: what a person fills by hand.
pub fn empty(kind: &Value) -> Value {
    match kind.as_str() {
        Some("collection" | "time_series") => json!([]),
        _ => Value::Null,
    }
}

/// What a schema may hold beside names and types: values.
const VALUES: [&str; 5] = ["const", "default", "enum", "example", "examples"];

/// `schema` as an export carries it: its names and its types, never a value it cites.
pub fn bare(schema: &Value) -> Value {
    // Under these, the keys are names of fields, not words of the schema.
    const NAMED: [&str; 5] = [
        "properties",
        "patternProperties",
        "$defs",
        "definitions",
        "dependentSchemas",
    ];
    match schema {
        Value::Object(words) => Value::Object(
            words
                .iter()
                .filter(|(word, _)| !VALUES.contains(&word.as_str()))
                .map(|(word, value)| {
                    let value = match value {
                        Value::Object(fields) if NAMED.contains(&word.as_str()) => {
                            let bare = fields
                                .iter()
                                .map(|(name, field)| (name.clone(), bare(field)));
                            Value::Object(bare.collect())
                        }
                        value => bare(value),
                    };
                    (word.clone(), value)
                })
                .collect(),
        ),
        Value::Array(several) => Value::Array(several.iter().map(bare).collect()),
        other => other.clone(),
    }
}

/// The fields [`infer`] names for the same `values`, in their order.
pub fn fields(format: &Value) -> Vec<Field> {
    let mut found = Vec::new();
    walk(format, String::new(), &mut found);
    found
}

fn walk(format: &Value, path: String, found: &mut Vec<Field>) {
    let under = |name: &str| match path.as_str() {
        "" => name.to_owned(),
        path => format!("{path}/{name}"),
    };
    let types = match &format["type"] {
        Value::String(one) => vec![one.clone()],
        Value::Array(several) => several
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    let entries = format.get("additionalProperties").filter(|e| e.is_object());
    found.push(Field {
        path: path.clone(),
        types,
        map: entries.is_some(),
    });
    for (name, field) in format["properties"].as_object().into_iter().flatten() {
        walk(field, under(&escaped(name)), found);
    }
    for inner in entries.into_iter().chain(format.get("items")) {
        walk(inner, under("*"), found);
    }
}

fn shape<'a>(values: impl IntoIterator<Item = &'a Value>, maps: &BTreeSet<String>) -> Shape {
    let mut shape = Shape::default();
    for value in values {
        shape.read(value);
    }
    shape.settle("", maps);
    shape
}

/// A name as one piece of a path.
fn escaped(name: &str) -> String {
    name.replace('~', "~0")
        .replace('/', "~1")
        .replace('*', "~2")
}

/// A name a person gives a field. Anything else, a number, a date, an address, `owner/repo`, is
/// data used as a key.
fn names_a_field(key: &str) -> bool {
    let starts = key
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '$'));
    let hex = key.len() >= 16 && key.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    starts
        && !hex
        && crate::core::redact::redact_secrets(key) == key
        && key.chars().count() <= 64
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$' | ' '))
}

impl Shape {
    fn read(&mut self, value: &Value) {
        self.types.insert(match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(number) if number.is_f64() => "number",
            Value::Number(_) => "integer",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        });
        match value {
            Value::Array(list) => {
                let items = self.items.get_or_insert_default();
                list.iter().for_each(|item| items.read(item));
            }
            Value::Object(fields) => {
                for (name, field) in fields {
                    self.fields.entry(name.clone()).or_default().read(field);
                }
            }
            _ => {}
        }
    }

    fn merge(&mut self, other: Shape) {
        self.types.extend(other.types);
        for (name, field) in other.fields {
            self.fields.entry(name).or_default().merge(field);
        }
        for (mine, theirs) in [
            (&mut self.items, other.items),
            (&mut self.entries, other.entries),
        ] {
            if let Some(theirs) = theirs {
                mine.get_or_insert_default().merge(*theirs);
            }
        }
    }

    /// Turns the objects whose keys are data into maps, the outer ones first: what their
    /// entries share is read once they are merged.
    fn settle(&mut self, path: &str, maps: &BTreeSet<String>) {
        let under = |name: &str| match path {
            "" => name.to_owned(),
            path => format!("{path}/{name}"),
        };
        if maps.contains(path)
            || self.fields.len() > MOST_FIELDS
            || self.fields.keys().any(|key| !names_a_field(key))
        {
            let entries = self.entries.get_or_insert_default();
            for (_, field) in std::mem::take(&mut self.fields) {
                entries.merge(field);
            }
        }
        for (name, field) in &mut self.fields {
            field.settle(&under(&escaped(name)), maps);
        }
        for inner in [&mut self.items, &mut self.entries].into_iter().flatten() {
            inner.settle(&under("*"), maps);
        }
    }

    fn schema(&self) -> Value {
        let mut types = self.types.clone();
        if types.contains("number") {
            types.remove("integer");
        }
        let mut schema = Map::new();
        match types.len() {
            0 => {}
            1 => {
                schema.insert("type".into(), json!(types.first()));
            }
            _ => {
                schema.insert("type".into(), json!(types));
            }
        }
        if !self.fields.is_empty() {
            let fields = self.fields.iter().map(|(k, f)| (k.clone(), f.schema()));
            schema.insert("properties".into(), Value::Object(fields.collect()));
        }
        if let Some(entries) = &self.entries {
            schema.insert("additionalProperties".into(), entries.schema());
        }
        if let Some(items) = &self.items {
            schema.insert("items".into(), items.schema());
        }
        Value::Object(schema)
    }
}

#[cfg(test)]
#[path = "data_format_test.rs"]
mod tests;
