//! Tests of task executions that need kronn-l3 and nothing of the
//! server: a crate of their own, so that they compile beside the server's tests
//! and not inside them. Empty outside a test build.
#![cfg(test)]
// Test fixtures may start processes directly; production code cannot (clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]
// Without `full-tests` (the macOS portability job) most modules are configured out.
#![cfg_attr(not(feature = "full-tests"), allow(dead_code, unused_imports))]

pub use kronn_l3::*;

#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(all(test, feature = "full-tests"))]
    mod api__orchestration__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__delegate_subtasks_step__tests;
}

inventory::submit! { crate::core::test_mode::UnitTestBinary }
