use crate::core::task_worker_env::sandbox_test_support::*;
use crate::core::task_worker_env::{Provisioned, WorkerLane};

/// The lane's own variables never replace the ones the MCP bridge reads, with
/// the lane's Cargo home and without it.
#[test]
fn a_lane_never_overrides_the_mcp_bridge_variables() {
    let layout = layout();
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    for cargo_home_ready in [false, true] {
        let env = lane.env(&Provisioned {
            cargo_home_ready,
            ..provisioned()
        });
        assert_eq!(
            env.iter().any(|(name, _)| *name == "CARGO_HOME"),
            cargo_home_ready
        );
        for (name, _) in &env {
            assert!(
                !crate::acp::bridge_env::PLAIN.contains(name)
                    && !crate::acp::bridge_env::SECRET.contains(name),
                "the lane must never override the MCP bridge's {name}"
            );
        }
    }
}
