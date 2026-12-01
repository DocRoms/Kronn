//! KT-2103 — the judge of a level write and the triggers of a delete, against
//! every origin a launch can form from random configurations: a write judged
//! not to raise raises nothing, a delete raises no origin that outlives it, and
//! an owner's pure lowering is never judged a raise.
use super::*;
use crate::db::trust::{AgentLevelOrigin, Gated, LevelChange};
use crate::models::AgentType;
use rusqlite::{params, Connection};

const ROOMS: [&str; 6] = ["r0", "r1", "r2", "r3", "r4", "r5"];
const WORKFLOWS: [&str; 2] = ["w0", "w1"];
/// A run of `w0`, and the room it opened.
const RUN: &str = "run0";
const RUN_ROOM: &str = "r5";
const AGENTS: [AgentType; 2] = [AgentType::ClaudeCode, AgentType::Codex];
const LEVELS: [TrustLevel; 3] = [TrustLevel::Standard, TrustLevel::Trusted, TrustLevel::Full];

/// xorshift64*: a fixed seed replays the same cases.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn level(&mut self) -> TrustLevel {
        LEVELS[self.below(3) as usize]
    }
}

fn connection() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    crate::db::migrations::run(&conn).unwrap();
    for room in ROOMS {
        conn.execute(
            "INSERT INTO discussions(id, title, created_at, updated_at) VALUES (?1, 'room', 'now', 'now')",
            [room],
        )
        .unwrap();
    }
    for workflow in WORKFLOWS {
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
             VALUES (?1, ?1, '{}', '[]', 'now', 'now')",
            [workflow],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at, run_type) \
         VALUES (?1, ?2, 'Success', 'now', 'linear')",
        [RUN, WORKFLOWS[0]],
    )
    .unwrap();
    conn.execute(
        "UPDATE discussions SET workflow_run_id = ?1 WHERE id = ?2",
        [RUN, RUN_ROOM],
    )
    .unwrap();
    conn
}

fn scope_ids() -> Vec<(TrustScope, Option<&'static str>)> {
    let mut scopes = vec![(TrustScope::Instance, None)];
    scopes.extend(WORKFLOWS.iter().map(|id| (TrustScope::Workflow, Some(*id))));
    scopes.extend(ROOMS.iter().map(|id| (TrustScope::Room, Some(*id))));
    scopes
}

/// A delegation; its orchestration rows are left out (the case's foreign keys
/// are deferred and the case is rolled back).
fn delegate(conn: &Connection, parent: &str, child: &str) {
    conn.execute(
        "INSERT INTO task_executions
             (id, orchestration_run_id, task_id, parent_discussion_id, sub_discussion_id,
              status, review_rounds, max_review_rounds, attempt_no, worker_target_kind,
              worker_agent_type, worker_model_tier, created_at, updated_at)
         VALUES (?1 || '>' || ?2, 'run', ?1 || '>' || ?2, ?1, ?2, 'Working', 0, 3, 0, 'agent',
                 'ClaudeCode', 'reasoning', 'now', 'now')",
        params![parent, child],
    )
    .unwrap();
}

/// One scope's rows: its level, and each agent's row (a human's or the old
/// switch's), each granting or only confining.
#[derive(Clone)]
struct Rows {
    setting: Option<(TrustLevel, bool)>,
    agents: Vec<Option<(TrustLevel, AgentLevelOrigin, bool)>>,
}

impl Rows {
    fn random(rng: &mut Rng) -> Self {
        let setting = rng.chance(50).then(|| (rng.level(), rng.chance(70)));
        let agents = AGENTS
            .iter()
            .map(|_| {
                rng.chance(50).then(|| {
                    let level = rng.level();
                    if rng.chance(50) {
                        (level, AgentLevelOrigin::Migration, rng.chance(90))
                    } else {
                        (level, AgentLevelOrigin::Human, rng.chance(70))
                    }
                })
            })
            .collect();
        Self { setting, agents }
    }

