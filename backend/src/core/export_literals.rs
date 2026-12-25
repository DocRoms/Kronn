//! KT-2580 — the values an export masked, one entry each, so that a human may
//! keep one of them as typed.
//!
//! The readers of [`crate::core::export_secrets`] are not asked what they
//! masked: the resource is compared with its masked copy. The text a mask left
//! around its markers gives the bounds of what it took out, and a bound that
//! could be read in two ways offers nothing: the value stays masked and says why.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::core::export_secrets::REDACTED;

/// What the masks write in place of a value.
pub(crate) const MARKERS: [&str; 2] = [REDACTED, "***REDACTED***"];
/// Beyond this a value is not one a human reads before keeping it.
pub const MAX_LITERAL_CHARS: usize = 4_096;

/// Why a masked value cannot be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The text around the mask does not say where the value starts and ends.
    UncertainBounds,
    /// Several lines, or longer than what is shown.
    TooLarge,
    /// The mask replaced something other than a text.
    NotText,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UncertainBounds => "uncertain_bounds",
            Self::TooLarge => "too_large",
            Self::NotText => "not_text",
        }
    }
}

/// One masked value of a resource.
#[derive(Clone, PartialEq, Eq)]
pub struct Literal {
    /// JSON pointer of its field in the resource.
    pub pointer: String,
    /// Its rank among the values masked in that field, from 0.
    pub rank: usize,
    /// The value, or why it is not offered.
    pub value: Result<String, Refusal>,
}

/// Never prints the value.
impl std::fmt::Debug for Literal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Literal")
            .field("pointer", &self.pointer)
            .field("rank", &self.rank)
            .field("refused", &self.value.as_ref().err())
            .finish_non_exhaustive()
    }
}

/// The values `masked` took out of `original`, in document order.
pub fn literals(original: &Value, masked: &Value) -> Vec<Literal> {
    let mut found = Vec::new();
    compare(&mut String::new(), original, masked, &mut found);
    found
}

/// `masked` with each value of `keep` (pointer and rank) as it is in `original`;
/// `None` when one of them is not offered. Every other value stays masked.
pub(crate) fn with_kept(
    original: &Value,
    masked: &Value,
    keep: &BTreeSet<(String, usize)>,
) -> Option<Value> {
    let mut by_field: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for (pointer, rank) in keep {
        by_field.entry(pointer).or_default().insert(*rank);
    }
    let offered: BTreeSet<(String, usize)> = literals(original, masked)
        .into_iter()
        .filter(|literal| literal.value.is_ok())
        .map(|literal| (literal.pointer, literal.rank))
        .collect();
    if !keep.is_subset(&offered) {
        return None;
    }
    let mut written = masked.clone();
    for (pointer, ranks) in by_field {
        let text = original.pointer(pointer)?.as_str()?;
        let field = written.pointer_mut(pointer)?;
        let cut = Cut::of(field.as_str()?);
        let values = cut.values(text)?;
        let mut kept = cut.texts[0].to_string();
        for (rank, value) in values.iter().enumerate() {
            kept.push_str(if ranks.contains(&rank) {
                value
            } else {
                cut.markers[rank]
            });
            kept.push_str(cut.texts[rank + 1]);
        }
        *field = Value::String(kept);
    }
    Some(written)
}

/// Whether `masked` says without a doubt what each of its markers replaced.
pub(crate) fn reads_once(original: &str, masked: &str) -> bool {
    Cut::of(masked).values(original).is_some()
}

