// KT-2260: a lane's wait for the integration seed or a build slot, and a seed
// build, each have a bound of their own; a lane's first build is not one of them.
use super::*;

/// One build slot and a first-build bound of one second.
fn short_bound() -> WarmStartSettings {
    WarmStartSettings::resolve(Some("2"), Some("1"), Some("1"), 8)
}

/// A seed build that takes `delay`, then leaves what Cargo would.
struct SlowSeed {
    delay: Duration,
    cargo: Arc<SeedCargo>,
    ended: Mutex<Option<Instant>>,
}

impl SlowSeed {
    fn new(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            delay,
            cargo: SeedCargo::new(),
            ended: Mutex::new(None),
        })
    }
}

impl ProbeRunner for SlowSeed {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        std::thread::sleep(self.delay);
        let outcome = self.cargo.run(probe);
        *self.ended.lock().unwrap() = Some(Instant::now());
        outcome
    }
}

/// The lane's first build, and when it started.
struct ClockedBuild {
    build: ScriptedBuild,
    started: Mutex<Option<Instant>>,
}

impl ProbeRunner for ClockedBuild {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        *self.started.lock().unwrap() = Some(Instant::now());
        self.build.run(probe)
    }
}

/// A seed build that holds its slot until released, then ends as the seeds of
/// 5 December did.
struct HeldSeed {
    started: Mutex<Option<mpsc::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ProbeRunner for HeldSeed {
    fn run(&self, _: &ProbeCommand) -> ProbeOutcome {
        if let Some(started) = self.started.lock().unwrap().take() {
            let _ = started.send(());
        }
        let _ = self.release.lock().unwrap().recv();
        ProbeOutcome {
            success: false,
            detail: "timed out after 3599s".into(),
        }
    }
}

/// The warm-up of `lane`, at the tip of `integ`, through `gate`.
fn warm_at_tip(
    fx: &Fixture,
    lane: &WorkerLane,
    seed: Arc<dyn ProbeRunner>,
    gate: &BuildGate,
    settings: &WarmStartSettings,
    runner: &dyn ProbeRunner,
    on_wait: impl FnOnce(usize),
) -> WarmStartRecord {
    let seed_runner = SeedRunner {
        mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
        inner: seed,
    };
    let host = WarmHost {
        plan: Some(integration_plan()),
        integration_seed: Some(IntegrationSeedHost {
            repo: fx.repo.clone(),
            branch: "integ".into(),
            runner: &seed_runner,
            fetch: None,
        }),
        ..host()
    };
    let clone = RecordingClone::new();
    warm_lane(
        lane,
        &provisioned(),
        settings,
        &host,
        gate,
        runner,
        &|source, destination| clone.call(source, destination),
        on_wait,
    )
}

/// The timeout the seed's (non-fetch) build was given.
fn seed_build_timeout(seed: &SeedCargo) -> Duration {
    let calls = seed.calls.lock().unwrap();
    let build = calls
        .iter()
        .find(|call| !call.args.iter().any(|arg| arg == "fetch"))
        .expect("a seed build ran");
    build.timeout
}

#[test]
fn kt2260_a_lane_queued_past_its_first_build_bound_still_builds_with_the_whole_bound() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt2260-a", "integ");
    let settings = WarmStartSettings::resolve(Some("2"), Some("1"), Some("2"), 8);
    let bound = settings.first_build_timeout;
    let gate = BuildGate::new();
    // A seed refresh holds the only build slot.
    let held = gate.try_acquire(1).expect("the seed refresh's slot");
    // Once the lane has the slot, its own refresh of the seed outlasts the bound too.
    let seed = SlowSeed::new(bound + Duration::from_millis(200));
    let runner = ClockedBuild {
        build: ScriptedBuild::ok(),
        started: Mutex::new(None),
    };
    let (queued_tx, queued_rx) = mpsc::channel();

    let record = std::thread::scope(|scope| {
        let (fx, lane, gate, settings, runner) = (&fx, &lane, &gate, &settings, &runner);
        let refresh = seed.clone();
        let warm = scope.spawn(move || {
            warm_at_tip(fx, lane, refresh, gate, settings, runner, move |ahead| {
                let _ = queued_tx.send(ahead);
            })
        });
        queued_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the lane queued for the slot");
        // Queued past its whole first-build bound before the slot frees.
        std::thread::sleep(bound + Duration::from_millis(500));
        drop(held);
        warm.join().unwrap()
    });

