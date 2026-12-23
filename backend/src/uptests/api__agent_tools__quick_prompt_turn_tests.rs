//! Tests of `crate::api::agent_tools` that start a discussion's turn.
#![allow(unused_imports)]
use crate::api::agent_tools::KronnToolExecutor;
use crate::models::AgentType;
use anyhow::Context;
use serde_json::{json, Value};
#[path = "../api/agent_quick_prompt_turn_tests_up.rs"]
mod quick_prompt_turn_tests;
