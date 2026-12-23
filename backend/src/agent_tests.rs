//! Tests of the agent runners, the audit and the discussions store that need kronn-l3 and nothing of the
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
    mod agents__runner_test__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__audit__agent_launch__acp_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__audit__agent_launch__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__audit__briefing_docs__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__audit__cross_audit__tests;
    #[cfg(test)]
    mod core__adr__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__anti_halluc__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__api_access__tests;
    #[cfg(test)]
    mod core__td_index__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__discussions__tests;
}

inventory::submit! { crate::core::test_mode::UnitTestBinary }
