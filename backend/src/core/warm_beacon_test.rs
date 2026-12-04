use super::*;

fn unique(name: &str) -> String {
    format!("{name}-{}", next_generation())
}

#[test]
fn a_bound_thread_moves_its_beacon_and_an_unbound_one_moves_nothing() {
    let id = unique("beacon-mark");
    let guard = open(&id, WarmingStepKind::LaneProvision, Duration::from_secs(60));
    mark(WarmingStepKind::FirstBuild);
    assert_eq!(current(&id).unwrap().step, WarmingStepKind::LaneProvision);

    {
        let _bound = bind_thread(&id, Some(guard.generation()));
        mark(WarmingStepKind::GateWait);
        assert_eq!(current(&id).unwrap().step, WarmingStepKind::GateWait);
    }
    mark(WarmingStepKind::FirstBuild);
    assert_eq!(
        current(&id).unwrap().step,
        WarmingStepKind::GateWait,
        "unbound again once the binding is dropped"
    );
    drop(guard);
    assert_eq!(current(&id), None, "the beacon closes with its launch");
}

#[test]
fn a_thread_of_a_replaced_launch_neither_moves_nor_closes_the_new_beacon() {
    let id = unique("beacon-generation");
    let old = open(&id, WarmingStepKind::LaneProvision, Duration::from_secs(60));
    let stale = old.generation();
    let new = open(&id, WarmingStepKind::SeedClone, Duration::from_secs(60));
    {
        let _bound = bind_thread(&id, Some(stale));
        mark(WarmingStepKind::FirstBuild);
    }
    assert_eq!(current(&id).unwrap().step, WarmingStepKind::SeedClone);
    drop(old);
    assert!(current(&id).is_some(), "the replaced launch closes nothing");
    assert!(open_if_absent(&id, WarmingStepKind::GateWait, Duration::ZERO).is_none());
    drop(new);
    assert_eq!(current(&id), None);
}

#[test]
fn a_step_is_stalled_only_once_it_outlives_its_bound() {
    let id = unique("beacon-stall");
    let _guard = open(&id, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let now = Instant::now();
    assert!(stalled(&id, now).is_none());
    assert!(stalled(&id, now + Duration::from_secs(61)).is_some());
    // A new step restarts the clock.
    enter(&id, WarmingStepKind::FirstBuild);
    assert!(stalled(&id, Instant::now() + Duration::from_secs(59)).is_none());
}
