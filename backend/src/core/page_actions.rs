//! The buttons of an Artifact: the action blocks its HTML declares, read and
//! pointed at other objects without touching the rest of the page.

use std::collections::BTreeSet;

use serde_json::Value;

/// Extract `(action_ref, json_body)` pairs from `<script
/// type="application/kronn-action" data-action-id="...">...</script>` blocks.
/// A hand-rolled scanner (not a full HTML parser or `regex`) is deliberate:
/// Page HTML is author-controlled (bounded only by a 24 MiB safety guard), the block shape is
/// fixed, so a tag/attribute scan is sufficient and keeps this dependency
/// footprint at zero. `to_ascii_lowercase` (not `to_lowercase`) preserves
/// byte offsets even when the surrounding HTML contains non-ASCII text.
pub fn page_action_block_ranges(html: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let lower = html.to_ascii_lowercase();
    let mut blocks = Vec::new();
    let mut cursor = 0usize;
    while let Some(open_rel) = lower[cursor..].find("<script") {
        let open = cursor + open_rel;
        let after_name = open + "<script".len();
        if !lower[after_name..]
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_whitespace() || character == '>')
        {
            cursor = after_name;
            continue;
        }
        let Some(tag_end) = find_tag_end(html, after_name) else {
            break;
        };
        let opening_tag = &html[open..=tag_end];
        let body_start = tag_end + 1;
        let Some(close_rel) = lower[body_start..].find("</script>") else {
            break;
        };
        let body_end = body_start + close_rel;
        cursor = body_end + "</script>".len();
        if !extract_attribute(opening_tag, "type").is_some_and(|value| {
            value
                .trim()
                .eq_ignore_ascii_case("application/kronn-action")
        }) {
            continue;
        }
        let Some(action_ref) = extract_attribute(opening_tag, "data-action-id") else {
            continue;
        };
        let action_ref = action_ref.trim();
        if !valid_action_ref(action_ref) {
            continue;
        }
        blocks.push((action_ref.to_string(), body_start..body_end));
    }
    blocks
}

fn find_tag_end(tag: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, character) in tag[start..].char_indices() {
        match (quote, character) {
            (Some(active), current) if current == active => quote = None,
            (None, '\'' | '"') => quote = Some(character),
            (None, '>') => return Some(start + offset),
            _ => {}
        }
    }
    None
}

fn extract_attribute(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut cursor = tag.find(char::is_whitespace).unwrap_or(tag.len());
    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || matches!(bytes[cursor], b'>' | b'/') {
            break;
        }
        let attribute_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_alphanumeric()
                || matches!(bytes[cursor], b'-' | b'_' | b':' | b'.'))
        {
            cursor += 1;
        }
        if cursor == attribute_start {
            cursor += 1;
            continue;
        }
        let attribute_name = &tag[attribute_start..cursor];
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'=' {
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || !matches!(bytes[cursor], b'\'' | b'"') {
            continue;
        }
        let quote = bytes[cursor];
        cursor += 1;
        let value_start = cursor;
        while cursor < bytes.len() && bytes[cursor] != quote {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            return None;
        }
        let value = &tag[value_start..cursor];
        cursor += 1;
        if attribute_name.eq_ignore_ascii_case(name) {
            return Some(value.to_string());
        }
    }
    None
}

fn valid_action_ref(action_ref: &str) -> bool {
    !action_ref.is_empty()
        && action_ref.len() <= 256
        && action_ref
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~'))
}

/// Each declared action once, as the page runs it: the first block of an id.
/// `(kind, target_id, where, body)`; a block Kronn cannot read is left out.
fn declared(html: &str) -> Vec<(&'static str, String, std::ops::Range<usize>, Value)> {
    let mut seen = BTreeSet::new();
    page_action_block_ranges(html)
        .into_iter()
        .filter(|(reference, _)| seen.insert(reference.clone()))
        .filter_map(|(_, range)| {
            let body: Value = serde_json::from_str(&html[range.clone()]).ok()?;
            let kind = match body["kind"].as_str()? {
                "workflow" => "workflow",
                "quick_prompt" => "quick_prompt",
                "quick_api" => "quick_api",
                "quick_exec" => "quick_exec",
                _ => return None,
            };
            let target = body["target_id"].as_str()?.trim().to_string();
            (!target.is_empty()).then_some((kind, target, range, body))
        })
        .collect()
}

/// The `(kind, id)` the page's buttons run, each once.
pub fn declared_targets(html: &str) -> Vec<(&'static str, String)> {
    let mut seen = BTreeSet::new();
    declared(html)
        .into_iter()
        .map(|(kind, target, _, _)| (kind, target))
        .filter(|key| seen.insert(key.clone()))
        .collect()
}

/// `html` with each button whose target `copy` knows pointed at that copy, in
/// `project_id`. Every other button and every other text stay as they are.
pub fn retarget(
    html: &str,
    project_id: Option<&str>,
    copy: &dyn Fn(&str, &str) -> Option<String>,
) -> String {
    let mut output = html.to_owned();
    for (kind, target, range, mut body) in declared(html).into_iter().rev() {
        let Some(id) = copy(kind, &target) else {
            continue;
        };
        body["target_id"] = id.into();
        if body["project_id"].is_string() {
            body["project_id"] = project_id.into();
        }
        // A literal `<` could close the script element.
        output.replace_range(range, &body.to_string().replace('<', "\\u003c"));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<p>old</p><script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"old","project_id":"p1","values":[{"name":"n","value":"<b>"}]}</script>
<script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"ignored"}</script>
<script type="application/kronn-action" data-action-id="ask">{"kind":"quick_prompt","target_id":"old"}</script>
<script type="application/kronn-action" data-action-id="bad">{</script>
<script>const text = "0ceb120c-0000-4000-8000-000000000001 old";</script>"#;

    #[test]
    fn only_declared_buttons_are_targets() {
        assert_eq!(
            declared_targets(PAGE),
            [("workflow", "old".into()), ("quick_prompt", "old".into())]
        );
    }

    #[test]
    fn a_button_is_pointed_at_the_copy_and_nothing_else_moves() {
        let copied = retarget(PAGE, Some("p2"), &|kind, id| {
            (kind == "workflow" && id == "old").then(|| "new".to_string())
        });
        assert_eq!(
            declared_targets(&copied),
            [("workflow", "new".into()), ("quick_prompt", "old".into())]
        );
        assert!(copied.contains(r#""project_id":"p2""#));
        assert!(copied.contains("\\u003cb>") && copied.contains("<p>old</p>"));
        assert!(copied.contains(r#""target_id":"ignored""#));
        assert_eq!(retarget(PAGE, None, &|_, _| None), PAGE);
    }
}
