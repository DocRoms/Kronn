//! Tests of `crate::core::task_worker_sandbox` that reach into the warm lane above it.
#![allow(unused_imports)]
use crate::core::background_priority::Priority;
use crate::core::project_toolchains::CargoMetadata;
use crate::core::task_worker_env::sandbox_test_support::*;
use crate::core::task_worker_env::{ProcessProbeRunner, Provisioned, WorkerLane};
use crate::core::task_worker_lane_warm::{
    warm_lane, BuildGate, FirstBuild, WarmHost, WarmStartSettings,
};
use crate::core::task_worker_sandbox::*;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[path = "../core/task_worker_sandbox_tests_up.rs"]
pub(crate) mod tests;
