use super::*;
use serde_json::json;

const M: &str = "***REDACTED***";

fn offered(original: &Value, masked: &Value) -> Vec<(String, usize, Result<String, Refusal>)> {
    literals(original, masked)
        .into_iter()
        .map(|literal| (literal.pointer, literal.rank, literal.value))
        .collect()
}

fn one(original: &str, masked: &str) -> Vec<Result<String, Refusal>> {
    literals(&json!(original), &json!(masked))
        .into_iter()
        .map(|literal| literal.value)
        .collect()
}

#[test]
fn each_masked_value_is_one_entry() {
    let original = json!({
        "args": ["--user=ada", "a=first b=second", "x"],
        "headers": {"X/Key~1": "third"},
        "note": "first",
    });
    let masked = json!({
        "args": ["--user=ada", format!("a={M} b={M}"), "x"],
        "headers": {"X/Key~1": REDACTED},
        "note": REDACTED,
    });
    let value = |text: &str| Ok(text.to_string());
    assert_eq!(
        offered(&original, &masked),
        [
            ("/args/1".into(), 0, value("first")),
            ("/args/1".into(), 1, value("second")),
            ("/headers/X~1Key~01".into(), 0, value("third")),
            ("/note".into(), 0, value("first")),
        ]
    );
    // The same value at two places, and two on one line: only the one named.
    let keep = |pointer: &str, rank| BTreeSet::from([(pointer.to_string(), rank)]);
    let written = with_kept(&original, &masked, &keep("/args/1", 1)).unwrap();
    assert_eq!(written["args"][1], format!("a={M} b=second"));
    assert_eq!(written["note"], REDACTED);
    let written = with_kept(&original, &masked, &keep("/args/1", 0)).unwrap();
    assert_eq!(written["args"][1], format!("a=first b={M}"));
    assert_eq!(written["headers"], masked["headers"]);
    let all = literals(&original, &masked)
        .into_iter()
        .map(|literal| (literal.pointer, literal.rank))
        .collect();
    assert_eq!(with_kept(&original, &masked, &all).unwrap(), original);
    assert_eq!(
        with_kept(&original, &masked, &BTreeSet::new()).unwrap(),
        masked
    );
    for unknown in [keep("/args/1", 2), keep("/args/0", 0), keep("/gone", 0)] {
        assert!(with_kept(&original, &masked, &unknown).is_none());
    }
}

#[test]
fn a_bound_read_in_two_ways_offers_nothing() {
    let unsure = || Err(Refusal::UncertainBounds);
    // « - » separates the two values at two possible places.
    assert_eq!(one("a-b-c", &format!("{M}-{M}")), [unsure(), unsure()]);
    assert_eq!(one("ab", &format!("{M}{M}")), [unsure(), unsure()]);
    // The original already holds a marker.
    assert_eq!(one(&format!("{M} key"), &format!("{M} {M}")).len(), 2);
    assert!(one(&format!("{M} key"), &format!("{M} {M}"))
        .iter()
        .all(Result::is_err));
    // The text around the marker is not the original's.
    assert_eq!(one("Token=abc", &format!("token={M}")), [unsure()]);
    assert_eq!(one("abc", &format!("abc{M}")), [unsure()]);
    assert_eq!(one("abc", "abd"), [unsure()]);
    // Characters longer than a byte never split.
    assert_eq!(
        one("é-ü", &format!("{M}-{M}")),
        [Ok("é".into()), Ok("ü".into())]
    );
    for refused in [("a-b-c", format!("{M}-{M}")), ("abc", "abd".into())] {
        let keep = BTreeSet::from([(String::new(), 0)]);
        assert!(with_kept(&json!(refused.0), &json!(refused.1), &keep).is_none());
    }
}

#[test]
fn a_value_nobody_can_read_whole_stays_masked() {
    assert_eq!(one("a\nb", REDACTED), [Err(Refusal::TooLarge)]);
    assert_eq!(
        one(&"x".repeat(MAX_LITERAL_CHARS + 1), REDACTED),
        [Err(Refusal::TooLarge)]
    );
    let changed = [
        (json!(12), json!(REDACTED)),
        (json!({"a": 1}), json!({"b": 1})),
        (json!([1]), json!([])),
    ];
    for (original, masked) in changed {
        let found = offered(&original, &masked);
        assert_eq!(found, [(String::new(), 0, Err(Refusal::NotText))]);
    }
}

/// Every reading the search gives rebuilds the original, against all readings
/// counted one by one.
#[test]
fn an_offered_reading_is_the_only_one() {
    let letters = ["a", "b", "-"];
    let mut originals = vec![String::new()];
    for _ in 0..5 {
        let longer: Vec<String> = originals
            .iter()
            .flat_map(|text| letters.iter().map(move |letter| format!("{text}{letter}")))
            .collect();
        originals.extend(longer);
        originals.sort();
        originals.dedup();
    }
    let templates = [
        ["", "-", ""],
        ["a", "-", ""],
        ["", "ab", "b"],
        ["-", "a", "-"],
    ];
    let mut offered = 0;
    for original in &originals {
        for [first, middle, last] in templates {
            let mut readings = Vec::new();
            for i in 1..original.len() {
                for j in 1..original.len() {
                    let (Some(x), Some(y)) = (original.get(first.len()..first.len() + i), {
                        let from = first.len() + i + middle.len();
                        original.get(from..from + j)
                    }) else {
                        continue;
                    };
                    if format!("{first}{x}{middle}{y}{last}") == *original {
                        readings.push([x.to_string(), y.to_string()]);
                    }
                }
            }
            let found = one(original, &format!("{first}{M}{middle}{M}{last}"));
            if readings.len() == 1 {
                offered += 1;
                assert_eq!(found, readings[0].clone().map(Ok), "{original}");
            } else {
                assert!(found.iter().all(Result::is_err), "{original}: {readings:?}");
            }
        }
    }
    assert!(offered > 100, "{offered}");
}

#[test]
fn a_printed_entry_never_holds_its_value() {
    let found = literals(&json!("the-value"), &json!(REDACTED));
    assert!(!format!("{found:?}").contains("the-value"));
}
