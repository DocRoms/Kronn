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
        let _bound = bind_thread(&Lease::new(&id, guard.generation()));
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
        let _bound = bind_thread(&Lease::new(&id, stale));
        mark(WarmingStepKind::FirstBuild);
    }
    enter(&id, stale, WarmingStepKind::SmokeCheck);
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
    let guard = open(&id, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let generation = guard.generation();
    let now = Instant::now();
    assert!(stalled(&id, generation, now).is_none());
    assert!(stalled(&id, generation, now + Duration::from_secs(61)).is_some());
    assert!(
        stalled(&id, generation + 1, now + Duration::from_secs(61)).is_none(),
        "another generation's clock is not this one's"
    );
    // A new step restarts the clock.
    enter(&id, generation, WarmingStepKind::FirstBuild);
    assert!(stalled(&id, generation, Instant::now() + Duration::from_secs(59)).is_none());
}

/// KT-2226 review — a warm-up thread given up on (the launch went on cold) that
/// wakes up later must not rewind the beacon, e.g. from the smoke check back to
/// the first build: the status would misreport it and the watchdog's clock
/// would start again.
#[test]
fn a_revoked_thread_that_wakes_up_moves_nothing() {
    let id = unique("beacon-revoked");
    let guard = open(&id, WarmingStepKind::FirstBuild, Duration::from_secs(60));
    let lease = Lease::new(&id, guard.generation());
    let (bound_tx, bound_rx) = std::sync::mpsc::channel();
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    let thread = std::thread::spawn({
        let lease = lease.clone();
        move || {
            let _bound = bind_thread(&lease);
            assert_eq!(current_lease(), Some(lease.id()));
            bound_tx.send(()).unwrap();
            wake_rx.recv().unwrap();
            let after = current_lease();
            mark(WarmingStepKind::FirstBuild);
            after
        }
    });
    bound_rx.recv().unwrap();

    // Given up on: the launch goes on with the same beacon, to the smoke check.
    revoke(&lease);
    enter(&id, guard.generation(), WarmingStepKind::SmokeCheck);
    let smoke_check = current(&id).unwrap();
    wake_tx.send(()).unwrap();
    let lease_after_revoke = thread.join().unwrap();

    assert_eq!(lease_after_revoke, None, "a revoked lease holds no permit");
    let after = current(&id).unwrap();
    assert_eq!(after.step, WarmingStepKind::SmokeCheck);
    assert_eq!(after.started, smoke_check.started, "its clock is untouched");
    assert!(
        !is_revoked(lease.id()),
        "the revocation is forgotten once its thread ends"
    );
}

/// KT-2226 review — a parked launch is retired: whatever it still runs (its
/// own steps, its thread) moves neither its beacon nor the one a resume opens.
#[test]
fn a_retired_generation_moves_neither_its_beacon_nor_a_later_one() {
    let id = unique("beacon-retired");
    let parked = open(&id, WarmingStepKind::SmokeCheck, Duration::from_secs(60));
    let stale = parked.generation();
    assert!(retire(&id, stale));
    assert_eq!(current(&id), None, "the parked warm-up shows no step");
    enter(&id, stale, WarmingStepKind::FirstBuild);
    assert_eq!(current(&id), None, "a retired launch opens nothing");

    let resumed = open(&id, WarmingStepKind::LaneProvision, Duration::from_secs(60));
    {
        let _bound = bind_thread(&Lease::new(&id, stale));
        mark(WarmingStepKind::FirstBuild);
    }
    enter(&id, stale, WarmingStepKind::SmokeCheck);
    assert!(
        !retire(&id, stale),
        "the resumed launch's beacon is not the old one's"
    );
    drop(parked);
    assert_eq!(
        current(&id).map(|beacon| beacon.step),
        Some(WarmingStepKind::LaneProvision)
    );
    drop(resumed);
    assert_eq!(current(&id), None);
}

/// KT-2226 second review — a retired generation is known as given up on (the
/// launch must journal nothing more); one only replaced by a later launch's (a
/// restart's resume) is not, and still journals what it finishes.
#[test]
fn only_a_retired_generation_counts_as_given_up_on() {
    let id = unique("beacon-retired-known");
    let replaced = open(&id, WarmingStepKind::FirstBuild, Duration::from_secs(60));
    let parked = open(&id, WarmingStepKind::FirstBuild, Duration::from_secs(60));
    assert!(retire(&id, parked.generation()));
    assert!(is_retired(parked.generation()));
    assert!(!is_retired(replaced.generation()));
}

/// KT-2226 second review — a warm-up thread knows when it was given up on, so
/// what it still runs (a seed clone that returns late) leaves the lane alone.
#[test]
fn a_thread_knows_when_it_was_given_up_on() {
    assert!(!thread_given_up(), "no warm-up on this thread");
    let id = unique("beacon-given-up");
    let guard = open(&id, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let lease = Lease::new(&id, guard.generation());
    let _bound = bind_thread(&lease);
    assert!(!thread_given_up());
    revoke(&lease);
    assert!(thread_given_up());
}

/// KT-2260 — a step bounded on its own (a wait for a build slot behind a seed
/// build) stalls only past that bound; the next step is back on the warm-up's.
#[test]
fn a_step_with_a_longer_bound_of_its_own_stalls_only_past_it() {
    let id = unique("beacon-beyond");
    let guard = open(&id, WarmingStepKind::LaneProvision, Duration::from_secs(60));
    let generation = guard.generation();
    let _bound = bind_thread(&Lease::new(&id, generation));
    mark_beyond(WarmingStepKind::GateWait, Duration::from_secs(90 * 60));
    let now = Instant::now();
    assert!(stalled(&id, generation, now + Duration::from_secs(61)).is_none());
    assert!(stalled(&id, generation, now + Duration::from_secs(90 * 60 + 61)).is_some());
    mark(WarmingStepKind::FirstBuild);
    assert!(stalled(&id, generation, Instant::now() + Duration::from_secs(61)).is_some());
    enter(&id, generation, WarmingStepKind::SmokeCheck);
    assert_eq!(current(&id).unwrap().stall_after, Duration::from_secs(60));
}

/// KT-2244 (round 5, G) — a thread whose launch was parked (its generation
/// retired, its lease never revoked) is given up on too, as the doc says.
#[test]
fn a_thread_of_a_parked_launch_knows_it_was_given_up_on() {
    let id = unique("beacon-parked-thread");
    let guard = open(&id, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let lease = Lease::new(&id, guard.generation());
    let _bound = bind_thread(&lease);
    assert!(!thread_given_up());
    assert!(retire(&id, guard.generation()));
    assert!(thread_given_up());
}