    assert!(
        matches!(record.first_build, FirstBuild::Succeeded { .. }),
        "{record:?}"
    );
    assert!(record.queued_ms >= bound.as_millis() as u64, "{record:?}");
    let used = record.integration_seed.as_ref().unwrap();
    assert!(used.used, "{used:?}");
    let calls = runner.build.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    // The bound runs from the end of the refresh run in the slot: what it gave
    // the build plus what the clone took since is the whole bound, though the
    // lane queued longer than that and the refresh took longer again.
    let refreshed = seed
        .ended
        .lock()
        .unwrap()
        .expect("the lane refreshed the seed");
    let built = runner.started.lock().unwrap().expect("the first build ran");
    let given = calls[0].timeout + built.duration_since(refreshed);
    assert!(
        given + Duration::from_millis(50) >= bound && given < bound + Duration::from_secs(5),
        "the first build had {given:?} of its {bound:?} from the refresh's end"
    );
    assert_eq!(gate.running(), 0);
}

#[test]
fn kt2260_a_seed_refresh_after_an_integration_is_bounded_by_the_seed_not_by_a_first_build() {
    let (_tmp, repo) = integration_only_repo();
    let seed_cargo = SeedCargo::new();
    let runner = SeedRunner {
        mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
        inner: seed_cargo.clone(),
    };
    let validations = ["cargo test --manifest-path backend/Cargo.toml --lib".to_string()];

    let outcome = refresh_integration_seed_with(
        &repo,
        "integ",
        &validations,
        &runner,
        &BuildGate::new(),
        None,
    );

    assert!(
        matches!(outcome, Some(SeedRefresh::Built { .. })),
        "{outcome:?}"
    );
    // No measure yet: 90 minutes, whatever a lane's first build is given.
    let timeout = seed_build_timeout(&seed_cargo);
    assert!(
        timeout > Duration::from_secs(89 * 60) && timeout <= Duration::from_secs(90 * 60),
        "the seed build got {timeout:?}"
    );
}

#[test]
fn kt2260_a_seed_refresh_is_sized_from_the_seed_s_measured_build() {
    let fx = fixture();
    integration_repo(&fx);
    let settings = short_bound();
    let gate = BuildGate::new();
    // The seed's first build takes longer than a lane's first-build bound.
    let first = integration_lane(&fx, "kt2260-b1", "integ");
    let slow = SlowSeed::new(settings.first_build_timeout + Duration::from_millis(300));
    let record = warm_at_tip(
        &fx,
        &first,
        slow,
        &gate,
        &settings,
        &ScriptedBuild::ok(),
        |_| {},
    );
    let measured = match record.integration_seed.and_then(|used| used.refresh) {
        Some(SeedRefresh::Built {
            build_ms,
            rebuilt: true,
            ..
        }) => build_ms,
        other => panic!("expected a seed build, got {other:?}"),
    };

    // The tip moves: the next lane at it refreshes the seed again.
    std::fs::write(fx.repo.join("backend/src/lib.rs"), "pub fn b() { }\n").unwrap();
    git_in(&fx.repo, &["commit", "-qam", "tip moved"]);
    let second = integration_lane(&fx, "kt2260-b2", "integ");
    let seed_cargo = SeedCargo::new();
    warm_at_tip(
        &fx,
        &second,
        seed_cargo.clone(),
        &gate,
        &settings,
        &ScriptedBuild::ok(),
        |_| {},
    );

    let timeout = seed_build_timeout(&seed_cargo);
    let sized = Duration::from_millis(measured * 3 / 2);
    assert!(
        timeout > settings.first_build_timeout,
        "the seed build got {timeout:?}, a lane's first-build bound"
    );
    assert!(
        timeout <= sized && timeout > sized - Duration::from_secs(1),
        "the seed build got {timeout:?} for a measured {measured} ms"
    );
}

