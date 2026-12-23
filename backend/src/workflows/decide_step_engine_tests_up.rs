//! Tests of `workflows::decide_step` that need a higher layer.
use super::*;
use crate::models::StepType;
#[path = "decide_step_engine_tests_fixture.rs"]
mod fixture;
use fixture::{config, question};

/// Saving refuses a Decide step without its config, or with a bad one,
/// and says which.
#[test]
fn saving_refuses_a_misconfigured_decide_step() {
    let mut step = WorkflowStep {
        name: "ready".into(),
        step_type: StepType::Decide,
        ..Default::default()
    };
    let missing = crate::api::workflows::validate_step_required_fields(&step).unwrap_err();
    assert!(missing.contains("`decide` est obligatoire"), "{missing}");
    step.decide = Some(config(vec![]));
    let empty = crate::api::workflows::validate_step_required_fields(&step).unwrap_err();
    assert!(empty.contains("1 to 64"), "{empty}");
    step.decide = Some(config(vec![question("ship", DecideKind::Noul)]));
    assert_eq!(
        crate::api::workflows::validate_step_required_fields(&step),
        Ok(())
    );
}
