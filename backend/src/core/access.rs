//! KT-2103 — what one launch can do on disk and through Kronn's tools, decided
//! from the access level, the agent, the host and the room's projects. Pure:
//! no database, no IO. Launch paths, the broker and the scope block read this
//! one answer instead of each deciding from a switch.

use serde::Serialize;

use crate::core::home_credentials::Reach as CredentialReach;
use crate::models::discussion_scope::{CheckoutState, ScopeAccess};
use crate::models::{AgentType, TrustLevel, TrustScope};

/// Where a launch comes from: only a discussion or a workflow step follows the
/// level; a task worker and an audit keep their own fixed policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchKind {
    Discussion,
    WorkflowStep,
    TaskWorker,
    Audit,
}

/// What the host can do for the launch, read once by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostFacts {
    pub in_container: bool,
    /// An OS sandbox (seatbelt, bubblewrap) can be applied to the agent.
    pub sandbox_available: bool,
    pub windows_or_wsl: bool,
}

/// Where the level in force came from (the shape of `db::trust::AgentTrust`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessSource {
    pub scope: TrustScope,
    pub id: Option<String>,
    pub agent_exception: bool,
    pub migrated: bool,
}

/// How the room sees one project of the launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectKind {
    /// The room's own repository (the work directory).
    Own,
    Opened(ScopeAccess),
    NotOpened,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInput {
    pub project_id: Option<String>,
    pub kind: ProjectKind,
    pub checkout: CheckoutState,
    /// The checkout is, contains or sits inside Kronn's data directory.
    pub overlaps_kronn_data: bool,
}

#[derive(Debug, Clone)]
pub struct AccessInput<'a> {
    pub agent: &'a AgentType,
    pub launch: LaunchKind,
    /// The level the agent runs under (its exception included).
    pub level: TrustLevel,
    pub source: AccessSource,
    /// The room's or workflow's level with no agent exception: reach and
    /// approvals follow it, so an exception never opens a project for the room.
    pub reach_level: TrustLevel,
    pub host: HostFacts,
    pub native_enabled: bool,
    pub http_tools_enabled: bool,
    /// A step with a read policy never writes, whatever the level.
    pub read_policy: bool,
    pub projects: &'a [ProjectInput],
}

/// Stable codes for the API and the elevation card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    LevelFull,
    MigratedSwitch,
    CodexSandboxUnavailableInContainer,
    HostSandboxUnavailable,
    NativeNotConfinedBySystem,
    NativeNotEnabled,
    /// KT-2451 — OpenCode below Accès complet: never launched.
    NativeFullLevelRequired,
    ReadPolicy,
    TaskWorkerPolicy,
    AuditPolicy,
    HttpToolsOff,
    // Per root.
    ReadOnlyGrant,
    CheckoutInvalid,
    HooksPathIsRoot,
    OverlapsKronnData,
    BeyondSandboxCapacity,
    PlatformUnsupported,
}

impl Reason {
    pub fn code(self) -> &'static str {
        match self {
            Self::LevelFull => "level_full",
            Self::MigratedSwitch => "migrated_switch",
            Self::CodexSandboxUnavailableInContainer => "codex_sandbox_unavailable_in_container",
            Self::HostSandboxUnavailable => "host_sandbox_unavailable",
            Self::NativeNotConfinedBySystem => "native_not_confined_by_system",
            Self::NativeNotEnabled => "native_not_enabled",
            Self::NativeFullLevelRequired => "native_full_level_required",
            Self::ReadPolicy => "read_policy",
            Self::TaskWorkerPolicy => "task_worker_policy",
            Self::AuditPolicy => "audit_policy",
            Self::HttpToolsOff => "http_tools_off",
            Self::ReadOnlyGrant => "read_only_grant",
            Self::CheckoutInvalid => "checkout_invalid",
            Self::HooksPathIsRoot => "hooks_path_is_root",
            Self::OverlapsKronnData => "overlaps_kronn_data",
            Self::BeyondSandboxCapacity => "beyond_sandbox_capacity",
            Self::PlatformUnsupported => "platform_unsupported",
        }
    }
}