fn compare(pointer: &mut String, original: &Value, masked: &Value, found: &mut Vec<Literal>) {
    if original == masked {
        return;
    }
    let refuse = |pointer: &str, rank, why| Literal {
        pointer: pointer.to_string(),
        rank,
        value: Err(why),
    };
    match (original, masked) {
        (Value::Object(before), Value::Object(after)) if before.keys().eq(after.keys()) => {
            for (key, value) in before {
                let key_token = key.replace('~', "~0").replace('/', "~1");
                descend(pointer, &key_token, value, &after[key], found);
            }
        }
        (Value::Array(before), Value::Array(after)) if before.len() == after.len() => {
            for (index, (value, masked)) in before.iter().zip(after).enumerate() {
                descend(pointer, &index.to_string(), value, masked, found);
            }
        }
        (Value::String(before), Value::String(after)) => {
            let cut = Cut::of(after);
            match cut.values(before) {
                Some(values) => {
                    for (rank, value) in values.into_iter().enumerate() {
                        let shown = value.chars().count() <= MAX_LITERAL_CHARS
                            && !value.chars().any(|c| c.is_control() && c != '\t');
                        found.push(Literal {
                            pointer: pointer.clone(),
                            rank,
                            value: if shown {
                                Ok(value.to_string())
                            } else {
                                Err(Refusal::TooLarge)
                            },
                        });
                    }
                }
                // A change with no marker is not a mask that can be undone.
                None => {
                    for rank in 0..cut.markers.len().max(1) {
                        found.push(refuse(pointer, rank, Refusal::UncertainBounds));
                    }
                }
            }
        }
        _ => found.push(refuse(pointer, 0, Refusal::NotText)),
    }
}

fn descend(
    pointer: &mut String,
    token: &str,
    original: &Value,
    masked: &Value,
    found: &mut Vec<Literal>,
) {
    let length = pointer.len();
    pointer.push('/');
    pointer.push_str(token);
    compare(pointer, original, masked, found);
    pointer.truncate(length);
}

/// A masked text cut at its markers: `texts` holds one more entry than `markers`.
struct Cut<'a> {
    texts: Vec<&'a str>,
    markers: Vec<&'static str>,
}

impl<'a> Cut<'a> {
    fn of(masked: &'a str) -> Self {
        let (mut texts, mut markers, mut rest) = (Vec::new(), Vec::new(), masked);
        while let Some((at, marker)) = MARKERS
            .iter()
            .filter_map(|marker| rest.find(marker).map(|at| (at, *marker)))
            .min_by_key(|(at, _)| *at)
        {
            texts.push(&rest[..at]);
            markers.push(marker);
            rest = &rest[at + marker.len()..];
        }
        texts.push(rest);
        Self { texts, markers }
    }

    /// What each marker replaced in `original`; `None` unless exactly one reading
    /// gives `original` back. The leftmost and the rightmost place of every text
    /// between two markers are then the same, so each is found in linear time.
    fn values<'o>(&self, original: &'o str) -> Option<Vec<&'o str>> {
        // A marker already in the original is not one the mask wrote.
        if self.markers.is_empty() || MARKERS.iter().any(|marker| original.contains(marker)) {
            return None;
        }
        let (first, last) = (self.texts.first()?, self.texts.last()?);
        let between = &self.texts[1..self.texts.len() - 1];
        let start = first.len();
        let end = original.len().checked_sub(last.len())?;
        if start >= end || !original.starts_with(first) || !original.ends_with(last) {
            return None;
        }
        // Two values with no text between them have no bound.
        if between.iter().any(|text| text.is_empty()) {
            return None;
        }
        let mut leftmost = Vec::with_capacity(between.len());
        let mut from = start;
        for text in between {
            from = after_one_char(original, from, end)?;
            let at = from + original.get(from..end)?.find(text)?;
            leftmost.push(at);
            from = at + text.len();
        }
        after_one_char(original, from, end)?;
        let mut to = end;
        for (text, left) in between.iter().zip(&leftmost).rev() {
            to = before_one_char(original, start, to)?;
            let at = start + original.get(start..to)?.rfind(text)?;
            if at != *left {
                return None;
            }
            to = at;
        }
        let mut values = Vec::with_capacity(self.markers.len());
        let mut from = start;
        for (text, at) in between.iter().zip(&leftmost) {
            values.push(original.get(from..*at)?);
            from = at + text.len();
        }
        values.push(original.get(from..end)?);
        Some(values)
    }
}

/// The place after the character at `from`, when it ends by `end`.
fn after_one_char(text: &str, from: usize, end: usize) -> Option<usize> {
    let next = from + text.get(from..end)?.chars().next()?.len_utf8();
    Some(next)
}

/// The place before the character that ends at `to`, when it starts from `start`.
fn before_one_char(text: &str, start: usize, to: usize) -> Option<usize> {
    let previous = to - text.get(start..to)?.chars().next_back()?.len_utf8();
    Some(previous)
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "export_literals_test.rs"]
mod tests;