    fn write(
        &self,
        conn: &Connection,
        scope: TrustScope,
        id: Option<&str>,
        lines: &mut Vec<String>,
    ) {
        let gated = |grants: bool| if grants { Gated::Yes } else { Gated::No };
        if let Some((level, grants)) = self.setting {
            trust::set_level_as(conn, scope, id, level, "owner", gated(grants)).unwrap();
            let stored = trust::get_setting(conn, scope, id).unwrap();
            lines.push(format!(
                "{scope:?} {id:?} = {level:?} grants {}",
                stored.grants
            ));
        }
        for (agent, row) in AGENTS.iter().zip(&self.agents) {
            let Some((level, origin, grants)) = row else {
                continue;
            };
            let key = trust::agent_key(agent);
            trust::set_agent_level_as(
                conn,
                scope,
                id,
                &key,
                *level,
                *origin,
                "owner",
                gated(*grants),
            )
            .unwrap();
            let row = trust::get_agent_row(conn, scope, id, &key).unwrap();
            lines.push(format!("{scope:?} {id:?} {key} = {row:?}"));
        }
    }
}

/// A random configuration: delegations in any direction (cycles included),
/// rows on every scope, the switch carried or not. In palette mode the rooms
/// copy one of two row sets, `r0` and `r1` alike, `r0` under a Standard `r2`
/// and `r1` under no room: twins only a delegation tells apart, mostly with
/// the old switch's Full rows, under human rows on the instance.
fn configure(conn: &Connection, rng: &mut Rng, palette: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for parent in ROOMS {
        for child in ROOMS {
            let forced = palette && parent == "r2" && child == "r0";
            let barred = palette && child == "r1";
            if parent != child && !barred && (forced || rng.chance(12)) {
                delegate(conn, parent, child);
                lines.push(format!("delegation {parent} -> {child}"));
            }
        }
    }
    let mut sets = [Rows::random(rng), Rows::random(rng)];
    if palette {
        // The twins mostly carry the old switch's Full rows: what a delegation
        // holds in one and nothing holds in the other.
        for row in &mut sets[0].agents {
            if rng.chance(80) {
                *row = Some((TrustLevel::Full, AgentLevelOrigin::Migration, true));
            }
        }
    }
    for (scope, id) in scope_ids() {
        let rows = match (palette, scope, id) {
            (true, TrustScope::Instance, _) => {
                let mut rows = Rows::random(rng);
                for row in &mut rows.agents {
                    if rng.chance(70) {
                        *row = Some((rng.level(), AgentLevelOrigin::Human, true));
                    }
                }
                rows
            }
            (true, TrustScope::Room, Some("r0" | "r1")) => sets[0].clone(),
            (true, TrustScope::Room, Some("r2")) => Rows {
                setting: Some((TrustLevel::Standard, true)),
                ..sets[rng.below(2) as usize].clone()
            },
            (true, TrustScope::Room, _) => sets[rng.below(2) as usize].clone(),
            _ => Rows::random(rng),
        };
        rows.write(conn, scope, id, &mut lines);
    }
    if rng.chance(50) {
        trust::set_agent_level(
            conn,
            TrustScope::Instance,
            None,
            "__switch_migration__",
            TrustLevel::Standard,
            AgentLevelOrigin::Migration,
            "boot",
        )
        .unwrap();
        lines.push("switch carried".into());
    }
    lines
}

/// Every origin a launch forms from these scopes: up to `max_rooms` rooms,
/// each set alone or with a workflow, and the run's room with its run.
fn origins(max_rooms: u32) -> Vec<TrustOrigin> {
    let mut origins = Vec::new();
    for mask in 0u32..(1 << ROOMS.len()) {
        if mask.count_ones() > max_rooms {
            continue;
        }
        let rooms: Vec<String> = ROOMS
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, room)| (*room).to_owned())
            .collect();
        for workflow in [None, Some(WORKFLOWS[0]), Some(WORKFLOWS[1])] {
            origins.push(TrustOrigin {
                discussion_ids: rooms.clone(),
                workflow_id: workflow.map(str::to_owned),
                ..TrustOrigin::default()
            });
        }
        if rooms.iter().any(|room| room == RUN_ROOM) {
            origins.push(TrustOrigin {
                discussion_ids: rooms,
                workflow_run_id: Some(RUN.to_owned()),
                ..TrustOrigin::default()
            });
        }
    }
    origins
}

