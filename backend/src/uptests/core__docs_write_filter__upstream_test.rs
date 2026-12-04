//! Tests of `crate::core::docs_write_filter` that read the upstream through its public API.
#![allow(unused_imports)]
use crate::core::docs_write_filter::*;
#[path = "../core/docs_write_filter_upstream_test.rs"]
pub(crate) mod tests;
