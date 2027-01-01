use super::*;
use serde_json::json;
use LivePageDatasetKind::{Collection, Snapshot, TimeSeries};

fn point(at: &str, payload: i32, key: Option<&str>) -> ArtifactBundlePoint {
    ArtifactBundlePoint {
        observed_at: format!("2026-01-{at}T00:00:00Z").parse().unwrap(),
        payload: json!({ "value": payload }),
        dedupe_key: key.map(str::to_owned),
    }
}

fn series(points: &[ArtifactBundlePoint]) -> Values {
    Values {
        current: None,
        points: points.to_vec(),
    }
}

fn holds(value: Value) -> Values {
    Values {
        current: Some(value),
        points: Vec::new(),
    }
}

fn added(local: &Values, file: &Values) -> usize {
    merged(TimeSeries, local, file, None).unwrap().1
}

#[test]
fn a_series_meets_the_same_points_once() {
    let twice = series(&[point("01", 1, None), point("01", 1, None)]);
    let once = series(&[point("01", 1, None)]);
    assert_eq!(added(&twice, &twice), 0, "the same import twice");
    assert_eq!(added(&once, &twice), 1, "two equal points are two");
    assert_eq!(added(&once, &series(&[point("01", 2, None)])), 1);
    let keyed = series(&[point("02", 1, Some("run-1"))]);
    assert_eq!(added(&keyed, &series(&[point("03", 9, Some("run-1"))])), 0);
    assert_eq!(added(&keyed, &series(&[point("02", 1, None)])), 0);
    assert_eq!(
        added(&keyed, &series(&[point("02", 1, Some("run-2"))])),
        1,
        "two keys are two points"
    );
}

#[test]
fn a_list_is_merged_only_by_a_field_that_names_each_record() {
    let local = holds(json!([{"id": 1, "day": "a", "n": 1}, {"id": 2, "day": "a", "n": 2}]));
    let file = holds(json!([{"id": 2, "day": "b", "n": 5}, {"id": 3, "day": "c", "n": 2}]));
    let ways = merges(Collection, &local, &file, &Limits::default());
    let keys: Vec<_> = ways.iter().map(|way| way.key.as_deref().unwrap()).collect();
    assert_eq!(keys, ["id", "n"]);
    assert_eq!((ways[0].added, ways[0].replaced), (1, 1));
    let all = merged(Collection, &local, &file, Some("id")).unwrap().0;
    assert_eq!(all.current.unwrap()[1]["n"], 5);
    assert!(merged(Collection, &local, &file, Some("day")).is_none());
    assert!(merges(
        Collection,
        &local,
        &holds(json!([{"n": null}])),
        &Limits::default()
    )
    .is_empty());
}

#[test]
fn an_object_is_merged_by_name_and_says_what_it_replaces() {
    let (local, file) = (
        holds(json!({"a": 1, "b": 2})),
        holds(json!({"b": 3, "c": 4})),
    );
    let (all, added, replaced) = merged(Snapshot, &local, &file, None).unwrap();
    assert_eq!((added, replaced), (1, 1));
    assert_eq!(all.current.unwrap(), json!({"a": 1, "b": 3, "c": 4}));
    assert!(merges(Snapshot, &holds(json!(3)), &file, &Limits::default()).is_empty());
}

#[test]
fn what_arrives_empty_names_the_steps_that_fill_it() {
    let publish = json!({"page_id": "p", "writes": [{"dataset": "sales"}]});
    let bundle = json!({
        "artifact": {"id": "p", "title": "Board", "datasets": [
            {"name": "sales", "kind": "snapshot"},
            {"name": "notes", "kind": "snapshot"},
            {"name": "days", "kind": "snapshot", "has_current": true, "current": 1},
        ]},
        "referenced_workflows": [
            {"name": "Collect", "steps": [{"name": "publish", "page_publish": publish}]},
        ],
    });
    let empty = without_values(&bundle).unwrap();
    let names: Vec<_> = empty.iter().map(|item| item.dataset.as_str()).collect();
    assert_eq!(names, ["sales", "notes"]);
    let by = &empty[0].filled_by[0];
    assert_eq!(
        (by.workflow.as_str(), by.step.as_str()),
        ("Collect", "publish")
    );
    assert!(empty[1].filled_by.is_empty());
}

#[test]
fn a_series_meets_the_same_points_in_any_order() {
    let local = series(&[point("01", 1, Some("a")), point("01", 1, None)]);
    let (bare, keyed) = (point("01", 1, None), point("01", 1, Some("b")));
    for file in [[bare.clone(), keyed.clone()], [keyed, bare]] {
        assert_eq!(added(&local, &series(&file)), 0, "{file:?}");
    }
}

#[test]
fn a_merge_says_what_the_dataset_will_not_keep() {
    let (local, file) = (
        series(&[point("01", 1, None), point("02", 2, None)]),
        series(&[point("03", 3, None)]),
    );
    let lost = |points, days| {
        let limits = Limits { points, days };
        merges(TimeSeries, &local, &file, &limits)[0].dropped
    };
    assert_eq!(lost(Some(3), None), 0);
    assert_eq!(lost(Some(1), None), 2);
    assert_eq!(lost(Some(100), Some(0)), 3, "all are older than today");
    // The limits are those the update brings.
    let conn = Connection::open_in_memory().unwrap();
    let file = json!({"max_points": 1, "max_age_days": 30});
    let limits = Limits::after(&conn, "days", &file).unwrap();
    assert_eq!((limits.points, limits.days), (Some(1), Some(30)));
}

#[test]
fn a_record_is_never_named_by_an_empty_field() {
    let (local, file) = (holds(json!([{"": 1}])), holds(json!([{"": 2}])));
    assert!(merges(Collection, &local, &file, &Limits::default()).is_empty());
}

#[test]
fn a_dataset_carries_only_what_its_kind_holds() {
    let dataset = |change: Value| {
        let mut dataset = json!({"name": "days", "kind": "time_series", "has_current": false,
            "current": null, "schema": null, "max_points": 5, "max_age_days": null,
            "updated_at": "2026-01-01T00:00:00Z", "points": []});
        for (name, value) in change.as_object().unwrap() {
            dataset[name] = value.clone();
        }
        let dataset: crate::models::ArtifactBundleDataset =
            serde_json::from_value(dataset).unwrap();
        check(&[dataset])
    };
    let twice = json!({"observed_at": "2026-01-01T00:00:00Z", "payload": 1, "dedupe_key": "a"});
    assert!(dataset(json!({})).is_ok());
    for wrong in [
        json!({"has_current": true, "current": 1}),
        json!({"max_points": 0}),
        json!({"kind": "snapshot", "points": [twice]}),
        json!({"points": [twice, twice]}),
    ] {
        assert!(dataset(wrong.clone()).is_err(), "{wrong}");
    }
}