/// Every level a launch reads, from every origin: the level reach follows, and
/// each agent's launch level and the level human rows alone give it.
fn every_level(
    conn: &Connection,
    origins: &[TrustOrigin],
    switches: &[(AgentType, bool)],
) -> anyhow::Result<Vec<TrustLevel>> {
    let mut levels = Vec::with_capacity(origins.len() * (1 + 2 * switches.len()));
    for origin in origins {
        levels.push(trust::effective(conn, origin)?.level);
        for (agent, switch_on) in switches {
            let (launch, human) = agent_levels(conn, origin, agent, *switch_on)?;
            levels.extend([launch, human]);
        }
    }
    Ok(levels)
}

/// A random write as a trust route makes it, with the reach it is judged on.
struct Write {
    reach: Reach,
    scope: TrustScope,
    id: Option<&'static str>,
    agent: Option<String>,
    level: Option<TrustLevel>,
}

impl Write {
    /// In palette mode most writes are wider than a room: the shape where a
    /// room measured for its twin hides it.
    fn random(rng: &mut Rng, switches: &[(AgentType, bool)], palette: bool) -> Self {
        let scopes = scope_ids();
        let wide = if palette && rng.chance(60) {
            1 + WORKFLOWS.len() as u64
        } else {
            scopes.len() as u64
        };
        let (scope, id) = scopes[rng.below(wide) as usize];
        let level = rng.chance(70).then(|| rng.level());
        if rng.chance(50) {
            let (agent, switch_on) = switches[rng.below(switches.len() as u64) as usize].clone();
            Self {
                reach: Reach::agent(scope, id.map(str::to_owned), agent.clone(), switch_on),
                scope,
                id,
                agent: Some(trust::agent_key(&agent)),
                level,
            }
        } else {
            Self {
                reach: Reach::scope(scope, id.map(str::to_owned), switches.to_vec()),
                scope,
                id,
                agent: None,
                level,
            }
        }
    }

    fn change(&self) -> LevelChange<'_> {
        match &self.agent {
            Some(agent) => LevelChange::Agent(agent, self.level),
            None => LevelChange::Scope(self.level),
        }
    }

    /// An owner's pure lowering: Standard, or a level no higher than a granting
    /// row of the owner's that it replaces.
    fn pure_lowering(&self, conn: &Connection) -> bool {
        let Some(level) = self.level else {
            return false;
        };
        if level == TrustLevel::Standard {
            return true;
        }
        match &self.agent {
            None => {
                let stored = trust::get_setting(conn, self.scope, self.id).unwrap();
                stored.grants && stored.level.is_some_and(|was| level <= was)
            }
            Some(agent) => trust::get_agent_row(conn, self.scope, self.id, agent)
                .unwrap()
                .is_some_and(|(was, origin, grants)| {
                    grants && origin == AgentLevelOrigin::Human && level <= was
                }),
        }
    }

    fn describe(&self) -> String {
        format!(
            "{} {:?} {:?} agent {:?} -> {:?}",
            if self.level.is_some() {
                "PUT"
            } else {
                "DELETE"
            },
            self.scope,
            self.id,
            self.agent,
            self.level
        )
    }
}

/// A delete: a room, the run, or a workflow (and its runs).
#[derive(Debug, Clone, Copy)]
enum Gone {
    Room(&'static str),
    Run,
    Workflow(&'static str),
}

impl Gone {
    fn random(rng: &mut Rng) -> Self {
        // w0 twice as often: its deletion is the one that cascades to the run.
        match rng.below(8) {
            0 => Self::Run,
            1 => Self::Workflow(WORKFLOWS[rng.below(2) as usize]),
            2 => Self::Workflow(WORKFLOWS[0]),
            _ => Self::Room(ROOMS[rng.below(ROOMS.len() as u64) as usize]),
        }
    }

    fn apply(self, conn: &Connection) {
        let (table, id) = match self {
            Self::Room(id) => ("discussions", id),
            Self::Run => ("workflow_runs", RUN),
            Self::Workflow(id) => ("workflows", id),
        };
        conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])
            .unwrap();
    }