/// What holds the agent in, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confinement {
    ClaudeSandbox,
    KronnCodexProfile,
    /// A native ACP runtime limited by Kronn's permission broker only.
    Broker,
    WorkspaceTools,
    WorkerLane,
    AuditForced,
    /// Today's restricted launch: Kronn's tools only, no edit, no shell.
    Restricted,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RootMode {
    /// The room's own repository.
    Own,
    Read,
    Write,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessRoot {
    pub project_id: Option<String>,
    pub mode: RootMode,
    pub why: Option<Reason>,
}

impl AccessRoot {
    /// Whether the agent edits this root: the scope block says "never edit"
    /// exactly when this is false.
    pub fn edits(&self) -> bool {
        matches!(self.mode, RootMode::Own | RootMode::Write)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveAccess {
    pub level: TrustLevel,
    pub source: AccessSource,
    pub launchable: Result<(), Reason>,
    pub confinement: Confinement,
    pub reasons: Vec<Reason>,
    pub roots: Vec<AccessRoot>,
    /// Every registered project is reached on disk (Accès complet).
    pub every_project: bool,
    pub credentials: CredentialReach,
    /// Kronn's tools reach every project at this scope access.
    pub bridge_all: Option<ScopeAccess>,
    /// KT-2103 (N8) — the registered projects' directories, read by the launch:
    /// a confined one hides their secrets too, opened or not.
    pub registered: Vec<std::path::PathBuf>,
    /// Why the registered projects could not be read: a confined launch then
    /// cannot hide their secrets and is refused (F4).
    pub registered_unread: Option<String>,
}

/// What a turn ran with, stored on its message so the UI and an audit can show
/// it later: the level, what held the agent in, and where the level came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccessRecord {
    pub level: &'static str,
    pub confinement: Confinement,
    /// `scope` and `id` of the level in force, `agent_exception` when a row for
    /// this agent set it, `migrated` when the old switch did; `switch` or
    /// `task_worker` when no level decision applied to the launch.
    pub origin: String,
    pub reasons: Vec<&'static str>,
}

impl AccessRecord {
    /// A launch that had no access decision: the old switch, or a worker lane.
    pub fn without_decision(full_access: bool, task_worker: bool) -> Self {
        let (level, confinement, origin) = if task_worker {
            ("standard", Confinement::WorkerLane, "task_worker")
        } else if full_access {
            ("full", Confinement::None, "switch")
        } else {
            ("standard", Confinement::Restricted, "switch")
        };
        Self {
            level,
            confinement,
            origin: origin.into(),
            reasons: Vec::new(),
        }
    }

    /// An HTTP turn whose tool executor was withheld, as [`effective_access`]
    /// records tools that are off.
    pub fn without_http_tools(mut self) -> Self {
        self.confinement = Confinement::Restricted;
        self.reasons.push(Reason::HttpToolsOff.code());
        self
    }
}

impl EffectiveAccess {
    pub fn record(&self) -> AccessRecord {
        let mut origin = self.source.scope.as_str().to_owned();
        if let Some(id) = &self.source.id {
            origin = format!("{origin}:{id}");
        }
        if self.source.agent_exception {
            origin.push_str("+agent");
        }
        if self.source.migrated {
            origin.push_str("+migrated");
        }
        AccessRecord {
            level: self.level.as_str(),
            confinement: self.confinement,
            origin,
            reasons: self.reasons.iter().map(|reason| reason.code()).collect(),
        }
    }

    pub fn root(&self, project_id: Option<&str>) -> Option<&AccessRoot> {
        self.roots
            .iter()
            .find(|root| root.project_id.as_deref() == project_id)
    }
}

fn is_native(agent: &AgentType) -> bool {
    matches!(
        agent,
        AgentType::OpenCode
            | AgentType::GeminiCli
            | AgentType::CopilotCli
            | AgentType::Kiro
            | AgentType::Vibe
    )
}

fn is_http(agent: &AgentType) -> bool {
    matches!(
        agent,
        AgentType::Ollama | AgentType::LiteLlm | AgentType::Nvidia | AgentType::Custom
    )
}

fn root(project: &ProjectInput, mode: RootMode, why: Option<Reason>) -> AccessRoot {
    AccessRoot {
        project_id: project.project_id.clone(),
        mode,
        why,
    }
}

/// One project's root under a confined engine. `sandbox` engines (Claude Code,
/// Codex) cannot open a checkout the sandbox cannot carry; the broker and the
/// workspace tools do not need that.
fn confined_root(project: &ProjectInput, sandbox: bool) -> Option<AccessRoot> {
    if project.overlaps_kronn_data {
        return Some(root(
            project,
            RootMode::Closed,
            Some(Reason::OverlapsKronnData),
        ));
    }
    match project.kind {
        ProjectKind::NotOpened => None,
        ProjectKind::Own if project.checkout == CheckoutState::HooksAtRoot => {
            Some(root(project, RootMode::Read, Some(Reason::HooksPathIsRoot)))
        }
        ProjectKind::Own => Some(root(project, RootMode::Own, None)),
        ProjectKind::Opened(ScopeAccess::Read | ScopeAccess::Plan) => {
            Some(root(project, RootMode::Read, Some(Reason::ReadOnlyGrant)))
        }
        ProjectKind::Opened(ScopeAccess::Code) => Some(match project.checkout {
            CheckoutState::Openable => root(project, RootMode::Write, None),
            // Hooks would run on every file: readable, never writable.
            CheckoutState::HooksAtRoot => {
                root(project, RootMode::Read, Some(Reason::HooksPathIsRoot))
            }
            CheckoutState::NotOpenable => {
                root(project, RootMode::Closed, Some(Reason::CheckoutInvalid))
            }
            CheckoutState::LeftOut if sandbox => root(
                project,
                RootMode::Closed,
                Some(Reason::BeyondSandboxCapacity),
            ),
            CheckoutState::LeftOut => root(project, RootMode::Write, None),
        }),
    }
}

/// A launch nothing confines: a project is a root as the room opened it, and
/// with `every_project` (Accès complet) the others are roots too. Kronn's own
/// data stays closed either way.
fn unconfined_root(project: &ProjectInput, every_project: bool) -> Option<AccessRoot> {
    if project.overlaps_kronn_data {
        return Some(root(
            project,
            RootMode::Closed,
            Some(Reason::OverlapsKronnData),
        ));
    }
    match project.kind {
        // Kronn's broker and file tools close an own hooks path at every level.
        ProjectKind::Own if project.checkout == CheckoutState::HooksAtRoot => {
            Some(root(project, RootMode::Read, Some(Reason::HooksPathIsRoot)))
        }
        ProjectKind::Own => Some(root(project, RootMode::Own, None)),
        // Full project reach supersedes the saved grant for this decision.
        // An unconfined runtime alone (e.g. a migrated switch) does not.
        ProjectKind::Opened(ScopeAccess::Read | ScopeAccess::Plan) if !every_project => {
            Some(root(project, RootMode::Read, Some(Reason::ReadOnlyGrant)))
        }
        ProjectKind::Opened(_) => Some(root(project, RootMode::Write, None)),
        ProjectKind::NotOpened => every_project.then(|| root(project, RootMode::Write, None)),
    }
}

fn restricted_roots(input: &AccessInput<'_>, why: Reason) -> Vec<AccessRoot> {
    input
        .projects
        .iter()
        .filter(|project| project.kind != ProjectKind::NotOpened)
        .map(|project| {
            let why = if project.overlaps_kronn_data {
                Reason::OverlapsKronnData
            } else {
                why
            };
            root(project, RootMode::Closed, Some(why))
        })
        .collect()
}

/// A step with a read policy edits nothing, whatever it was opened for.
fn demote_to_read(roots: &mut [AccessRoot]) {
    for entry in roots {
        if entry.edits() {
            entry.mode = RootMode::Read;
            entry.why = Some(Reason::ReadPolicy);
        }
    }
}

pub fn effective_access(input: &AccessInput<'_>) -> EffectiveAccess {
    let mut out = EffectiveAccess {
        level: input.level,
        source: input.source.clone(),
        launchable: Ok(()),
        confinement: Confinement::None,
        reasons: Vec::new(),
        roots: Vec::new(),
        every_project: false,
        credentials: CredentialReach::Sandboxed,
        bridge_all: None,
        registered: Vec::new(),
        registered_unread: None,
    };
    if is_native(input.agent) {
        out.reasons.push(Reason::NativeNotConfinedBySystem);
        if !input.native_enabled {
            out.launchable = Err(Reason::NativeNotEnabled);
            out.reasons.push(Reason::NativeNotEnabled);
            out.confinement = Confinement::Broker;
            return out;
        }
        let full = input.level == TrustLevel::Full && !input.read_policy;
        if crate::agents::runner::runs_only_at_full_access(input.agent) && !full {
            out.launchable = Err(Reason::NativeFullLevelRequired);
            out.reasons = vec![Reason::NativeFullLevelRequired];
            out.reasons
                .extend(input.read_policy.then_some(Reason::ReadPolicy));
            out.confinement = Confinement::Restricted;
            return out;
        }
    }
    // Workers and audits keep their own policies: the level changes nothing.
    let policy = match input.launch {
        LaunchKind::TaskWorker => Some((Confinement::WorkerLane, Reason::TaskWorkerPolicy)),
        LaunchKind::Audit => Some((Confinement::AuditForced, Reason::AuditPolicy)),
        _ => None,
    };
    if let Some((confinement, reason)) = policy {
        out.confinement = confinement;
        out.reasons.push(reason);
        out.roots = input
            .projects
            .iter()
            .filter(|project| project.kind == ProjectKind::Own)
            .filter_map(|project| confined_root(project, true))
            .collect();
        return out;
    }

    let migrated = input.source.migrated && input.source.agent_exception;
    let full = input.level == TrustLevel::Full && !input.read_policy;
    let engine_full = full && !is_http(input.agent);
    if full {
        out.reasons.push(Reason::LevelFull);
        if migrated {
            out.reasons.push(Reason::MigratedSwitch);
        }
        // A migrated switch decides confinement only, never reach.
        out.every_project = !migrated;
    }
    if input.read_policy {
        out.reasons.push(Reason::ReadPolicy);
    }
    // Reach and approvals follow the scope's own level, never an exception.
    if input.reach_level == TrustLevel::Full && !input.read_policy {
        out.bridge_all = Some(ScopeAccess::Plan);
    }

    let agent = input.agent;
    let every = out.every_project;
    if is_http(agent) {
        if !input.http_tools_enabled {
            out.confinement = Confinement::Restricted;
            out.reasons.push(Reason::HttpToolsOff);
            return out;
        }
        out.confinement = Confinement::WorkspaceTools;
        out.roots = input
            .projects
            .iter()
            .filter_map(|project| {
                if full {
                    unconfined_root(project, every)
                } else {
                    confined_root(project, false)
                }
            })
            .collect();
    } else if is_native(agent) {
        out.confinement = if engine_full {
            Confinement::None
        } else {
            Confinement::Broker
        };
        out.credentials = if engine_full {
            CredentialReach::FullAccess
        } else {
            CredentialReach::Sandboxed
        };
        out.roots = input
            .projects
            .iter()
            .filter_map(|project| {
                if full {
                    unconfined_root(project, every)
                } else {
                    confined_root(project, false)
                }
            })
            .collect();
    } else if *agent == AgentType::Codex && input.host.in_container && input.read_policy {
        // Nothing holds a read policy there: the launch is restricted, never unconfined.
        out.confinement = Confinement::Restricted;
        out.reasons.push(Reason::CodexSandboxUnavailableInContainer);
        out.roots = restricted_roots(input, Reason::CodexSandboxUnavailableInContainer);
    } else if *agent == AgentType::Codex && input.host.in_container {
        // Codex's own sandbox does not run in a container: it is never confined.
        out.confinement = Confinement::None;
        out.credentials = CredentialReach::FullAccess;
        out.reasons.push(Reason::CodexSandboxUnavailableInContainer);
        out.roots = input
            .projects
            .iter()
            .filter_map(|project| unconfined_root(project, every))
            .collect();
    } else if engine_full {
        out.confinement = Confinement::None;
        out.credentials = CredentialReach::FullAccess;
        out.roots = input
            .projects
            .iter()
            .filter_map(|project| unconfined_root(project, every))
            .collect();
    } else if !input.host.sandbox_available || input.host.windows_or_wsl {
        out.confinement = Confinement::Restricted;
        let why = if input.host.windows_or_wsl {
            Reason::PlatformUnsupported
        } else {
            Reason::HostSandboxUnavailable
        };
        out.reasons.push(why);
        out.roots = restricted_roots(input, why);
    } else {
        out.confinement = if *agent == AgentType::Codex {
            Confinement::KronnCodexProfile
        } else {
            Confinement::ClaudeSandbox
        };
        out.roots = input
            .projects
            .iter()
            .filter_map(|project| confined_root(project, true))
            .collect();
    }
    if input.read_policy {
        demote_to_read(&mut out.roots);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::discussion_scope::{edit_access, EditAccess};

    const AGENTS: [AgentType; 11] = [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::Vibe,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::CopilotCli,
        AgentType::Ollama,
        AgentType::LiteLlm,
        AgentType::Nvidia,
        AgentType::Custom,
    ];
    const LEVELS: [TrustLevel; 3] = [TrustLevel::Standard, TrustLevel::Trusted, TrustLevel::Full];
    const SANDBOX: HostFacts = HostFacts {
        in_container: false,
        sandbox_available: true,
        windows_or_wsl: false,
    };
    const DOCKER: HostFacts = HostFacts {
        in_container: true,
        sandbox_available: false,
        windows_or_wsl: false,
    };
    const BARE: HostFacts = HostFacts {
        in_container: false,
        sandbox_available: false,
        windows_or_wsl: false,
    };
    const CHECKOUTS: [CheckoutState; 4] = [
        CheckoutState::Openable,
        CheckoutState::HooksAtRoot,
        CheckoutState::NotOpenable,
        CheckoutState::LeftOut,
    ];

    fn project(id: &str, kind: ProjectKind, checkout: CheckoutState) -> ProjectInput {
        ProjectInput {
            project_id: Some(id.into()),
            kind,
            checkout,
            overlaps_kronn_data: false,
        }
    }

    fn source(agent_exception: bool, migrated: bool) -> AccessSource {
        AccessSource {
            scope: TrustScope::Room,
            id: Some("room".into()),
            agent_exception,
            migrated,
        }
    }

    fn input<'a>(
        agent: &'a AgentType,
        level: TrustLevel,
        host: HostFacts,
        projects: &'a [ProjectInput],
    ) -> AccessInput<'a> {
        AccessInput {
            agent,
            launch: LaunchKind::Discussion,
            level,
            source: source(false, false),
            reach_level: level,
            host,
            native_enabled: true,
            http_tools_enabled: true,
            read_policy: false,
            projects,
        }
    }

    fn mode_of(access: &EffectiveAccess, id: &str) -> Option<RootMode> {
        access.root(Some(id)).map(|root| root.mode)
    }

    fn everything() -> Vec<ProjectInput> {
        let mut projects = vec![project("own", ProjectKind::Own, CheckoutState::Openable)];
        for checkout in CHECKOUTS {
            for (name, access) in [
                ("read", ScopeAccess::Read),
                ("plan", ScopeAccess::Plan),
                ("code", ScopeAccess::Code),
            ] {
                projects.push(project(
                    &format!("{name}-{checkout:?}"),
                    ProjectKind::Opened(access),
                    checkout,
                ));
            }
        }
        projects.push(project(
            "closed",
            ProjectKind::NotOpened,
            CheckoutState::Openable,
        ));
        projects
    }

    #[test]
    fn claude_code_confined_edits_its_repository_and_code_roots_only() {
        let projects = [
            project("own", ProjectKind::Own, CheckoutState::Openable),
            project(
                "rd",
                ProjectKind::Opened(ScopeAccess::Read),
                CheckoutState::Openable,
            ),
            project(
                "pl",
                ProjectKind::Opened(ScopeAccess::Plan),
                CheckoutState::Openable,
            ),
            project(
                "cd",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::Openable,
            ),
            project("no", ProjectKind::NotOpened, CheckoutState::Openable),
        ];
        for level in [TrustLevel::Standard, TrustLevel::Trusted] {
            let access =
                effective_access(&input(&AgentType::ClaudeCode, level, SANDBOX, &projects));
            assert_eq!(access.launchable, Ok(()));
            assert_eq!(access.confinement, Confinement::ClaudeSandbox);
            assert_eq!(mode_of(&access, "own"), Some(RootMode::Own));
            assert_eq!(mode_of(&access, "rd"), Some(RootMode::Read));
            assert_eq!(mode_of(&access, "pl"), Some(RootMode::Read));
            assert_eq!(mode_of(&access, "cd"), Some(RootMode::Write));
            assert_eq!(mode_of(&access, "no"), None);
            assert!(!access.every_project);
            assert_eq!(access.credentials, CredentialReach::Sandboxed);
            assert_eq!(access.bridge_all, None);
        }
    }

    #[test]
    fn a_code_grant_that_cannot_be_opened_says_why() {
        let projects = [
            project(
                "hooks",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::HooksAtRoot,
            ),
            project(
                "link",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::NotOpenable,
            ),
            project(
                "big",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::LeftOut,
            ),
        ];
        let access = effective_access(&input(
            &AgentType::ClaudeCode,
            TrustLevel::Standard,
            SANDBOX,
            &projects,
        ));
        let why = |id| access.root(Some(id)).map(|root| (root.mode, root.why));
        assert_eq!(
            why("hooks"),
            Some((RootMode::Read, Some(Reason::HooksPathIsRoot)))
        );
        assert_eq!(
            why("link"),
            Some((RootMode::Closed, Some(Reason::CheckoutInvalid)))
        );
        assert_eq!(
            why("big"),
            Some((RootMode::Closed, Some(Reason::BeyondSandboxCapacity)))
        );
    }

    #[test]
    fn claude_code_full_is_unconfined_and_reaches_every_project() {
        let projects = everything();
        let access = effective_access(&input(
            &AgentType::ClaudeCode,
            TrustLevel::Full,
            SANDBOX,
            &projects,
        ));
        assert_eq!(access.confinement, Confinement::None);
        assert!(access.reasons.contains(&Reason::LevelFull));
        assert!(access.every_project);
        assert_eq!(access.credentials, CredentialReach::FullAccess);
        assert_eq!(access.bridge_all, Some(ScopeAccess::Plan));
        assert_eq!(mode_of(&access, "closed"), Some(RootMode::Write));
    }

    #[test]
    fn claude_code_on_a_host_without_a_sandbox_is_restricted() {
        let projects = [project(
            "cd",
            ProjectKind::Opened(ScopeAccess::Code),
            CheckoutState::Openable,
        )];
        for host in [
            BARE,
            HostFacts {
                windows_or_wsl: true,
                ..SANDBOX
            },
        ] {
            let access = effective_access(&input(
                &AgentType::ClaudeCode,
                TrustLevel::Standard,
                host,
                &projects,
            ));
            assert_eq!(access.confinement, Confinement::Restricted);
            let why = if host.windows_or_wsl {
                Reason::PlatformUnsupported
            } else {
                Reason::HostSandboxUnavailable
            };
            assert!(access.reasons.contains(&why));
            assert!(access.roots.iter().all(|root| !root.edits()));
        }
        let windows = HostFacts {
            windows_or_wsl: true,
            ..SANDBOX
        };
        let access = effective_access(&input(
            &AgentType::ClaudeCode,
            TrustLevel::Standard,
            windows,
            &projects,
        ));
        assert_eq!(access.roots[0].why, Some(Reason::PlatformUnsupported));
        assert!(access.reasons.contains(&Reason::PlatformUnsupported));
        assert!(!access.reasons.contains(&Reason::HostSandboxUnavailable));
    }

    #[test]
    fn codex_is_confined_by_kronns_profile_and_never_in_a_container() {
        let projects = [
            project("own", ProjectKind::Own, CheckoutState::Openable),
            project(
                "cd",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::Openable,
            ),
        ];
        let access = effective_access(&input(
            &AgentType::Codex,
            TrustLevel::Standard,
            SANDBOX,
            &projects,
        ));
        assert_eq!(access.confinement, Confinement::KronnCodexProfile);
        assert_eq!(mode_of(&access, "cd"), Some(RootMode::Write));
        for level in LEVELS {
            let access = effective_access(&input(&AgentType::Codex, level, DOCKER, &projects));
            assert_eq!(access.confinement, Confinement::None, "{level:?}");
            assert!(access
                .reasons
                .contains(&Reason::CodexSandboxUnavailableInContainer));
            assert_eq!(access.every_project, level == TrustLevel::Full);
        }
        let access = effective_access(&input(
            &AgentType::Codex,
            TrustLevel::Standard,
            BARE,
            &projects,
        ));
        assert_eq!(access.confinement, Confinement::Restricted);
    }

    #[test]
    fn a_native_agent_runs_at_every_level_limited_by_the_broker() {
        let projects = [
            project("own", ProjectKind::Own, CheckoutState::Openable),
            project(
                "cd",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::LeftOut,
            ),
            project("no", ProjectKind::NotOpened, CheckoutState::Openable),
        ];
        for agent in &AGENTS[2..7] {
            for level in [TrustLevel::Standard, TrustLevel::Trusted] {
                for host in [SANDBOX, DOCKER, BARE] {
                    let access = effective_access(&input(agent, level, host, &projects));
                    if *agent == AgentType::OpenCode {
                        // KT-2451 — OpenCode starts only at Accès complet.
                        assert_eq!(access.launchable, Err(Reason::NativeFullLevelRequired));
                        assert!(access.roots.is_empty() && access.bridge_all.is_none());
                        continue;
                    }
                    assert_eq!(access.launchable, Ok(()));
                    assert_eq!(access.confinement, Confinement::Broker);
                    assert!(access.reasons.contains(&Reason::NativeNotConfinedBySystem));
                    assert_eq!(mode_of(&access, "cd"), Some(RootMode::Write));
                    assert_eq!(mode_of(&access, "no"), None);
                }
            }
            let full = effective_access(&input(agent, TrustLevel::Full, SANDBOX, &projects));
            assert_eq!(full.confinement, Confinement::None);
            assert!(full.reasons.contains(&Reason::NativeNotConfinedBySystem));
            assert_eq!(mode_of(&full, "no"), Some(RootMode::Write));
        }
    }

    #[test]
    fn a_native_agent_not_enabled_is_not_launchable_at_any_level() {
        let projects = everything();
        for agent in &AGENTS[2..7] {
            for level in LEVELS {
                let mut request = input(agent, level, SANDBOX, &projects);
                request.native_enabled = false;
                let access = effective_access(&request);
                assert_eq!(access.launchable, Err(Reason::NativeNotEnabled));
                assert!(access.roots.is_empty());
                assert_eq!(access.bridge_all, None);
            }
        }
        // The switch is for native agents only.
        let mut request = input(
            &AgentType::ClaudeCode,
            TrustLevel::Standard,
            SANDBOX,
            &projects,
        );
        request.native_enabled = false;
        assert_eq!(effective_access(&request).launchable, Ok(()));
    }

    #[test]
    fn http_models_use_workspace_tools_rooted_at_the_room() {
        let projects = [
            project("own", ProjectKind::Own, CheckoutState::Openable),
            project(
                "rd",
                ProjectKind::Opened(ScopeAccess::Read),
                CheckoutState::Openable,
            ),
            project(
                "cd",
                ProjectKind::Opened(ScopeAccess::Code),
                CheckoutState::LeftOut,
            ),
            project("no", ProjectKind::NotOpened, CheckoutState::Openable),
        ];
        for agent in &AGENTS[7..] {
            let access = effective_access(&input(agent, TrustLevel::Standard, DOCKER, &projects));
            assert_eq!(access.confinement, Confinement::WorkspaceTools);
            assert_eq!(mode_of(&access, "rd"), Some(RootMode::Read));
            assert_eq!(mode_of(&access, "cd"), Some(RootMode::Write));
            assert_eq!(mode_of(&access, "no"), None);
            let full = effective_access(&input(agent, TrustLevel::Full, DOCKER, &projects));
            assert_eq!(full.confinement, Confinement::WorkspaceTools);
            assert!(full.every_project);
            assert_eq!(mode_of(&full, "no"), Some(RootMode::Write));
            let mut off = input(agent, TrustLevel::Full, DOCKER, &projects);
            off.http_tools_enabled = false;
            let off = effective_access(&off);
            assert_eq!(off.confinement, Confinement::Restricted);
            assert!(off.reasons.contains(&Reason::HttpToolsOff));
            assert!(off.roots.is_empty());
        }
    }

    #[test]
    fn workers_and_audits_keep_their_own_policy_at_every_level() {
        let projects = everything();
        for (launch, confinement, reason) in [
            (
                LaunchKind::TaskWorker,
                Confinement::WorkerLane,
                Reason::TaskWorkerPolicy,
            ),
            (
                LaunchKind::Audit,
                Confinement::AuditForced,
                Reason::AuditPolicy,
            ),
        ] {
            for agent in &AGENTS {
                for level in LEVELS {
                    let mut request = input(agent, level, SANDBOX, &projects);
                    request.launch = launch;
                    let access = effective_access(&request);
                    if access.launchable == Err(Reason::NativeFullLevelRequired) {
                        continue; // KT-2451 — OpenCode below Full: never launched.
                    }
                    assert_eq!(access.confinement, confinement);
                    assert!(access.reasons.contains(&reason));
                    assert!(!access.every_project);
                    assert_eq!(access.bridge_all, None);
                    assert_eq!(access.credentials, CredentialReach::Sandboxed);
                    assert_eq!(access.roots.len(), 1);
                }
            }
        }
    }

    #[test]
    fn a_read_policy_edits_nothing_whatever_the_level() {
        let projects = everything();
        // KT-2103 — on every host: a container's Codex too is never unconfined then.
        for host in [SANDBOX, DOCKER, BARE] {
            for agent in &AGENTS {
                for level in LEVELS {
                    let mut request = input(agent, level, host, &projects);
                    request.read_policy = true;
                    let access = effective_access(&request);
                    assert!(access.reasons.contains(&Reason::ReadPolicy));
                    assert!(access.roots.iter().all(|root| !root.edits()), "{agent:?}");
                    assert!(!access.every_project);
                    assert_eq!(access.bridge_all, None);
                    assert_ne!(access.confinement, Confinement::None, "{agent:?}");
                    assert_ne!(access.credentials, CredentialReach::FullAccess, "{agent:?}");
                }
            }
        }
    }

    // KT-2103 — Accès complet writes every project: a read grant does not narrow it.
    #[test]
    fn full_access_writes_read_plan_and_unopened_projects() {
        let projects = everything();
        let mut checked = 0;
        for agent in &AGENTS {
            for host in [SANDBOX, DOCKER, BARE] {
                let access = effective_access(&input(agent, TrustLevel::Full, host, &projects));
                if !access.every_project {
                    continue;
                }
                checked += 1;
                for name in ["read", "plan"] {
                    let id = format!("{name}-{:?}", CheckoutState::Openable);
                    assert_eq!(mode_of(&access, &id), Some(RootMode::Write), "{agent:?}");
                }
                assert_eq!(
                    mode_of(&access, "closed"),
                    Some(RootMode::Write),
                    "{agent:?}"
                );
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn a_migrated_switch_decides_confinement_only() {
        let projects = everything();
        for agent in [AgentType::ClaudeCode, AgentType::Codex] {
            let mut request = input(&agent, TrustLevel::Full, SANDBOX, &projects);
            request.source = source(true, true);
            request.reach_level = TrustLevel::Standard;
            let access = effective_access(&request);
            assert_eq!(access.confinement, Confinement::None);
            assert!(access.reasons.contains(&Reason::MigratedSwitch));
            assert!(!access.every_project);
            assert_eq!(access.bridge_all, None);
            assert_eq!(mode_of(&access, "closed"), None);
        }
    }

    // Invariants over the whole matrix.

    #[test]
    fn standard_and_confiance_give_the_same_confinement_and_roots() {
        let projects = everything();
        for agent in &AGENTS {
            for host in [SANDBOX, DOCKER, BARE] {
                let standard =
                    effective_access(&input(agent, TrustLevel::Standard, host, &projects));
                let trusted = effective_access(&input(agent, TrustLevel::Trusted, host, &projects));
                assert_eq!(standard.confinement, trusted.confinement, "{agent:?}");
                assert_eq!(standard.roots, trusted.roots, "{agent:?}");
                assert_eq!(standard.reasons, trusted.reasons, "{agent:?}");
                assert_eq!(standard.credentials, trusted.credentials, "{agent:?}");
                assert_eq!(standard.every_project, trusted.every_project, "{agent:?}");
            }
        }
    }

    #[test]
    fn no_level_ever_yields_a_root_over_kronns_data() {
        let overlapping = [
            ProjectInput {
                project_id: Some("data".into()),
                kind: ProjectKind::Opened(ScopeAccess::Code),
                checkout: CheckoutState::Openable,
                overlaps_kronn_data: true,
            },
            ProjectInput {
                project_id: Some("own-data".into()),
                kind: ProjectKind::Own,
                checkout: CheckoutState::Openable,
                overlaps_kronn_data: true,
            },
            ProjectInput {
                project_id: Some("any".into()),
                kind: ProjectKind::NotOpened,
                checkout: CheckoutState::Openable,
                overlaps_kronn_data: true,
            },
        ];
        for agent in &AGENTS {
            for level in LEVELS {
                for host in [SANDBOX, DOCKER, BARE] {
                    let access = effective_access(&input(agent, level, host, &overlapping));
                    for root in &access.roots {
                        assert_eq!(root.mode, RootMode::Closed, "{agent:?} {level:?}");
                        assert_eq!(root.why, Some(Reason::OverlapsKronnData));
                    }
                }
            }
        }
    }

    #[test]
    fn an_agent_exception_never_sets_bridge_all_for_a_standard_room() {
        let projects = everything();
        for agent in &AGENTS {
            for host in [SANDBOX, DOCKER, BARE] {
                let mut request = input(agent, TrustLevel::Full, host, &projects);
                request.source = source(true, false);
                request.reach_level = TrustLevel::Standard;
                let access = effective_access(&request);
                assert_eq!(access.bridge_all, None, "{agent:?}");
                // And the reverse: a lowered agent in a Full room keeps the room's reach.
                let mut request = input(agent, TrustLevel::Standard, host, &projects);
                request.reach_level = TrustLevel::Full;
                let lowered = effective_access(&request);
                if lowered.launchable.is_ok() {
                    assert_eq!(lowered.bridge_all, Some(ScopeAccess::Plan));
                }
            }
        }
    }

    #[test]
    fn an_unlaunchable_agent_holds_no_root_and_no_reach() {
        let projects = everything();
        for agent in &AGENTS {
            for level in LEVELS {
                let mut request = input(agent, level, SANDBOX, &projects);
                request.native_enabled = false;
                let access = effective_access(&request);
                if access.launchable.is_err() {
                    assert!(access.roots.is_empty() && access.bridge_all.is_none());
                }
            }
        }
    }

    /// Seeded from slice A: where `edit_access` already decides, the pure
    /// function agrees. The native runtimes and the HTTP models
    /// are deliberately outside: this model lets them edit opened projects.
    #[test]
    fn it_agrees_with_edit_access_where_that_function_decides() {
        for agent in [AgentType::ClaudeCode, AgentType::Codex] {
            for level in LEVELS {
                let full = level == TrustLevel::Full;
                for (kind, access) in [
                    (ScopeAccess::Read, ScopeAccess::Read),
                    (ScopeAccess::Plan, ScopeAccess::Plan),
                    (ScopeAccess::Code, ScopeAccess::Code),
                ] {
                    for checkout in CHECKOUTS {
                        let projects = [project("p", ProjectKind::Opened(kind), checkout)];
                        for host in [SANDBOX, DOCKER] {
                            // Codex in a container runs unconfined, like the stored switch forces.
                            let unconfined =
                                full || (agent == AgentType::Codex && host.in_container);
                            if agent == AgentType::Codex && !unconfined {
                                continue;
                            }
                            if agent == AgentType::ClaudeCode && host.in_container && !full {
                                continue;
                            }
                            // RoomReach uses Code for this turn at Full. An unconfined
                            // container alone still passes the saved grant to edit_access.
                            let turn_access = if full { ScopeAccess::Code } else { access };
                            let decided = edit_access(&agent, unconfined, turn_access, checkout);
                            let out = effective_access(&input(&agent, level, host, &projects));
                            let edits = out.root(Some("p")).is_some_and(AccessRoot::edits);
                            assert_eq!(
                                edits,
                                decided.allowed(),
                                "{agent:?} {level:?} {access:?} {checkout:?} {host:?}"
                            );
                        }
                    }
                }
            }
        }
        // Codex carried by Kronn's profile agrees too, checkout by checkout.
        for access in [ScopeAccess::Read, ScopeAccess::Plan, ScopeAccess::Code] {
            for checkout in CHECKOUTS {
                let projects = [project("p", ProjectKind::Opened(access), checkout)];
                let decided = crate::models::discussion_scope::edit_access_with(
                    &AgentType::Codex,
                    false,
                    true,
                    access,
                    checkout,
                );
                let out = effective_access(&input(
                    &AgentType::Codex,
                    TrustLevel::Standard,
                    SANDBOX,
                    &projects,
                ));
                assert_eq!(out.confinement, Confinement::KronnCodexProfile);
                assert_eq!(
                    out.root(Some("p")).is_some_and(AccessRoot::edits),
                    decided.allowed(),
                    "Codex {access:?} {checkout:?}"
                );
            }
        }
        // The confined Claude Code cases (a sandbox host) agree too.
        for access in [ScopeAccess::Read, ScopeAccess::Plan, ScopeAccess::Code] {
            for checkout in CHECKOUTS {
                let projects = [project("p", ProjectKind::Opened(access), checkout)];
                let decided = edit_access(&AgentType::ClaudeCode, false, access, checkout);
                let out = effective_access(&input(
                    &AgentType::ClaudeCode,
                    TrustLevel::Standard,
                    SANDBOX,
                    &projects,
                ));
                assert_eq!(
                    out.root(Some("p")).is_some_and(AccessRoot::edits),
                    decided.allowed(),
                    "{access:?} {checkout:?}"
                );
                assert_eq!(
                    decided == EditAccess::Opened,
                    out.root(Some("p"))
                        .is_some_and(|r| r.mode == RootMode::Write)
                );
            }
        }
    }

    #[test]
    fn reason_codes_are_stable_strings() {
        assert_eq!(Reason::LevelFull.code(), "level_full");
        assert_eq!(
            serde_json::to_value(Reason::CodexSandboxUnavailableInContainer).unwrap(),
            serde_json::json!(Reason::CodexSandboxUnavailableInContainer.code())
        );
        assert_eq!(
            serde_json::to_value(Reason::OverlapsKronnData).unwrap(),
            serde_json::json!("overlaps_kronn_data")
        );
    }
}
