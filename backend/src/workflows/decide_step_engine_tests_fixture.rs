//! Fixtures of the tests of `workflows::decide_step`, on either side of the crate limit.
#![allow(unused_imports)]
use crate::models::{
    ConditionAction, DecideConfig, DecideKind, DecideQuestion, ExternalApiConnection,
    ExternalApiConnectionPreset, McpAuthFailureKind, RunStatus, StepConditionRule, StepResult,
    WorkflowStep,
};
use crate::workflows::decide_step::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crate::models::StepType;

pub(crate) fn question(id: &str, kind: DecideKind) -> DecideQuestion {
    let mut question = DecideQuestion {
        id: id.into(),
        kind,
        instructions: "Is it ready?".into(),
        ..Default::default()
    };
    match kind {
        DecideKind::Choice => {
            for (option, meaning) in [
                ("local", "trivial"),
                ("economy", "routine"),
                ("advanced", "hard"),
            ] {
                question.options.insert(option.into(), meaning.into());
            }
        }
        DecideKind::Score => {
            question.levels = ["no risk", "low", "medium", "high", "critical"]
                .map(String::from)
                .to_vec();
        }
        DecideKind::Noul => {}
    }
    question
}

pub(crate) fn config(questions: Vec<DecideQuestion>) -> DecideConfig {
    DecideConfig {
        state: "{{steps.tests.output}}".into(),
        questions,
        ..Default::default()
    }
}