    /// Whether the run goes with it.
    fn ends_run(self) -> bool {
        matches!(self, Self::Run) || matches!(self, Self::Workflow(id) if id == WORKFLOWS[0])
    }

    /// Whether a launch from `origin` can still happen once this is gone.
    fn spares(self, origin: &TrustOrigin) -> bool {
        match self {
            Self::Room(id) => !origin.discussion_ids.iter().any(|room| room == id),
            Self::Run => origin.workflow_run_id.is_none(),
            Self::Workflow(id) => {
                origin.workflow_id.as_deref() != Some(id)
                    && (id != WORKFLOWS[0] || origin.workflow_run_id.is_none())
            }
        }
    }
}

/// How many cases broke one property, and the first of them.
#[derive(Default)]
struct Finding {
    count: usize,
    first: Option<String>,
}

impl Finding {
    fn note(&mut self, report: impl FnOnce() -> String) {
        self.count += 1;
        if self.first.is_none() {
            self.first = Some(report());
        }
    }
}

/// The first level that rose among `compared`, as a line naming its origin.
fn risen(
    origins: &[TrustOrigin],
    switches: &[(AgentType, bool)],
    before: &[TrustLevel],
    after: &[TrustLevel],
    compared: impl Fn(&TrustOrigin) -> bool,
) -> Option<String> {
    let per_origin = 1 + 2 * switches.len();
    before
        .iter()
        .zip(after)
        .enumerate()
        .find(|(at, (was, now))| now > was && compared(&origins[at / per_origin]))
        .map(|(at, (was, now))| {
            format!(
                "{:?} rose {was:?} -> {now:?} (measure {})",
                origins[at / per_origin],
                at % per_origin
            )
        })
}

/// The room of a deleted run keeps its workflow's caps: the run origin of one
/// room, read again once the run is gone as that room alone, never rises. With
/// another room, the workflow's granting level let that room's old-switch row
/// cap the run's launch; the copied caps confine and do not, and the copy
/// still holds the room under the workflow's cap.
fn run_rooms_lost_caps(
    origins: &[TrustOrigin],
    switches: &[(AgentType, bool)],
    before: &[TrustLevel],
    after: &[TrustLevel],
) -> Option<String> {
    let per_origin = 1 + 2 * switches.len();
    for (run_at, origin) in origins.iter().enumerate() {
        if origin.workflow_run_id.is_none() || origin.discussion_ids.len() != 1 {
            continue;
        }
        let alone = TrustOrigin {
            discussion_ids: origin.discussion_ids.clone(),
            ..TrustOrigin::default()
        };
        let alone_at = origins.iter().position(|kept| *kept == alone)?;
        for measure in 0..per_origin {
            let (was, now) = (
                before[run_at * per_origin + measure],
                after[alone_at * per_origin + measure],
            );
            if now > was {
                return Some(format!(
                    "{origin:?} rose {was:?} -> {now:?} once read as its rooms alone (measure {measure})"
                ));
            }
        }
    }
    None
}

