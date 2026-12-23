//! Fixtures of the tests of `workflows::publish_page_step`, on either side of the crate limit.
#![allow(unused_imports)]
use crate::models::{
    LivePageWrite, LivePageWriteOperation, PublishLivePageRequest, RunStatus, StepResult,
    WorkflowStep,
};
use crate::workflows::publish_page_step::*;
use crate::AppState;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use std::time::Instant;

use crate::models::{
    PublishPageDataConfig, PublishPageDataWrite, StepType, TransformDataConfig, TransformDataField,
    TransformDataOperation,
};

pub(crate) fn step(value_from: &str) -> WorkflowStep {
    WorkflowStep {
        name: "publish_metrics".into(),
        step_type: StepType::PublishPageData,
        page_publish: Some(PublishPageDataConfig {
            page_id: "adobe-health".into(),
            writes: vec![PublishPageDataWrite {
                dataset: "latency".into(),
                operation: LivePageWriteOperation::Append,
                value_from: value_from.into(),
                observed_at: None,
                dedupe_key: None,
                key_field: None,
            }],
        }),
        ..WorkflowStep::default()
    }
}
