//! Tests of `crate::api::agent_tools` that post in a room.
#![allow(unused_imports)]
use crate::models::{AgentType, MessageChannel, MessageRole};
use crate::AppState;
use serde_json::{json, Value};
use std::sync::Arc;
#[path = "../api/agent_room_post_tests_up.rs"]
mod room_post_tests;