#[test]
fn kt2260_lanes_queued_behind_a_seed_refresh_that_fails_build_on_their_own() {
    let fx = fixture();
    integration_repo(&fx);
    let lanes = [
        integration_lane(&fx, "kt2260-c1", "integ"),
        integration_lane(&fx, "kt2260-c2", "integ"),
    ];
    let settings = short_bound();
    let gate = BuildGate::new();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let held = Arc::new(HeldSeed {
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(release_rx),
    });
    let validations = ["cargo test --manifest-path backend/Cargo.toml --lib".to_string()];
    let runner = ScriptedBuild::ok();

    let (records, refreshed) = std::thread::scope(|scope| {
        let (fx, gate, settings, runner) = (&fx, &gate, &settings, &runner);
        let validations = &validations;
        let refresh = scope.spawn(move || {
            let seed_runner = SeedRunner {
                mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
                inner: held,
            };
            refresh_integration_seed_with(&fx.repo, "integ", validations, &seed_runner, gate, None)
        });
        started_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the seed build holds a slot");
        let (queued_tx, queued_rx) = mpsc::channel();
        let warms: Vec<_> = lanes
            .iter()
            .map(|lane| {
                let queued_tx = queued_tx.clone();
                scope.spawn(move || {
                    warm_at_tip(
                        fx,
                        lane,
                        SeedCargo::new(),
                        gate,
                        settings,
                        runner,
                        move |_| {
                            let _ = queued_tx.send(());
                        },
                    )
                })
            })
            .collect();
        for _ in &lanes {
            queued_rx
                .recv_timeout(Duration::from_secs(60))
                .expect("each lane queued behind the seed");
        }
        // Both wait past their first-build bound, then the seed build fails.
        std::thread::sleep(settings.first_build_timeout + Duration::from_millis(500));
        release_tx.send(()).unwrap();
        let records: Vec<WarmStartRecord> =
            warms.into_iter().map(|warm| warm.join().unwrap()).collect();
        (records, refresh.join().unwrap())
    });

    assert!(
        matches!(&refreshed, Some(SeedRefresh::Failed { reason }) if reason.contains("timed out after 3599s")),
        "{refreshed:?}"
    );
    for record in &records {
        // Built on its own, from the main checkout's seed, with the seed's reason said.
        assert!(
            matches!(record.first_build, FirstBuild::Succeeded { .. }),
            "{record:?}"
        );
        let used = record.integration_seed.as_ref().unwrap();
        assert!(!used.used, "{used:?}");
        assert!(
            matches!(&used.refresh, Some(SeedRefresh::Failed { reason }) if reason.contains("timed out after 3599s")),
            "{used:?}"
        );
    }
    assert_eq!(runner.calls().len(), 2);
    assert_eq!(gate.running(), 0);
}

/// A runner that notes the warm-up beacon of `id` each time it runs.
struct Watching {
    inner: Arc<dyn ProbeRunner>,
    id: String,
    seen: Mutex<Vec<warm_beacon::WarmBeacon>>,
}

impl ProbeRunner for Watching {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        if let Some(beacon) = warm_beacon::current(&self.id) {
            self.seen.lock().unwrap().push(beacon);
        }
        self.inner.run(probe)
    }
}

#[test]
fn kt2260_the_warm_up_beacon_allows_the_wait_and_the_lane_s_seed_refresh_their_own_bounds() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt2260-beacon", "integ");
    let settings = short_bound();
    let fbt = settings.first_build_timeout;
    let seed_bound =
        integration_seed::build_bound(&integration_seed::SeedLayout::of(&fx.repo, "integ"));
    // The warm-up supervisor's bound for a step with none of its own.
    let base = fbt + warm_beacon::WARM_STALL_GRACE;
    let id = format!("kt2260-beacon-{}", std::process::id());
    let opened = warm_beacon::open(&id, WarmingStepKind::LaneProvision, base);
    let lease = warm_beacon::Lease::new(&id, opened.generation());
    let gate = BuildGate::new();
    let held = gate.try_acquire(1).expect("another build's slot");
    let seed = Arc::new(Watching {
        inner: SeedCargo::new(),
        id: id.clone(),
        seen: Mutex::new(Vec::new()),
    });
    let build = Watching {
        inner: Arc::new(ScriptedBuild::ok()),
        id: id.clone(),
        seen: Mutex::new(Vec::new()),
    };
    let (queued_tx, queued_rx) = mpsc::channel();

    let record = std::thread::scope(|scope| {
        let (fx, lane, gate, settings, build) = (&fx, &lane, &gate, &settings, &build);
        let (refresh, beacon_id) = (seed.clone(), id.clone());
        let warm = scope.spawn(move || {
            let _bound = warm_beacon::bind_thread(&lease);
            warm_at_tip(fx, lane, refresh, gate, settings, build, move |_| {
                let _ = queued_tx.send(warm_beacon::current(&beacon_id));
            })
        });
        let queued = queued_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the lane queued for the slot")
            .expect("its beacon");
        // Queued: the supervisor allows the whole wait, not a first build.
        assert_eq!(queued.step, WarmingStepKind::GateWait);
        assert_eq!(
            queued.stall_after,
            base + slot_wait(settings, seed_bound) - fbt
        );
        drop(held);
        warm.join().unwrap()
    });

    assert!(
        matches!(record.first_build, FirstBuild::Succeeded { .. }),
        "{record:?}"
    );
    // The lane's own refresh of the seed: the seed's bound, not a first build's.
    let refreshing = seed.seen.lock().unwrap();
    let refreshing = refreshing.first().expect("the seed was refreshed");
    assert_eq!(refreshing.step, WarmingStepKind::SeedClone);
    assert_eq!(refreshing.stall_after, base + seed_bound - fbt);
    // Its first build: back to the base bound.
    let building = build.seen.lock().unwrap();
    let building = building.last().expect("the lane was built");
    assert_eq!(building.step, WarmingStepKind::FirstBuild);
    assert_eq!(building.stall_after, base);
    drop(opened);
}
