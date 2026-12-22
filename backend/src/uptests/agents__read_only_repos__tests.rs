//! Tests of `crate::agents::read_only_repos` on the arguments the runner builds from it.
use crate::agents::read_only_repos::*;
use crate::agents::runner;
use crate::models::AgentType;
use std::path::{Path, PathBuf};
#[path = "../agents/read_only_repos_launch_tests.rs"]
mod tests;