fn run_cases(seed: u64, cases: usize, max_rooms: u32) {
    let conn = connection();
    let origins = origins(max_rooms);
    let mut rng = Rng(seed);
    let (mut missed, mut lifted, mut refused) =
        (Finding::default(), Finding::default(), Finding::default());
    let (mut writes, mut judged_raises, mut real_raises, mut deletes, mut lowerings) =
        (0, 0, 0, 0, 0);
    let started = std::time::Instant::now();
    for case in 0..cases {
        conn.execute_batch("BEGIN; PRAGMA defer_foreign_keys = ON;")
            .unwrap();
        let palette = rng.chance(30);
        let config = configure(&conn, &mut rng, palette);
        let switches: Vec<(AgentType, bool)> = AGENTS
            .iter()
            .map(|agent| (agent.clone(), rng.chance(50)))
            .collect();
        let before = every_level(&conn, &origins, &switches).unwrap();
        let context = || format!("switches {switches:?}\n{}", config.join("\n"));
        if rng.chance(65) {
            writes += 1;
            let write = Write::random(&mut rng, &switches, palette);
            let raising = judge_write(&conn, &write.reach, write.change()).unwrap();
            let after = trust::with_change(&conn, write.scope, write.id, write.change(), |conn| {
                every_level(conn, &origins, &switches)
            })
            .unwrap();
            let rose = risen(&origins, &switches, &before, &after, |_| true);
            if raising {
                judged_raises += 1;
                real_raises += usize::from(rose.is_some());
            } else if let Some(rose) = &rose {
                missed.note(|| {
                    format!(
                        "case {case}: {} was judged not to raise, yet {rose}\n{}",
                        write.describe(),
                        context()
                    )
                });
            }
            if write.pure_lowering(&conn) {
                lowerings += 1;
                if raising {
                    refused.note(|| {
                        format!(
                            "case {case}: the owner's lowering {} was judged a raise\n{}",
                            write.describe(),
                            context()
                        )
                    });
                }
            }
        } else {
            deletes += 1;
            let gone = Gone::random(&mut rng);
            conn.execute_batch("SAVEPOINT gone;").unwrap();
            gone.apply(&conn);
            let after = every_level(&conn, &origins, &switches).unwrap();
            conn.execute_batch("ROLLBACK TO gone; RELEASE gone;")
                .unwrap();
            if let Some(rose) = risen(&origins, &switches, &before, &after, |origin| {
                gone.spares(origin)
            }) {
                lifted.note(|| format!("case {case}: deleting {gone:?}, {rose}\n{}", context()));
            }
            if gone.ends_run() {
                if let Some(rose) = run_rooms_lost_caps(&origins, &switches, &before, &after) {
                    lifted
                        .note(|| format!("case {case}: deleting {gone:?}, {rose}\n{}", context()));
                }
            }
        }
        conn.execute_batch("ROLLBACK;").unwrap();
    }
    eprintln!(
        "{cases} cases (seed {seed:#x}), {} origins each, in {:?}: {writes} writes, \
         {judged_raises} judged raises ({real_raises} rose somewhere), {lowerings} pure \
         lowerings, {deletes} deletes; missed raises {}, deletes that lifted {}, lowerings \
         refused {}",
        origins.len(),
        started.elapsed(),
        missed.count,
        lifted.count,
        refused.count
    );
    let firsts: Vec<String> = [missed, lifted, refused]
        .into_iter()
        .filter_map(|finding| finding.first)
        .collect();
    assert!(firsts.is_empty(), "{}", firsts.join("\n\n"));
}

// 1500 cases in three parts of 500, one seed each: they run side by side, and
// none nears the runner's 300 s limit (one run of 1500 timed out on CI).
#[test]
fn a_change_never_raises_what_it_was_not_judged_to() {
    run_cases(0x7777_1234_ABCD_0042, 500, 2);
}

#[test]
fn a_change_never_raises_what_it_was_not_judged_to_second_part() {
    run_cases(0x5EED_2103_0000_0002, 500, 2);
}

#[test]
fn a_change_never_raises_what_it_was_not_judged_to_third_part() {
    run_cases(0x5EED_2103_0000_0003, 500, 2);
}

/// Three rooms per origin and more cases: `cargo test -- --ignored`.
#[test]
#[ignore = "about seven minutes"]
fn a_change_never_raises_what_it_was_not_judged_to_with_three_rooms() {
    run_cases(0x0BAD_C0FF_EE15_2103, 6000, 3);
}

