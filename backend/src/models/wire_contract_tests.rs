//! Serde accepts more inputs than the TypeScript declarations should advertise.
//! Pair the input boundary with its canonical output (KT-2621).
use super::discussion_scope::ScopeAccess;
use super::{
    DeliveryRefusal, LivePageWrite, TaskWorkerScope, UpdateDiscussionRequest,
    UpdatePlanningTaskRequest, WorkerCommitHooks,
};
use serde_json::json;
use ts_rs::{Config, TS};

#[test]
fn legacy_names_and_future_refusals_serialize_to_the_public_variants() {
    fn check<T: serde::de::DeserializeOwned + serde::Serialize + TS>(input: &str, canonical: &str) {
        let value: T = serde_json::from_value(json!(input)).unwrap();
        assert_eq!(serde_json::to_value(value).unwrap(), json!(canonical));
        let variants = T::inline(&Config::default());
        assert!(variants.contains(&format!("\"{canonical}\"")), "{variants}");
        assert!(!variants.contains(&format!("\"{input}\"")), "{variants}");
    }

    check::<ScopeAccess>("write", "plan");
    check::<WorkerCommitHooks>("main_checkout", "sandboxed");
    check::<DeliveryRefusal>("future_refusal", "unknown");
    assert!(serde_json::from_str::<WorkerCommitHooks>(r#""future_mode""#).is_err());
}

#[test]
fn an_optional_patch_field_distinguishes_omission_null_and_a_value() {
    for (wire, expected) in [
        (json!({}), None),
        (json!({"model": null}), Some(None)),
        (json!({"model": "chosen"}), Some(Some("chosen".to_owned()))),
    ] {
        let request: UpdateDiscussionRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(request.model, expected);
    }
    let ty = UpdateDiscussionRequest::decl(&Config::default());
    assert!(ty.contains("model?: string | null"), "{ty}");

    let patch: UpdatePlanningTaskRequest = serde_json::from_value(json!({
        "parent_id": null, "blocked_reason": "waiting"
    }))
    .unwrap();
    let serialized = serde_json::to_value(&patch).unwrap();
    assert_eq!(serialized.get("parent_id"), Some(&json!(null)));
    assert_eq!(serialized["blocked_reason"], "waiting");
}

#[test]
fn a_live_page_write_validates_omission_and_always_emits_the_value() {
    let mut wire = json!({"dataset": "counts", "operation": "replace"});
    assert!(serde_json::from_value::<LivePageWrite>(wire.clone()).is_err());
    wire["value"] = json!(null);
    let explicit: LivePageWrite = serde_json::from_value(wire).unwrap();
    let clear: LivePageWrite = serde_json::from_value(json!({
        "dataset": "counts", "operation": "clear"
    }))
    .unwrap();
    for write in [explicit, clear] {
        assert_eq!(
            serde_json::to_value(write).unwrap().get("value"),
            Some(&json!(null))
        );
    }
    let ty = LivePageWrite::decl(&Config::default());
    assert!(ty.contains("value: any"), "{ty}");
}

#[test]
fn a_worker_scope_rejects_fields_of_the_other_mode() {
    let mut wire = json!({
        "mode": "prelocalized_insert_after", "path": "src/lib.rs", "anchor_line": 2
    });
    let scope: TaskWorkerScope = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(scope).unwrap(), wire);
    wire["start_line"] = json!(2);
    assert!(serde_json::from_value::<TaskWorkerScope>(wire).is_err());
    let ty = TaskWorkerScope::decl(&Config::default());
    let insert = ty
        .split('|')
        .find(|part| part.contains("\"prelocalized_insert_after\""))
        .unwrap();
    assert!(
        insert.contains("anchor_line: number") && !insert.contains("start_line"),
        "{ty}"
    );
}