/// A workflow's level caps the rooms of its runs even where a room's own
/// rows decide nothing a workflow probe sees: removing it is a raise.
#[test]
fn removing_a_workflow_level_that_caps_its_run_rooms_is_a_raise() {
    let conn = connection();
    let set = |scope, id, level| trust::set_level(&conn, scope, id, level, "Romu").unwrap();
    set(TrustScope::Instance, None, TrustLevel::Standard);
    set(
        TrustScope::Workflow,
        Some(WORKFLOWS[0]),
        TrustLevel::Standard,
    );
    set(TrustScope::Room, Some("r0"), TrustLevel::Standard);
    let claude = trust::agent_key(&AgentType::ClaudeCode);
    for (room, level, origin) in [
        ("r0", TrustLevel::Full, AgentLevelOrigin::Human),
        (RUN_ROOM, TrustLevel::Trusted, AgentLevelOrigin::Migration),
    ] {
        trust::set_agent_level_as(
            &conn,
            TrustScope::Room,
            Some(room),
            &claude,
            level,
            origin,
            "Romu",
            Gated::Yes,
        )
        .unwrap();
    }
    let both = TrustOrigin {
        discussion_ids: vec!["r0".into(), RUN_ROOM.into()],
        ..TrustOrigin::default()
    };
    let launch = |conn: &Connection| {
        crate::core::access_launch::level_for(conn, &both, &AgentType::ClaudeCode, true)
            .unwrap()
            .0
    };
    assert_eq!(launch(&conn), TrustLevel::Standard);
    let lifted = trust::with_change(
        &conn,
        TrustScope::Workflow,
        Some(WORKFLOWS[0]),
        LevelChange::Scope(None),
        |conn| Ok(launch(conn)),
    )
    .unwrap();
    assert!(lifted > TrustLevel::Standard, "the case lifts a launch");
    let reach = Reach::scope(
        TrustScope::Workflow,
        Some(WORKFLOWS[0].into()),
        vec![(AgentType::ClaudeCode, true), (AgentType::Codex, false)],
    );
    assert!(judge_write(&conn, &reach, LevelChange::Scope(None)).unwrap());
}

/// What a room opens later is capped by the rows it has then: removing a
/// cap from a room that lends nothing yet is a raise all the same.
#[test]
fn removing_a_rooms_cap_before_it_lends_anything_is_a_raise() {
    let conn = connection();
    trust::set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "Romu",
    )
    .unwrap();
    trust::set_level_as(
        &conn,
        TrustScope::Room,
        Some("r1"),
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    let reach = Reach::scope(
        TrustScope::Room,
        Some("r1".into()),
        vec![(AgentType::ClaudeCode, false), (AgentType::Codex, false)],
    );
    assert!(judge_write(&conn, &reach, LevelChange::Scope(None)).unwrap());
}

/// The owner lowering a room's granting row is never a pin, even when the
/// room that delegated to it holds it below that row.
#[test]
fn lowering_a_granting_row_under_a_lender_is_not_a_raise() {
    let conn = connection();
    // The delegation's orchestration rows are left out, as in the cases.
    conn.execute_batch("BEGIN; PRAGMA defer_foreign_keys = ON;")
        .unwrap();
    let set = |scope, id, level| trust::set_level(&conn, scope, id, level, "Romu").unwrap();
    set(TrustScope::Instance, None, TrustLevel::Full);
    set(TrustScope::Room, Some("r1"), TrustLevel::Standard);
    set(TrustScope::Room, Some("r3"), TrustLevel::Full);
    delegate(&conn, "r1", "r3");
    assert_eq!(
        trust::effective(&conn, &TrustOrigin::room("r3"))
            .unwrap()
            .level,
        TrustLevel::Standard
    );
    let reach = Reach::scope(
        TrustScope::Room,
        Some("r3".into()),
        vec![(AgentType::ClaudeCode, false), (AgentType::Codex, false)],
    );
    assert!(!judge_write(&conn, &reach, LevelChange::Scope(Some(TrustLevel::Trusted))).unwrap());
}
