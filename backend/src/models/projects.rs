// Projects & Repositories + AI Audit pipeline + Drift detection.
//
// Three closely-related domains kept together:
//   - Project / DetectedRepo / TokenOverride / AiConfigStatus
//   - Audit progress, request/response, info (files + TODOs + tech debt)
//   - Drift detection (which sections of `docs/` went stale since the
//     last audit, and the partial-audit request that re-fills them)

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AgentType;

// ─── Projects & Repositories ──────────────────────────────────────────────

/// Project defaults for worktree preparation hooks. Workflow hooks override them
/// field by field; omitted fields inherit the project value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectWorkspace {
    #[serde(default)]
    pub hooks: crate::models::WorkspaceHooks,
    /// KT-1742 — this project's lane warm-up settings; a field left unset
    /// inherits the global `[workers.lane_warm]` entry.
    #[serde(default)]
    pub lane_warm: crate::models::LaneWarmConfig,
    /// KT-1748 — absolute directories whose worktrees Kronn manages for this
    /// project, added to the global Settings > Workers list and the built-in roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_worktree_roots: Vec<String>,
    /// KT-1750 — who Kronn's commits are attributed to and whether they are
    /// signed off, when the owner decided it rather than leaving it detected.
    #[serde(default, skip_serializing_if = "ProjectCommitSettings::is_default")]
    pub commit: ProjectCommitSettings,
    /// Which git hooks Kronn's own commits and merges for a worker run
    /// (KT-1745). Only a human sets it; absent means [`WorkerCommitHooks::Off`].
    #[serde(default, skip_serializing_if = "WorkerCommitHooks::is_default")]
    pub worker_commit_hooks: WorkerCommitHooks,
    /// Whether the agents launched for this project read the machine's personal
    /// configuration (`~/.claude`, `~/.codex`). Unset: follows Settings >
    /// Workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agents_read_user_config: Option<bool>,
}

impl ProjectWorkspace {
    /// Nothing to store: no hook, no hook policy, no managed root, no lane
    /// warm-up setting and no commit setting.
    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
            && self.worker_commit_hooks.is_default()
            && self.managed_worktree_roots.is_empty()
            && self.lane_warm.is_empty()
            && self.commit.is_default()
            && self.agents_read_user_config.is_none()
    }
}

/// Whether the commits Kronn makes for a project carry a `Signed-off-by`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SignoffSetting {
    /// Detected: the briefing, a DCO file or hook, the recent history.
    #[default]
    Auto,
    Always,
    Never,
}

/// KT-1750 — the commit identity and sign-off of a project, set in its card.
/// The identity is both fields or none: a name without an address (or the
/// reverse) is refused when saved. Nothing set means "use what the repository
/// itself says".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectCommitSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default)]
    pub signoff: SignoffSetting,
}

impl ProjectCommitSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The explicit identity, when both halves are set.
    pub fn identity(&self) -> Option<(&str, &str)> {
        let name = self.name.as_deref()?.trim();
        let email = self.email.as_deref()?.trim();
        (!name.is_empty() && !email.is_empty()).then_some((name, email))
    }

    /// Trim the fields and drop an empty one; what a form must never persist is
    /// the `Err`.
    pub fn normalized(mut self) -> Result<Self, CommitIdentityProblem> {
        let clean = |value: Option<String>| {
            value
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        self.name = clean(self.name);
        self.email = clean(self.email);
        match (&self.name, &self.email) {
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) => {
                return Err(CommitIdentityProblem::Incomplete);
            }
            (Some(name), Some(email)) => {
                if name.len() > 200 || name.chars().any(|c| c.is_control() || c == '<' || c == '>')
                {
                    return Err(CommitIdentityProblem::NameInvalid);
                }
                let (local, domain) = email.split_once('@').unwrap_or_default();
                if email.len() > 254
                    || local.is_empty()
                    || !domain.contains('.')
                    || email
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>')
                {
                    return Err(CommitIdentityProblem::EmailInvalid);
                }
            }
        }
        Ok(self)
    }
}

/// Why a commit identity is refused (KT-2335): the code the interface words,
/// and the English sentence agents and logs read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitIdentityProblem {
    Incomplete,
    NameInvalid,
    EmailInvalid,
}

impl CommitIdentityProblem {
    pub fn code(self) -> super::ApiErrorCode {
        match self {
            Self::Incomplete => super::ApiErrorCode::CommitIdentityIncomplete,
            Self::NameInvalid => super::ApiErrorCode::CommitNameInvalid,
            Self::EmailInvalid => super::ApiErrorCode::CommitEmailInvalid,
        }
    }
}

impl std::fmt::Display for CommitIdentityProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Incomplete => "the commit name and e-mail go together: set both or neither",
            Self::NameInvalid => {
                "the commit name cannot contain `<`, `>` or control characters and is limited \
                 to 200 characters"
            }
            Self::EmailInvalid => "the commit e-mail is not a valid address",
        })
    }
}

/// Which of the repository's git hooks Kronn runs when it commits or merges for
/// a worker (KT-1745). Kronn makes those commits itself, outside the worker's OS
/// sandbox and with the host user's rights, so a hook that lives in the worker's
/// writable worktree (husky's relative `core.hooksPath`) is worker-written code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkerCommitHooks {
    /// No hook runs. The DCO sign-off is added by Kronn itself.
    #[default]
    Off,
    /// The repository's gating hook (`pre-commit`, `pre-merge-commit`) runs
    /// inside the lane's OS sandbox, never as the host user. Refused when the
    /// host has no sandbox. A stored `main_checkout` (the unconfined mode this
    /// setting briefly had, which ran worker-reachable binaries as the host)
    /// reads as this value: a configured hook runs confined or not at all.
    #[serde(alias = "main_checkout")]
    Sandboxed,
}

impl WorkerCommitHooks {
    pub fn is_default(&self) -> bool {
        *self == Self::Off
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Sandboxed => "sandboxed",
        }
    }
}

/// Where Kronn writes a project's agent files (KT-971).
/// How far a project's integration validations reach beyond the lane sandbox
/// (KT-1433). Only a human sets it: the Docker socket is the host's root, and
/// `Full` runs the worker's tree with the backend's own rights.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ValidationsAccess {
    #[default]
    Sandbox,
    Docker,
    Full,
}

impl ValidationsAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Docker => "docker",
            Self::Full => "full",
        }
    }

    /// An unknown stored value reads as the sandbox: never wider than asked.
    pub fn parse(value: &str) -> Self {
        match value {
            "docker" => Self::Docker,
            "full" => Self::Full,
            _ => Self::Sandbox,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AgentFilesPolicy {
    /// In the repository: every CLI reads its MCP config there.
    #[default]
    Repo,
    /// In Kronn's data directory: the repository is left untouched, and only
    /// Claude Code, which takes its MCP config by path, keeps its MCP servers.
    Outside,
}

impl AgentFilesPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Outside => "outside",
        }
    }

    pub fn parse(value: &str) -> Self {
        if value == "outside" {
            Self::Outside
        } else {
            Self::Repo
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub repo_url: Option<String>,
    pub token_override: Option<TokenOverride>,
    pub ai_config: AiConfigStatus,
    #[serde(default)]
    pub audit_status: AiAuditStatus,
    #[serde(default)]
    pub ai_todo_count: u32,
    /// Total tech-debt entries detected in the project's docs tree:
    /// one count per file under `docs/tech-debt/` plus one count per
    /// table row in `docs/inconsistencies-tech-debt.md`. Computed by
    /// `td_index::count_tech_debt` and surfaced as a badge on the
    /// project card so users see at a glance how many TD items remain
    /// to address. Not persisted in DB.
    #[serde(default)]
    pub tech_debt_count: u32,
    /// True when the project still uses the legacy `ai/index.md` layout
    /// and no migrated `docs/AGENTS.md` exists. Computed by
    /// `enrich_audit_status` — drives the migration banner on
    /// `ProjectCard`. Not persisted in DB.
    #[serde(default)]
    pub needs_docs_migration: bool,
    /// True when the project directory resolves on disk. Computed by
    /// `enrich_audit_status` (the list/get API layer), NOT persisted. The DB
    /// row mapper defaults it to `true` so a non-enriched read (e.g. the export
    /// payload) never falsely flags a project. Drives the "chemin introuvable —
    /// remap" banner + per-card badge after a cross-OS import (WSL ⇄ macOS),
    /// where absolute paths don't translate.
    #[serde(default = "default_true")]
    pub path_exists: bool,
    /// Effective write boundary for project-local files. Computed from the
    /// configured rw repository mounts (or native filesystem permissions),
    /// never persisted. A project may be discoverable through the read-only
    /// home mount while still being impossible to synchronize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub write_access: Option<ProjectWriteAccess>,
    /// Last backend project-MCP synchronization receipt. Persisted so a page
    /// refresh cannot turn a failed/silent sync back into an unknown state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_sync_report: Option<ProjectMcpSyncReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub briefing_notes: Option<String>,
    /// 0.8.3 — Companion repos that an agent on this project should
    /// know about. A typical setup: a frontend project pointing at
    /// the backend API repo, the IaC repo, and the shared design
    /// system repo. The audit pipeline + every discussion / QP /
    /// workflow running on this project picks up this list in its
    /// system prompt prelude. Stored as in-row JSON (small data,
    /// projects rarely have more than 5 links).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_repos: Vec<LinkedRepo>,
    /// Worktree preparation defaults inherited by this project's isolated workflows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ProjectWorkspace>,
    /// Favourite: listed first on the Projects page (KT-1896), like
    /// `Discussion::pinned`.
    #[serde(default)]
    pub pinned: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `PATCH /api/projects/{id}` — the fields a list changes in place. Omitted
/// fields are left as they are.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateProjectRequest {
    #[serde(default)]
    #[ts(optional)]
    pub pinned: Option<bool>,
}

/// Read-only projection of the skills, automations and artifacts attached to a
/// project and their alignment with the repository's `kronn/` directory.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRepositoryResources {
    pub kronn_exists: bool,
    /// Native skill folders found in the repository, `kronn/skills` included.
    #[serde(default)]
    pub skill_roots: Vec<ProjectSkillRoot>,
    pub skills_present: Vec<ProjectRepositorySkill>,
    pub skills_available: Vec<ProjectRepositorySkill>,
    pub resources: Vec<ProjectRepositoryResource>,
    /// Whether a publish can write into this repository right now, and why
    /// not otherwise (e.g. a `kronn` file occupying the directory slot).
    #[serde(default = "default_true")]
    pub can_write_repository: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_write_repository_reason: Option<RepositoryWriteBlocker>,
    /// Repository-relative paths Kronn wrote (per `kronn.lock`) that `git
    /// status` reports as modified or untracked — the banner's "N files
    /// changed, not committed" count.
    #[serde(default)]
    pub uncommitted_managed_paths: Vec<String>,
    /// KT-2202 — export bundles committed anywhere in the repository.
    #[serde(default)]
    pub bundles: Vec<RepositoryBundle>,
}

/// KT-2202 — an export bundle the repository tracks, in a folder named like it
/// (`artifacts/reviews/reviews.kronn-artifact.json`), and the copy an import of
/// it made in this Kronn.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryBundle {
    /// Repository-relative path of the bundle file.
    pub path: String,
    /// `artifact` or `workflow`.
    pub kind: ProjectRepositoryResourceKind,
    pub slug: String,
    /// The name the bundle declares, its slug when it cannot be read.
    pub name: String,
    /// `repository_only` until imported, then which side moved since the
    /// import: `up_to_date`, `repository_newer`, `kronn_newer` or `conflict`.
    pub status: ProjectRepositoryResourceStatus,
    pub repository_fingerprint: String,
    /// The Artifact or workflow its import made, while it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub imported_at: Option<DateTime<Utc>>,
}

/// KT-2202 — the bundle an import reads from the project's repository, so the
/// import remembers where its copy came from.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryBundleOrigin {
    pub project_id: String,
    pub path: String,
}

/// `GET /api/projects/{id}/repository-bundles/content?path=` — a bundle's text,
/// for the import dialog.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryBundleContent {
    pub path: String,
    pub content: String,
}

/// Why Kronn cannot write into a repository right now — a code the UI
/// translates, never a raw error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RepositoryWriteBlocker {
    /// A `kronn` file (e.g. a launcher script) occupies the slot of the
    /// `kronn/` directory.
    KronnPathIsFile,
    /// The repository root is read-only.
    RepositoryReadOnly,
    /// The repository root cannot be inspected (moved, unmounted…).
    RepositoryUnreadable,
    /// In Docker, the repository sits outside the read-write mounts: Kronn
    /// reads it through the read-only view of the host home.
    RepositoryOutsideMounts,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectSkillRoot {
    pub path: String,
    pub skill_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRepositorySkill {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub provenance: ProjectRepositorySkillProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_builtin: Option<bool>,
    /// Always defined: a skill only in Kronn's catalog (suggested or not) is
    /// `kronn_only`, one found only in a repository folder is `repository_only`
    /// (`native_skill` when Kronn has no counterpart at all).
    pub status: ProjectRepositoryResourceStatus,
    /// In the project's default skills: what a `default-skills` update resends.
    #[serde(default)]
    pub attached: bool,
    /// A custom skill scoped to this project: listed here without being a
    /// default of its discussions, and offered to no other project.
    #[serde(default)]
    pub project_owned: bool,
    /// Proposed for this repository from its detected stack, not attached to
    /// it: never an item to process, only a suggestion to attach.
    #[serde(default)]
    pub suggested: bool,
    /// What triggered the suggestion, as the detected file name (`Dockerfile`,
    /// `Cargo.toml`…) — the UI words it in the reader's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub suggested_reason: Option<String>,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default)]
    pub approved: bool,
    pub repository_paths: Vec<String>,
    /// True when this slug is present under more than one native skill root
    /// (`.claude/skills`, `.agents/skills`…) and those copies are not
    /// byte-identical — the UI must not silently pick one.
    #[serde(default)]
    pub repository_paths_diverge: bool,
    pub publication_path: String,
    /// Every path publishing this skill would write, `docs/AGENTS.md`
    /// included when its Kronn line is still missing.
    #[serde(default)]
    pub write_preview: Vec<String>,
    /// True once "Use in Kronn" attached this native skill by path reference
    /// (read-only, tracked at the source, no `kronn.lock` entry).
    #[serde(default)]
    pub referenced: bool,
    #[serde(default)]
    pub required_secrets: Vec<RequiredSecretStatus>,
    pub adr_level: ResourceAdrLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_updated_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kronn_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aligned_at: Option<DateTime<Utc>>,
    /// First 8 characters of the content hash of each side, so two versions
    /// can be told apart at a glance. Absent when that side has no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kronn_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectRepositorySkillProvenance {
    Repository,
    Kronn,
    Both,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRepositoryResource {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub kind: ProjectRepositoryResourceKind,
    pub level: ProjectRepositoryResourceLevel,
    pub adr_level: ResourceAdrLevel,
    pub status: ProjectRepositoryResourceStatus,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default)]
    pub approved: bool,
    pub repository_paths: Vec<String>,
    /// Every path publishing this resource would write, including the
    /// shared scaffold (`kronn/INDEX.md`, `kronn/kronn.toml`, the router
    /// skill) and `docs/AGENTS.md` when its Kronn line is still missing.
    /// Empty for a repository-only resource: there is nothing to publish.
    #[serde(default)]
    pub write_preview: Vec<String>,
    #[serde(default)]
    pub required_secrets: Vec<RequiredSecretStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_updated_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kronn_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aligned_at: Option<DateTime<Utc>>,
    /// First 8 characters of the content hash of each side, so two versions
    /// can be told apart at a glance. Absent when that side has no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kronn_fingerprint: Option<String>,
    /// What this resource references (a workflow's Quick Prompts, Quick APIs,
    /// Quick Execs, sub-workflows and Artifacts; an Artifact's action blocks),
    /// in stable identities. A reference to something the project does not
    /// hold is listed too, flagged `missing`.
    #[serde(default)]
    pub uses: Vec<RepositoryResourceLink>,
    /// The resources of this project that reference this one.
    #[serde(default)]
    pub used_by: Vec<RepositoryResourceLink>,
    /// Custom catalog skills this workflow names that a publish does not
    /// carry: a teammate's Kronn will not know them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<RepositoryResourceSkill>>")]
    pub skills_not_carried: Vec<RepositoryResourceSkill>,
    /// Skill ids the repository copy of this workflow names that this Kronn
    /// cannot resolve: an import keeps them and loads nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub skills_unresolved: Vec<String>,
}

/// A catalog skill a repository workflow depends on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceSkill {
    pub id: String,
    pub name: String,
}

/// One edge of the reference graph between a project's resources, seen from
/// either end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceLink {
    pub kind: ProjectRepositoryResourceKind,
    /// The linked resource's listing `id`; the id the reference points at when
    /// the target is `missing`.
    pub id: String,
    /// The linked resource's stable `(kind, slug)` identity. Absent when
    /// `missing`: nothing known to derive it from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slug: Option<String>,
    /// Display name; the referenced id when `missing`.
    pub name: String,
    /// Nothing the project holds answers to this reference: no resource of
    /// this project in Kronn, none in its repository. It may still exist
    /// elsewhere (another project, the global scope), where a publish or an
    /// import would not carry it.
    #[serde(default)]
    pub missing: bool,
}

/// A secret name a resource requires (`secret://NAME` in its file, listed in
/// `kronn/kronn.toml`), with whether Kronn's encrypted store holds it: the
/// name is a stored env key of a config this project can use. Names only —
/// no value is ever read.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RequiredSecretStatus {
    pub name: String,
    pub configured: bool,
}

/// What the repository and Kronn hold for one resource, and what differs,
/// computed when someone opens its sheet rather than on every listing: the
/// listing only says *that* the two sides differ (its `status`), never *how*,
/// and carries no content. The Kronn side is the masked rendering a publish
/// would write, so it holds no secret value; the repository side is the file as
/// it stands.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceComparison {
    /// Every file of the resource with its text on each side that holds it —
    /// the content itself, whether or not the two sides agree. Empty when
    /// neither side has a file.
    #[serde(default)]
    pub files: Vec<RepositoryResourceFileContent>,
    /// Real unified diff of the resource's main file (the rendered HTML for
    /// an artifact). Present only for `repository_newer`, `kronn_newer` and
    /// `conflict`; `file_diffs` carries every file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diff: Option<String>,
    /// One unified diff per differing file — an artifact's `artifact.yaml`
    /// and `index.html` each get their own entry.
    #[serde(default)]
    pub file_diffs: Vec<RepositoryResourceFileDiff>,
    /// Field-by-field diff of the resource definition (trigger, commands,
    /// agents, models…). Populated for workflow, Quick API and Quick Exec,
    /// for the same three states as `diff`.
    #[serde(default)]
    pub field_diff: Vec<RepositoryResourceFieldDiff>,
}

/// One file of a resource as each side holds it. A side without the file has
/// no text (`None`), which is how the sheet knows a mode has nothing to show.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceFileContent {
    pub path: String,
    /// The file as it stands in the repository; absent when it is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<String>,
    /// The masked rendering Kronn would write; absent when Kronn has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kronn: Option<String>,
    /// A side was cut at the size bound. The diff always covers the whole file.
    #[serde(default)]
    pub truncated: bool,
}

/// The unified diff (repository side against Kronn side) of one file a
/// resource is written to.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceFileDiff {
    pub path: String,
    pub diff: String,
}

/// One differing field between the repository and Kronn definitions of a
/// resource, addressed by a dotted path into the resource JSON (e.g.
/// `steps.0.agent`). Either side may be absent when the field only exists on
/// one of them.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryResourceFieldDiff {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "any")]
    pub repository: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "any")]
    pub kronn: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct PublishProjectRepositoryResourceRequest {
    pub kind: ProjectRepositoryResourceKind,
    pub id: String,
    /// Required when the repository side also moved since the baseline.
    #[serde(default)]
    pub overwrite_repository_changes: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ImportProjectRepositoryResourceRequest {
    pub kind: ProjectRepositoryResourceKind,
    pub slug: String,
    /// Replace the Kronn copy even when it holds edits the repository does
    /// not have. Without it such an import is refused.
    #[serde(default)]
    pub overwrite_kronn_changes: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ApproveProjectRepositoryResourceRequest {
    pub kind: ProjectRepositoryResourceKind,
    pub id: String,
}

/// A native `SKILL.md` found outside `kronn/` (`.claude/skills`,
/// `.agents/skills`…), addressed by its repository-relative path.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct RepositoryNativeSkillRequest {
    pub relative_path: String,
    /// "Copy into Kronn" only: replace an existing Kronn copy that differs
    /// from the repository file. Without it, that copy is never overwritten.
    #[serde(default)]
    pub overwrite_kronn_changes: bool,
}

/// A skill a project uses that its `default_skill_ids` do not tell: a native
/// `SKILL.md` "Use in Kronn" pointed at (KT-897), or a skill `kronn.lock` lists
/// because Kronn published it into the repository. The Automation page reads
/// these for every project at once; the route also lists an attached skill the
/// repository holds a file for, so each Kronn skill carries its sync state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsedSkill {
    pub project_id: String,
    /// The catalog skill this is, when the catalog knows its slug (a skill
    /// Kronn published from its catalog). `None`: only the repository holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill_id: Option<String>,
    pub slug: String,
    pub name: String,
    /// The native skill folder holding it (`.agents/skills`).
    pub root: String,
    /// Repository-relative path of its `SKILL.md`.
    pub relative_path: String,
    /// "Use in Kronn" pointed at it: read from the source on every use.
    pub referenced: bool,
    /// `kronn.lock` lists it: Kronn wrote it into the repository.
    pub published: bool,
    /// A Kronn skill's sync state with this repository, as the project card
    /// shows it. `None` for a skill only the repository holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sync_status: Option<ProjectRepositoryResourceStatus>,
}

/// The `SKILL.md` of a used skill, as the repository holds it now: masked the
/// way every repository text is, and cut when it is larger than a sheet can
/// carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectSkillFile {
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
}

/// What "Migrate everything to `.agents/skills`" would do, computed without
/// touching the repository: one line per skill folder that moves (source →
/// target) and one per slug whose copies differ and need the user's choice.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationPlan {
    /// Always `.agents/skills`.
    pub target_root: String,
    pub moves: Vec<SkillMigrationMove>,
    /// Same slug, different contents: nothing is written for these until a
    /// version is chosen, and nothing is overwritten unless it is chosen.
    pub conflicts: Vec<SkillMigrationConflict>,
    /// Skill folders that cannot be moved safely (a symbolic link, an
    /// unreadable file…), left exactly where they are.
    pub blocked: Vec<SkillMigrationBlocked>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationMove {
    pub slug: String,
    /// The skill folder as it is now, e.g. `.claude/skills/review`.
    pub source: String,
    /// Where it goes, e.g. `.agents/skills/review`.
    pub target: String,
    pub action: SkillMigrationAction,
    /// The skill was written by Kronn in its former format and is rewritten
    /// as a standard Agent Skill on the way.
    pub converted: bool,
    /// Kronn tracks this skill in `kronn.lock`: the lock and the alignment
    /// follow it to the new location.
    pub kronn_managed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillMigrationAction {
    /// The folder moves to the target.
    Move,
    /// The target already holds the same content: the folder is only removed,
    /// nothing is lost.
    Duplicate,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationConflict {
    pub slug: String,
    pub target: String,
    /// The distinct contents found for this slug, each with the folders that
    /// hold it.
    pub versions: Vec<SkillMigrationVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationVersion {
    /// First 8 characters of the content hash.
    pub fingerprint: String,
    /// The skill folders holding this content, the target included.
    pub paths: Vec<String>,
    /// The target already holds this version: choosing it changes nothing
    /// there.
    pub at_target: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationBlocked {
    pub path: String,
    pub reason: SkillMigrationBlockReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillMigrationBlockReason {
    /// The folder, or something in it, is a symbolic link.
    Symlink,
    /// A file could not be read, or is not a regular file.
    Unreadable,
    /// `.agents/skills/kronn` is Kronn's own router skill.
    ReservedSlug,
    /// The target folder exists but holds no `SKILL.md`.
    TargetOccupied,
    /// Too many files or too much data to move as one skill.
    TooLarge,
}

/// The choices the user made in the recap.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationRequest {
    /// One per conflict the user resolved. A conflict without one is skipped:
    /// Kronn never picks a version.
    #[serde(default)]
    pub resolutions: Vec<SkillMigrationResolution>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationResolution {
    pub slug: String,
    /// One of the folders listed in the conflict's versions: its content is
    /// the one written to the target.
    pub keep: String,
}

/// What a migration did. Nothing is committed: the files sit in the working
/// tree, and the uncommitted-changes banner counts them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillMigrationResult {
    pub moved: Vec<SkillMigrationMove>,
    /// Slugs whose conflict had no choice: untouched.
    pub unresolved: Vec<String>,
    /// Folders left where they were because their content is not what the
    /// target now holds.
    pub kept: Vec<String>,
    pub blocked: Vec<SkillMigrationBlocked>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ProjectRepositoryResourceMutation {
    pub kind: ProjectRepositoryResourceKind,
    pub id: String,
    pub slug: String,
    pub status: ProjectRepositoryResourceStatus,
    pub approved: bool,
    /// Custom skills a publish left out of the repository.
    #[serde(default)]
    pub skills_not_carried: Vec<RepositoryResourceSkill>,
    /// Skill ids an import could not resolve on this Kronn.
    #[serde(default)]
    pub skills_unresolved: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectRepositoryResourceKind {
    Skill,
    Workflow,
    QuickPrompt,
    QuickApi,
    QuickExec,
    Artifact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectRepositoryResourceLevel {
    UsableWithoutKronn,
    KronnRequired,
}

/// ADR-005 portability tier. Deliberately serialized as the literal `N0` /
/// `N1` / `N2` used throughout the ADR and `kronn/INDEX.md`, not
/// `snake_case`, so the API value matches the vocabulary humans read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ResourceAdrLevel {
    N0,
    N1,
    N2,
}

/// Synchronization state between the repository and Kronn's database for one
/// resource, following the same vocabulary for every kind (skills included).
/// Exactly one is true at a time so the UI shows exactly one primary action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectRepositoryResourceStatus {
    /// Exists in the repository only — nothing to import from yet, or the
    /// database row that produced it was deleted.
    RepositoryOnly,
    /// Exists in Kronn only — never published to the repository.
    KronnOnly,
    UpToDate,
    /// The repository side moved since the last alignment; Kronn did not.
    RepositoryNewer,
    /// Kronn's copy moved since the last alignment; the repository did not.
    KronnNewer,
    /// Both sides moved since the last alignment: two versions, human choice.
    Conflict,
    /// Imported but not yet approved for its current content hash — the one
    /// action available is approval, regardless of the underlying sync state.
    ApprovalRequired,
    /// A native skill found outside `kronn/`, with no `kronn.lock` entry:
    /// "Use in Kronn" (reference) and "Copy into Kronn" (managed copy) apply.
    NativeSkill,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectWriteAccess {
    #[serde(default)]
    pub status: ProjectWriteAccessStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable_roots: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ProjectWriteAccessStatus {
    Writable,
    ReadOnly,
    Missing,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectMcpSyncReport {
    pub status: ProjectMcpSyncStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub synced_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ProjectMcpSyncStatus {
    Written,
    Unchanged,
    ReadOnly,
    MissingSecrets,
    /// Two plugins share a name: that name was left out, the rest written.
    NameClash,
    Failed,
}

/// A companion repository linked to a project. The `location` is
/// either a filesystem path (preferred — gives the agent direct
/// read access) or a URL (GitHub/GitLab — the agent still gets it
/// in context as a pointer to fetch on demand). The `kind` is just
/// a UI hint for the icon + grouping; it doesn't change runtime
/// behavior.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct LinkedRepo {
    pub id: String,
    pub name: String,
    /// Bucket for UI grouping + icon: `"api"` | `"iac"` | `"design"`
    /// | `"shared-lib"` | `"docs"` | `"other"`. Stored as String for
    /// forward-compat (new kinds don't break rows already in DB).
    pub kind: String,
    /// Filesystem path (`/home/user/repos/my-api`) OR URL
    /// (`https://github.com/org/my-api`). The agent decides what to
    /// do with it based on the format.
    pub location: String,
    /// One-line explanation of why this repo is linked. Shown to
    /// agents in the prompt prelude so they know when to consult
    /// each link (e.g. "GraphQL schema lives here" vs "frontend
    /// design tokens").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl LinkedRepo {
    /// The trimmed filesystem location, or `None` for a remote URL entry.
    pub fn local_location(&self) -> Option<&str> {
        let location = self.location.trim();
        (!location.is_empty()
            && !location.starts_with("http://")
            && !location.starts_with("https://")
            && !location.starts_with("git@"))
        .then_some(location)
    }
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TokenOverride {
    pub provider: String,
    pub token: String,
}

crate::debug_without_secrets!(TokenOverride { provider; masked: token });

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AiConfigStatus {
    pub detected: bool,
    pub configs: Vec<AiConfigType>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum AiConfigType {
    ClaudeMd,    // CLAUDE.md
    ClauseDir,   // .claude/
    AiDir,       // .ai/
    CursorRules, // .cursorrules
    ContinueDev, // .continue/
    McpJson,     // .mcp.json
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DetectedRepo {
    pub path: String,
    pub name: String,
    pub remote_url: Option<String>,
    pub branch: String,
    pub ai_configs: Vec<AiConfigType>,
    pub has_project: bool,
    pub hidden: bool,
}

/// Structured Docker Compose state for one configured project service.
///
/// A configured service with no container yet is still returned with
/// `state = "not_created"`, so the project tab does not confuse "stopped"
/// with "missing from the list".
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ProjectDockerHostStatus {
    Configured,
    Missing,
    NonLocal,
    Unknown,
}

/// Browser endpoint inferred from the resolved Compose configuration.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub struct ProjectDockerEndpoint {
    pub url: String,
    pub host: String,
    pub host_status: ProjectDockerHostStatus,
    /// KT-585 — the container port this URL reaches. The compose file may name
    /// the published one through a variable (`${HTTPS_PORT:-443}:443`), so the
    /// configured value is a default, not a fact; the running container's own
    /// publisher is matched against this to rewrite the URL.
    pub target_port: Option<u16>,
    /// False while nothing is listening on it. Opening the link then reaches
    /// whatever else holds the port — on shared infrastructure, another
    /// project answering with a plausible error.
    pub live: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub struct ProjectDockerService {
    pub service: String,
    pub container_name: Option<String>,
    pub image: Option<String>,
    pub state: String,
    pub status: Option<String>,
    pub health: Option<String>,
    pub ports: Vec<String>,
    pub endpoints: Vec<ProjectDockerEndpoint>,
    pub running: bool,
}

/// Snapshot returned by the project-scoped Docker Compose status endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectDockerStatus {
    pub compose_present: bool,
    pub compose_file: Option<String>,
    pub docker_available: bool,
    pub daemon_available: bool,
    pub services: Vec<ProjectDockerService>,
    pub checked_at: DateTime<Utc>,
    pub error: Option<String>,
}

/// Bounded Docker Compose logs returned for one project service.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectDockerLogs {
    pub service: String,
    pub output: String,
    pub fetched_at: DateTime<Utc>,
}

/// Fleet-wide Compose activity used by project list indicators and filters.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectDockerRunningSummary {
    pub project_ids: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProjectDockerAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectDockerActionRequest {
    pub action: ProjectDockerAction,
    pub service: Option<String>,
}

// ─── AI Audit ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum AiAuditStatus {
    #[default]
    NoTemplate,
    TemplateInstalled,
    Bootstrapped,
    Audited,
    Validated,
}

/// Live progress of a running audit, exposed via `GET /api/projects/:id/audit-status`.
///
/// Produced by the SSE streams (`full_audit`, `partial_audit`)
/// which write into `AppState.audit_tracker.progress` as they advance. The UI
/// polls this endpoint to "resume" the progress bar when the user navigates
/// away and comes back — no need to restart the audit since the server-side
/// process keeps running.
///
/// The struct is deliberately thin: it carries what's needed to paint a
/// progress bar, not the full audit content (that still flows through SSE
/// when the user is actively connected).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditProgress {
    pub project_id: String,
    /// `"installing"` during template install, `"auditing"` during the dynamic chain
    /// loop, `"validating"` during phase 3 (validation discussion creation),
    /// `"done"` briefly before the tracker clears the entry.
    pub phase: String,
    pub step_index: u32,
    pub total_steps: u32,
    /// `ai/` file currently being produced (e.g. `"repo-map.md"`), or
    /// `"Final review"` for the last step, or `None` between steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_file: Option<String>,
    pub started_at: DateTime<Utc>,
    /// `"full"` for the chained audit, `"partial"` for drift-triggered
    /// sub-audits, `"full_audit"` for the end-to-end variant. Kept as a
    /// string so future audit kinds don't force a schema migration.
    pub kind: String,
    /// 0.8.3 — live chips state surfaced via the poll endpoint, NOT
    /// just via SSE. Solves the case where the SSE stream stalls or
    /// buffers (nginx, agent freeze, page re-mount): the frontend
    /// polls `/api/audit-status` every few seconds and re-seeds the
    /// chips from these fields. Optional so the JSON shape stays
    /// backwards-compatible with old clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens_so_far: Option<u64>,
    /// The current tool call's category (`ActivityCategory::as_str`), never
    /// the tool's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    /// 0.8.4 (#319 / B3) — running count of `tool_call` events the
    /// agent has fired DURING the current step. Reset on every
    /// `step_start`. Surfaced as a chip after the tool name (e.g.
    /// `🔧 Write (14)`) so the user has a "still alive" signal even
    /// when the token chip is frozen (heavy step writing many TD
    /// files without intermediate `Usage` blocks — the symptom that
    /// confused the user during the 8-min Step 8 of the Full audit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool_call_count: Option<u32>,
    /// Who is auditing (KT-994): the card freezes its agent panel on this
    /// choice while the audit runs, whichever client launched it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent: Option<AgentType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tier: Option<crate::models::ModelTier>,
    /// The named external connection, for an HTTP agent that uses one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// The running step's latest actions, for users who think a long step is
    /// stuck. In memory only, already sanitized and bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recent_activity: Option<AuditRecentActivity>,
    /// The running step's headline parts, beside `step_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step_breakdown: Option<AuditTokenBreakdown>,
}

/// The running step's latest tool calls, newest first, by category only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditRecentActivity {
    pub entries: Vec<AuditActivityEntry>,
}

/// One tool call: its category and when it started, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditActivityEntry {
    pub category: crate::models::ActivityCategory,
    pub at: DateTime<Utc>,
}

/// One row in the `audit_runs` table — one record per audit invocation.
///
/// Inserted at audit start with `status = Running` and zeroed counts;
/// updated to a terminal status with populated counts when the pipeline
/// finishes. The frontend health badge reads the latest N rows for a
/// project to render the sparkline + delta chip.
///
/// 0.8.2 — see migration 050 for schema. The `kind` field is forward-
/// compatible: we ship with `Full` only and extend to `Security`,
/// `Docker`, etc. in S2 without touching this struct.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditRun {
    pub id: String,
    pub project_id: String,
    /// `Full` | `Drift` | `Security` | `Docker` | `Performance` |
    /// `Accessibility` | `Database` | `ApiDesign` | `Custom`.
    /// Kept as String for forward-compat (new variants don't break
    /// rows already on disk).
    pub kind: String,
    pub agent_type: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// `Running` while in flight; `Completed` / `Failed` / `Cancelled` /
    /// `Interrupted` once terminal. `Interrupted` (0.8.3 #311) means
    /// the SSE stream ended before the executed chain completed, without an
    /// explicit cancel — typically a rate-limit, claude crash, or
    /// network blip. The frontend treats `Interrupted` specifically:
    /// it shows a dynamic resume button naming the steps still to redo
    /// instead of a fresh "Lancer".
    pub status: String,
    /// 0.8.3 (#311) — how many steps of the executed chain succeeded
    /// (KT-931: a count, not the index of the last one — a step that failed
    /// in the middle leaves the ones after it done). 0 = no step done yet.
    /// A chained Full currently completes at 16. Raised on every `step_done`
    /// where `validate_step_output` returns success=true; the steps a resume
    /// re-runs come from `audit_run_steps`, not from this figure.
    #[serde(default)]
    pub last_completed_step: u32,
    /// 076 — durable link to the validation discussion created in the SAME
    /// transaction as the Completed status. The validate endpoint trusts
    /// only this, never title/date heuristics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_discussion_id: Option<String>,
    /// 076 — structured per-step outcomes (requested/succeeded/unchanged)
    /// for partial runs; provenance for the drift oracle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_outcomes_json: Option<String>,
    #[serde(default)]
    pub td_critical: u32,
    #[serde(default)]
    pub td_high: u32,
    #[serde(default)]
    pub td_medium: u32,
    #[serde(default)]
    pub td_low: u32,
    #[serde(default)]
    pub td_total: u32,
    #[serde(default)]
    pub td_resolved_since_last: u32,
    #[serde(default)]
    pub td_new_since_last: u32,
    #[serde(default)]
    pub td_carried_over: u32,
    /// 0-100 health score computed by `compute_health_score` at the
    /// moment of completion. `None` while `status == Running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_score: Option<u8>,
    /// Relative path under the project root, e.g.
    /// `docs/tech-debt/_reconciliation-2026-05-13.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_path: Option<String>,
    /// Raw JSON string of `Vec<AuditRecommendation>`, populated by the
    /// completion-time cluster detector (Full audits only). Kept as String
    /// in the model to avoid forcing schema migrations on every
    /// recommendation-shape tweak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendations_json: Option<String>,
    /// Commit, branch and source fingerprint at the run's start (KT-1021).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_fingerprint: Option<String>,
    /// The model the run's agent used, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Starter `kronn/project.toml` drafted for a repository without one
    /// (KT-920); never written into the checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_profile_draft: Option<String>,
    /// KT-1211 — the user cancelled this run while this step was in flight
    /// (0 = before step 1). `None` on a run nobody cancelled. A run cancelled
    /// after a completed step is `Interrupted` (resumable) and carries this
    /// flag; one cancelled before any step is `Cancelled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cancelled_at_step: Option<u32>,
    /// KT-1211 — what moved in the sources between the run this one resumes
    /// and the resume itself; saved so the timeline and the validation prompt
    /// can say so after the one-off toast is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resume_drift: Option<String>,
    /// KT-1353 — JSON of what the documentary gate let through (blockers the
    /// committed docs held before the run, in docs no step owns) and repaired
    /// by itself (exact gate replacements) during this run, and (KT-1388) the
    /// stack conflicts / unproven closures the documents still hold, which
    /// never fail the run:
    /// `{"preexisting":[{path,message}],"advisories":[{code,path,message}],"autofixes":[{step,path,kind,from,to}]}`.
    /// Absent when there was nothing to report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub documentary_notes: Option<String>,
    /// KT-1320 — the model tier the run was launched with (`economy`,
    /// `default`, `reasoning`); absent on a run recorded before it was kept.
    /// A step retry or a resume reuses it unless the human picks another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tier: Option<String>,
    /// KT-1320 — the named API connection the run's HTTP agent used, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
}

/// 0.8.4 (#298) — Per-step metrics for the post-audit recap panel.
///
/// One row per step per `audit_runs` row. Inserted at `step_start`
/// (only the started-at + file_label fields are populated), finalized
/// at `step_done` (ended_at + duration_ms + tokens + cli_success), and
/// decorated by `step_warning` (#292) when the step's output doesn't
/// look right.
///
/// The frontend ProjectCard reads `GET /api/audit-runs/:run_id/steps`
/// for a collapsed "▾ Détails du dernier audit" panel; the table is
/// sortable by `duration_ms` and `step_tokens` so the user can spot
/// the heaviest step at a glance.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditRunStep {
    pub audit_run_id: String,
    pub step_index: u32,
    pub file_label: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cumulative_tokens: Option<u64>,
    /// What the step's agent reported, parts apart (KT-927). Each is absent when
    /// the runtime did not report it — which is not zero. `step_tokens` is
    /// absent too when neither input nor output was reported: the step's cost is
    /// unknown, never 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// `false` when the CLI exited non-zero OR `step_warning` fired.
    pub cli_success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_warning: Option<String>,
    /// Mirrors the `step_warning.repaired` field from #292.
    #[serde(default)]
    pub step_repaired_from_template: bool,
    /// The target was already up to date: every gate passed and the agent had
    /// nothing to change (KT-1130). Neither a success that wrote nor a failure.
    #[serde(default)]
    pub unchanged: bool,
    /// A human accepted this failed step as it stands (KT-1131): when, who and
    /// why. It counts as done; `cli_success` and `step_warning` keep the failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted_reason: Option<String>,
    /// KT-1211 — what became of the step's target when the step did not
    /// succeed: `restored` (put back as it was before the step) or `partial`
    /// (kept, with a visible partial marker). `None` when the step wrote
    /// nothing wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_state: Option<String>,
    /// The step's cost in millionths of a dollar, when its agent reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd_micros: Option<u64>,
    /// For a step a resume inherited: the run that actually ran it. Its tokens,
    /// duration and cost are that run's, not spent again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried_from_run_id: Option<String>,
    /// Without a reported cost: Kronn's estimate from the step's counters and
    /// its run's served model. Computed on read, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub estimated_cost_usd_micros: Option<u64>,
    /// Why neither a reported nor an estimated cost exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost_unknown_reason: Option<String>,
    /// The headline's parts, computed on read. Absent for a row stored before
    /// its accounting was recorded: its headline is then the one it was stored with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub breakdown: Option<AuditTokenBreakdown>,
    /// What the row's input contains (`db::audit_runs::TokenAccounting`);
    /// `None` for a row stored before it was recorded. Not sent.
    #[serde(skip)]
    #[ts(skip)]
    pub token_accounting: Option<String>,
}

/// What a step's headline (`step_tokens`) is made of. When the cache split is
/// known (`uncached_input` set), the headline is the fresh traffic — uncached
/// input plus output — and `total_with_cache` the vendor's full traffic. When
/// it is not, the headline is `input_as_reported` plus output. Each part is
/// absent when unknown, never 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditTokenBreakdown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub uncached_input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_as_reported: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_write: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub total_with_cache: Option<u64>,
}

/// What one phase of an audit (briefing, audit steps, validation discussion)
/// consumed (KT-1084). Every figure is absent when nothing reported it: a phase
/// whose agents reported no usage is "not measured", never 0. A sum over items
/// some of which reported nothing is a floor, and `cost_unknown_items` says so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditPhaseCost {
    /// Finished steps, or agent replies, the phase is made of.
    pub items: u32,
    /// Of those, the ones that reported token usage.
    pub measured_items: u32,
    /// Fresh traffic (uncached input plus output); input as reported when an
    /// item's cache split is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub total_tokens: Option<u64>,
    /// Uncached input, summed over the items whose cache split is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_write_tokens: Option<u64>,
    /// Measured items whose cache split is unknown: the parts above leave them out.
    pub split_unknown_items: u32,
    /// Reported cost, else Kronn's estimate, summed over the items that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost_usd_micros: Option<u64>,
    /// At least one summed cost is an estimate, not an agent-reported figure.
    pub cost_estimated: bool,
    /// Items with no cost at all: the sum above is a floor.
    pub cost_unknown_items: u32,
    /// Steps a resume inherited from another run, counted once, at their origin's figures.
    pub carried_items: u32,
}

/// An audit run's tokens and cost per phase and in total (KT-1084).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditRunCost {
    pub run_id: String,
    /// The project's briefing discussion(s) opened since the previous Full run.
    pub briefing: AuditPhaseCost,
    /// The run's steps, its own and the ones it carried, each counted once.
    pub audit: AuditPhaseCost,
    /// The agent replies of the run's validation discussion.
    pub validation: AuditPhaseCost,
    pub total: AuditPhaseCost,
}

/// The cost of a cross-agent audit, before launch (KT-1183, experimental).
/// Detection runs each cross-checked step once per agent; the cross-check and
/// the reply add at most one call per agent each: the range goes from N to 2N
/// times the step's single-agent cost.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CrossAuditEstimate {
    pub agents: u32,
    /// The steps run cross-agent (finding steps only).
    pub cross_checked_steps: Vec<String>,
    pub low_factor: u32,
    pub high_factor: u32,
    /// Findings challenged per step; the rest are listed as not cross-checked.
    pub max_cross_checked: u32,
    /// The single-agent run the range scales (its cost: `GET /api/audit-runs/{id}/cost`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_cost_usd_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub low_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub high_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub low_cost_usd_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub high_cost_usd_micros: Option<u64>,
    /// A past cross-agent run of the step with as many agents, as measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub measured_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub measured_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub measured_cost_usd_micros: Option<u64>,
    /// No comparable cross-agent run was measured: the range is an estimate.
    pub estimated: bool,
}

/// Recommendation emitted by the completion-time cluster detector. Lives in
/// `AuditRun.recommendations_json` as a JSON-encoded list.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditRecommendation {
    /// The specialized audit kind to suggest.
    pub kind: String,
    /// Why this kind is recommended — surfaced in the UI tooltip.
    pub reason: String,
    /// Number of TDs that drove the recommendation (the cluster size).
    /// Used to rank multiple recommendations.
    pub cluster_size: u8,
}

/// Compute the 0-100 health score from the severity distribution.
///
/// Calibration: a fresh green-field repo with 0 TDs scores 100. The
/// penalty per severity is biased so a single Critical (12 points) bites
/// harder than 8 Low (2.4 points). Tuned against DOCROMS_WEB's May
/// audit (1C / 6H / 6M / 5L → score 53 = "significant debt, plan a
/// pass"). Clamped to [0, 100].
pub fn compute_health_score(critical: u32, high: u32, medium: u32, low: u32) -> u8 {
    let raw = 100.0
        - (critical as f64 * 12.0)
        - (high as f64 * 4.0)
        - (medium as f64 * 1.5)
        - (low as f64 * 0.3);
    raw.clamp(0.0, 100.0) as u8
}

#[cfg(all(test, feature = "full-tests"))]
mod audit_kind_label_tests {
    use super::AuditKind;

    #[test]
    fn from_label_is_the_exact_inverse_of_as_label() {
        // Resume-by-run-id recovers the kind from the persisted label, so
        // the round-trip must be lossless for every variant. A drift here
        // would resume the wrong pipeline.
        for k in [
            AuditKind::Full,
            AuditKind::Drift,
            AuditKind::Security,
            AuditKind::Docker,
            AuditKind::Performance,
            AuditKind::Accessibility,
            AuditKind::Rgaa,
            AuditKind::Database,
            AuditKind::ApiDesign,
            AuditKind::CodeQuality,
            AuditKind::Custom,
        ] {
            assert_eq!(
                AuditKind::from_label(k.as_label()),
                Some(k),
                "{k:?} round-trip"
            );
        }
    }

    #[test]
    fn from_label_rejects_unknown_labels() {
        assert_eq!(AuditKind::from_label("Nonsense"), None);
        assert_eq!(AuditKind::from_label(""), None);
        assert_eq!(
            AuditKind::from_label("full"),
            None,
            "case-sensitive on purpose"
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod health_score_tests {
    use super::compute_health_score;

    #[test]
    fn clean_repo_scores_100() {
        assert_eq!(compute_health_score(0, 0, 0, 0), 100);
    }

    #[test]
    fn one_critical_drops_to_88() {
        assert_eq!(compute_health_score(1, 0, 0, 0), 88);
    }

    #[test]
    fn docroms_may_audit_scores_53() {
        // 1 Critical + 6 High + 6 Medium + 5 Low (real distribution
        // from the 2026-05-12 DOCROMS_WEB audit). 100 - 12 - 24 - 9 -
        // 1.5 = 53.5 → 53 after truncation.
        assert_eq!(compute_health_score(1, 6, 6, 5), 53);
    }

    #[test]
    fn catastrophic_clamps_to_zero() {
        assert_eq!(compute_health_score(20, 20, 20, 20), 0);
    }

    #[test]
    fn medium_only_pattern_is_amber() {
        // 10 Medium = 100 - 15 = 85. Healthy yellow zone.
        assert_eq!(compute_health_score(0, 0, 10, 0), 85);
    }

    #[test]
    fn low_only_pattern_stays_green() {
        // 30 Low = 100 - 9 = 91. Still green.
        assert_eq!(compute_health_score(0, 0, 0, 30), 91);
    }
}

/// 0.8.2 — Specialized audit types ("Design C").
///
/// `Full` exposes the canonical 9-step foundation; a launched Full audit
/// appends 7 focused dimensions for a 16-step chain. The other variants run
/// one focused dimension. They share the
/// reconciliation + audit_runs row machinery; only the step list differs.
///
/// `Custom` is the escape hatch: the caller supplies a free-form prompt
/// (single step). All variants are wired through `kind_to_steps()` in
/// `api::audit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "PascalCase")]
pub enum AuditKind {
    #[default]
    Full,
    Drift,
    Security,
    Docker,
    Performance,
    Accessibility,
    /// 0.8.4 (#287) — French RGAA 4.1 accessibility norm.
    /// Sub-case of `Accessibility` but checks against the stricter
    /// 106 RGAA criteria (vs WCAG 2.1 AA's 50). Mandatory for
    /// public-service French sites + companies > 250 employees.
    Rgaa,
    Database,
    ApiDesign,
    /// 0.9.0 — code quality & maintainability: templates (Twig/JSX/HTML),
    /// styles (CSS architecture), backend-language smells, perf/eco hygiene.
    /// Born from the DOCROMS_WEB dogfooding: a Full audit surfaces docs &
    /// infra debt but never code-quality findings.
    CodeQuality,
    Custom,
}

impl AuditKind {
    /// Snake-case label persisted in `audit_runs.kind` and used for
    /// progress / SSE event names so the UI can filter by audit type.
    pub fn as_label(&self) -> &'static str {
        match self {
            AuditKind::Full => "Full",
            AuditKind::Drift => "Drift",
            AuditKind::Security => "Security",
            AuditKind::Docker => "Docker",
            AuditKind::Performance => "Performance",
            AuditKind::Accessibility => "Accessibility",
            AuditKind::Rgaa => "Rgaa",
            AuditKind::Database => "Database",
            AuditKind::ApiDesign => "ApiDesign",
            AuditKind::CodeQuality => "CodeQuality",
            AuditKind::Custom => "Custom",
        }
    }

    /// Inverse of [`as_label`]. Used to recover the kind of a persisted
    /// `audit_runs` row when resuming by `resume_run_id`. Unknown labels
    /// return `None` (never silently fall back to `Full`, which would run
    /// the wrong pipeline on a resume).
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "Full" => Some(AuditKind::Full),
            "Drift" => Some(AuditKind::Drift),
            "Security" => Some(AuditKind::Security),
            "Docker" => Some(AuditKind::Docker),
            "Performance" => Some(AuditKind::Performance),
            "Accessibility" => Some(AuditKind::Accessibility),
            "Rgaa" => Some(AuditKind::Rgaa),
            "Database" => Some(AuditKind::Database),
            "ApiDesign" => Some(AuditKind::ApiDesign),
            "CodeQuality" => Some(AuditKind::CodeQuality),
            "Custom" => Some(AuditKind::Custom),
            _ => None,
        }
    }

    /// 0.8.4 (#322 / F2) — user-facing display name for the kind,
    /// used in disc titles + UI badges. Different from `as_label()`
    /// (which is the canonical wire / DB token, kept TitleCase for
    /// serde round-trip stability). `display_name` is what a human
    /// expects to read: "RGAA 4.1" not "Rgaa", "Sécurité" not
    /// "Security" (FR — the user-facing locale of Kronn). When the
    /// app ships in EN/ES the frontend can still translate from the
    /// `as_label()` token + an i18n key; this helper only matters
    /// for backend-emitted strings (disc title, log lines).
    pub fn display_name(&self) -> &'static str {
        match self {
            AuditKind::Full => "Audit global",
            AuditKind::Drift => "Drift",
            AuditKind::Security => "Sécurité",
            AuditKind::Docker => "Docker",
            AuditKind::Performance => "Performance",
            AuditKind::Accessibility => "Accessibilité",
            AuditKind::Rgaa => "RGAA 4.1",
            AuditKind::Database => "Base de données",
            AuditKind::ApiDesign => "Design d'API",
            AuditKind::CodeQuality => "Qualité de code",
            AuditKind::Custom => "Custom",
        }
    }

    /// 0.8.4 (#287) — true for kinds that spawn a validation discussion
    /// after a successful run. Full and the 7 sub-audits all qualify;
    /// `Drift` and `Custom` don't (Drift is checksum-only, Custom is
    /// caller-defined and shouldn't get a Kronn-shaped validation flow).
    pub fn is_validatable(&self) -> bool {
        matches!(
            self,
            AuditKind::Full
                | AuditKind::Security
                | AuditKind::Docker
                | AuditKind::Performance
                | AuditKind::Accessibility
                | AuditKind::Rgaa
                | AuditKind::Database
                | AuditKind::ApiDesign
                | AuditKind::CodeQuality
        )
    }

    /// 0.8.4 (#287) — true for everything except `Full` and the
    /// non-validatable kinds. Drives the validation-prompt selector:
    /// sub-audits use `build_sub_audit_validation_prompt`, Full uses
    /// `build_validation_prompt` (the full 4-phase protocol).
    pub fn is_sub_audit(&self) -> bool {
        self.is_validatable() && !matches!(self, AuditKind::Full)
    }
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct LaunchAuditRequest {
    pub agent: AgentType,
    /// KT-980 — the named external API connection an HTTP agent uses. Required
    /// for a `Custom` agent; for LiteLLM or NVIDIA it picks one of several.
    #[serde(default)]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// Model capability selected by the shared agent picker. Missing values
    /// keep the historical audit behaviour (Reasoning).
    #[serde(default)]
    pub tier: Option<crate::models::ModelTier>,
    /// 0.8.2 — Specialized audit type. Omitted/null defaults to `Full`
    /// for backwards-compat (the only kind the UI knows about pre-0.8.2).
    #[serde(default)]
    pub kind: Option<AuditKind>,
    /// 0.8.2 — Caller-provided free-form prompt; only honored when
    /// `kind == AuditKind::Custom`. Ignored otherwise.
    #[serde(default)]
    pub custom_prompt: Option<String>,
    /// Resume an interrupted run. The server loads this `audit_runs` row,
    /// verifies it belongs to the project and is `Interrupted`, then derives
    /// BOTH the kind and the checkpoint (`last_completed_step`) from the row
    /// — `kind`/`custom_prompt` above are ignored when this is set. This
    /// makes resume impossible to misuse: no client-supplied step count to
    /// oversize, and no way to graft a checkpoint onto the wrong pipeline.
    #[serde(default)]
    pub resume_run_id: Option<String>,
    /// KT-1131 — with `resume_run_id`: retry only these 1-based failed steps.
    /// The run's other failed steps stay failed, unrun. Absent = every one.
    #[serde(default)]
    #[ts(optional)]
    pub retry_steps: Option<Vec<u32>>,
    /// KT-1211 (M6) — with `resume_run_id`: also redo these 1-based steps the
    /// run inherited as done, because the sources moved since they ran.
    #[serde(default)]
    #[ts(optional)]
    pub redo_steps: Option<Vec<u32>>,
    /// KT-1169 — a launch without `resume_run_id` is refused while the
    /// project's latest run can be resumed, unless this explicit choice says
    /// to run the whole audit again.
    #[serde(default)]
    #[ts(optional)]
    pub fresh: Option<bool>,
    /// KT-1324 — a launch first stops the agents the project's previous runs
    /// left and settles their unfinished steps. When Kronn cannot read the
    /// process table (a restricted `/proc`) it cannot tell that none is still
    /// running and refuses; this is the human's word that none is, and the
    /// steps are settled without the check. It never overrides a process Kronn
    /// saw and could not stop: that one is stopped by hand.
    #[serde(default)]
    #[ts(optional)]
    pub accept_unverified_agents: Option<bool>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct BootstrapProjectRequest {
    pub name: String,
    pub description: String,
    pub agent: AgentType,
    #[serde(default)]
    pub mcp_config_ids: Vec<String>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    /// Model capability chosen in the bootstrap form's agent picker. Missing
    /// keeps the skill-based default (Reasoning for Bootstrap++).
    #[serde(default)]
    pub tier: Option<crate::models::ModelTier>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct BootstrapProjectResponse {
    pub project_id: String,
    pub discussion_id: String,
}

/// A clone is a `git clone` and a scan: no agent runs, so none is asked for
/// (an older client's `agent` field is ignored).
#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct CloneProjectRequest {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct CloneProjectResponse {
    pub project_id: String,
    pub discussion_id: Option<String>,
}

/// Body for `POST /api/projects/:id/clone-and-remap` — re-clone a project's
/// `repo_url` locally and re-point the existing project at the clone. Used to
/// recover projects whose path no longer resolves after a cross-machine DB
/// import (e.g. WSL `/home/...` paths on macOS).
#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct CloneAndRemapRequest {
    /// Optional parent directory to clone into. When omitted the server picks
    /// a sensible existing location (common parent of on-disk projects →
    /// `KRONN_REPOS_DIR` → first existing scan path).
    #[serde(default)]
    pub parent_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct CloneAndRemapResponse {
    pub project_id: String,
    /// The local path the project now points at (where the repo was cloned).
    pub new_path: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct RemoteRepo {
    pub name: String,
    pub full_name: String,
    pub clone_url: String,
    pub ssh_url: String,
    pub description: Option<String>,
    pub language: Option<String>,
    pub stargazers_count: u32,
    pub updated_at: String,
    pub source: String, // "github" or "gitlab"
    pub already_cloned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepoSource {
    pub id: String,       // MCP config id, or "env:github" / "env:gitlab"
    pub label: String,    // MCP config label, or "GitHub (env)" / "GitLab (env)"
    pub provider: String, // "github" or "gitlab"
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct DiscoverReposRequest {
    #[serde(default)]
    pub source_ids: Vec<String>, // empty = use all available sources
}

/// 0.8.7 — per-source failure surfaced to the user (GitLab silently
/// returning 0 repos because the token expired was the trigger ; the
/// front-end now renders a chip with the error so the user knows WHY
/// a source produced no results, instead of guessing the integration
/// is broken).
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscoverSourceError {
    pub source_id: String,
    pub source_label: String,
    pub provider: String, // "github" | "gitlab"
    pub message: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscoverReposResponse {
    pub repos: Vec<RemoteRepo>,
    pub sources: Vec<String>,
    pub available_sources: Vec<RepoSource>,
    #[serde(default)]
    pub errors: Vec<DiscoverSourceError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditInfo {
    #[serde(default)]
    #[ts(optional)]
    pub template_update: Option<TemplateUpdate>,
    pub files: Vec<AuditFileInfo>,
    pub todos: Vec<AuditTodo>,
    #[serde(default)]
    pub tech_debt_items: Vec<TechDebtItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TechDebtItem {
    pub id: String,
    pub problem: String,
    pub area: String,
    pub severity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditFileInfo {
    pub path: String,
    pub filled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditTodo {
    pub file: String,
    pub line: u32,
    pub text: String,
}

// ─── Audit Drift Detection ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DriftCheckResponse {
    #[serde(default)]
    #[ts(optional)]
    pub template_update: Option<TemplateUpdate>,
    pub audit_date: Option<String>,
    pub stale_sections: Vec<DriftSection>,
    pub fresh_sections: Vec<String>,
    pub total_sections: usize,
    /// "Sources clean" badge, recomputed from the cited lines.
    #[serde(default)]
    pub sources_state: crate::core::citation_drift::SourcesState,
    #[serde(default)]
    pub broken_citations: usize,
    /// Paths the docs' prose names that are gone, which no citation covers
    /// (KT-1168). Counted apart from `broken_citations`.
    #[serde(default)]
    #[ts(optional)]
    pub missing_paths: Option<usize>,
    /// Template docs that still hold raw `{{PLACEHOLDERS}}` (KT-1203).
    #[serde(default)]
    pub placeholder_docs: Vec<PlaceholderDoc>,
}

/// A template doc still holding raw `{{PLACEHOLDERS}}`, with the Full-chain
/// step that fills it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlaceholderDoc {
    /// Project-relative path.
    pub path: String,
    /// 1-based step for `partial-audit` that fills the file: its target step, its
    /// companion's owner, else the docs entry's step (KT-2473); `None` when none can.
    pub step: Option<usize>,
}

/// `POST /api/projects/:id/citation-drift/acknowledge` body: the doc whose
/// citations were checked by hand and still hold.
#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AcknowledgeCitationsRequest {
    pub doc: String,
}

/// `POST /api/projects/:id/drift/acknowledge` body: the stale sections (their
/// `ai_file`) a human checked and found still true.
#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AcknowledgeDriftRequest {
    pub sections: Vec<String>,
    /// The gone prose paths the human was shown with those sections: only
    /// these are accepted. Absent, none is (an older client accepts nothing
    /// it never displayed).
    #[serde(default)]
    pub shown_paths: Vec<ShownPath>,
}

/// One gone path the stale block listed, in its doc's section.
#[derive(Debug, Clone, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct ShownPath {
    pub doc: String,
    pub section: String,
    pub path: String,
}

/// `GET /api/projects/:id/citation-drift`: broken and moved citations per
/// section, plus the last scheduled re-verification.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CitationDriftResponse {
    #[serde(flatten)]
    pub report: crate::core::citation_drift::CitationDriftReport,
    pub last_scheduled_check: Option<crate::core::citation_drift::ScheduledCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DriftSection {
    pub ai_file: String,
    pub audit_step: usize,
    pub changed_sources: Vec<String>,
    /// Gone paths the doc's prose names, none accepted yet (KT-1168).
    #[serde(default)]
    pub missing_paths: Vec<crate::core::doc_relevance::VanishedPaths>,
}

/// What "Revalider l'audit" does with one section (KT-1168).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum RevalidationAction {
    /// Only moved citations: Kronn rewrites their line numbers, no agent.
    Reanchor,
    /// Broken citations, human sections included: the audit step re-verifies
    /// them and a human-validated doc is then marked to reconfirm (KT-1079).
    Agent,
    /// Nothing left for Kronn to rewrite: a person acknowledges it.
    Human,
    /// Broken, but no audit step owns the doc (or it was deleted): by hand.
    Manual,
}

/// A citation inside a human-owned section, listed for its owner: Kronn may
/// correct it, and its owner then reconfirms the doc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HumanCitationTodo {
    pub section: String,
    pub citation: crate::core::citation_drift::CitationStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RevalidationSection {
    pub doc: String,
    /// The Full audit step that owns the doc, when one does.
    #[ts(type = "number | null")]
    pub step: Option<usize>,
    pub action: RevalidationAction,
    pub doc_missing: bool,
    /// Moved citations outside human sections, re-anchored without an agent.
    pub reanchor: Vec<crate::core::citation_drift::CitationStatus>,
    /// Broken citations outside human sections.
    pub broken: Vec<crate::core::citation_drift::CitationStatus>,
    pub human: Vec<HumanCitationTodo>,
    /// The doc's sections that are outdated or no longer relevant to the
    /// code, with the evidence and the corrections Kronn proposes.
    #[serde(default)]
    pub relevance: Vec<crate::core::doc_relevance::SectionRelevance>,
    /// Sent to the agent only to re-read prose no citation or path anchors
    /// (KT-1292): never re-read, or edited / its step's sources changed since.
    #[serde(default)]
    #[ts(skip)]
    pub reread: bool,
}

/// A doc whose every section is unanchored, and when an agent pass last
/// re-read it (KT-1292).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnanchoredDoc {
    pub doc: String,
    /// RFC 3339; `None` when no pass has re-read it since it last changed.
    pub reviewed_at: Option<String>,
    /// An audit step owns the doc, so a pass can re-read it; `false` when none
    /// does (it is listed, never queued).
    pub owned: bool,
}

/// `GET /api/projects/:id/revalidation`: the deterministic part of
/// "Revalider l'audit", computed without writing anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct RevalidationPlan {
    pub sources_state: crate::core::citation_drift::SourcesState,
    /// Sections with something to do; clean ones are left out.
    pub sections: Vec<RevalidationSection>,
    /// Full audit steps the bounded agent pass runs, in chain order.
    #[ts(type = "number[]")]
    pub agent_steps: Vec<usize>,
    #[ts(type = "number")]
    pub reanchor_count: usize,
    #[ts(type = "number")]
    pub human_count: usize,
    /// Sections per verdict over every doc, and how many of the stale ones
    /// nobody revised since validation (KT-1168).
    #[serde(default)]
    pub relevance: crate::core::doc_relevance::RelevanceCounts,
    /// The sections Kronn cannot measure (no citation, no path), listed so
    /// each is confronted with the code: by a person or by the agent pass.
    #[serde(default)]
    pub unanchored: Vec<crate::core::doc_relevance::SectionRelevance>,
    /// The docs made only of such sections, with their last re-read date.
    #[serde(default)]
    pub unanchored_docs: Vec<UnanchoredDoc>,
}

/// What the conversion did with one tech-debt sheet (KT-1167).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TdTaskState {
    Created,
    AlreadyLinked,
    /// Rejected, or covered by an accepted decision.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTaskItem {
    pub td_id: String,
    pub theme: String,
    pub state: TdTaskState,
    pub task_reference: Option<String>,
    /// `rejected` or `accepted_decision` for a skipped sheet.
    pub reason: Option<String>,
}

/// The parent task grouping the sheets of one theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTaskTheme {
    pub theme: String,
    pub label: String,
    pub task_reference: String,
    pub created: bool,
}

/// `POST /api/projects/:id/audit/td-tasks`: tech-debt sheets turned into tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTasksOutcome {
    pub created: u32,
    pub already_linked: u32,
    pub skipped: u32,
    pub themes: Vec<TdTaskTheme>,
    pub items: Vec<TdTaskItem>,
}

/// KT-982 — where a tech-debt sheet stands in the human review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TdReviewState {
    Pending,
    Confirmed,
    AcceptedDecision,
    Deferred,
    Rejected,
}

/// A decision taken from the review screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TdReviewDecision {
    Confirm,
    AcceptDecision,
    Defer,
    Reject,
}

/// A `file[:line]` the sheet's "Where" section cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdPointer {
    pub path: String,
    pub line: Option<u32>,
}

/// The Kronn task tracking a sheet (`audit:<project>:<TD-id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdLinkedTask {
    pub id: String,
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdReviewItem {
    pub id: String,
    pub title: String,
    pub area: String,
    /// `Critical`, `High`, `Medium`, `Low` or `Unknown`.
    pub severity: String,
    pub status: String,
    pub effort: Option<String>,
    pub blast_radius: Option<String>,
    pub state: TdReviewState,
    pub problem: Option<String>,
    pub impact: Option<String>,
    pub verification: Option<String>,
    pub pointers: Vec<TdPointer>,
    pub source_path: String,
    pub task: Option<TdLinkedTask>,
    /// Messages about this sheet: validation mentions plus its own discussion.
    pub talk_count: u32,
    pub talk_discussion_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdStateCounts {
    pub pending: u32,
    pub confirmed: u32,
    pub accepted_decision: u32,
    pub deferred: u32,
    pub rejected: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdSeverityCount {
    pub severity: String,
    pub total: u32,
    /// Pending or deferred.
    pub remaining: u32,
}

/// The rule that lets a project be validated without the discussion marker:
/// every Critical and High sheet settled (a deferral does not count).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdValidationGate {
    pub blocking_total: u32,
    pub blocking_settled: u32,
    pub met: bool,
    /// Sheets whose cross-agent dispute card still waits for a human: none
    /// may be open for the project to be validated.
    #[serde(default)]
    pub open_disputes: u32,
}

/// `GET /api/projects/:id/audit/tds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdReviewList {
    pub items: Vec<TdReviewItem>,
    pub counts: TdStateCounts,
    pub by_severity: Vec<TdSeverityCount>,
    pub gate: TdValidationGate,
    pub validated: bool,
    pub audit_date: Option<DateTime<Utc>>,
    pub validation_discussion_id: Option<String>,
    /// The discussion holding the oldest open dispute card.
    #[serde(default)]
    pub dispute_discussion_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdDecisionItem {
    pub td_id: String,
    pub decision: TdReviewDecision,
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// `POST /api/projects/:id/audit/tds/decide`: settled together or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdDecideRequest {
    pub items: Vec<TdDecisionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdDecisionResult {
    pub td_id: String,
    pub state: TdReviewState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdDecideOutcome {
    pub results: Vec<TdDecisionResult>,
    pub gate: TdValidationGate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TdTalkSource {
    Validation,
    Td,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTalkMessage {
    pub id: String,
    pub discussion_id: String,
    pub source: TdTalkSource,
    pub role: String,
    pub agent_type: Option<String>,
    pub author: Option<String>,
    pub content: String,
    /// The content is the lines around the mention, not the whole message.
    pub excerpt: bool,
    pub timestamp: DateTime<Utc>,
}

/// `GET /api/projects/:id/audit/tds/:td_id/talk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTalk {
    pub validation_discussion_id: Option<String>,
    pub discussion_id: Option<String>,
    pub messages: Vec<TdTalkMessage>,
}

/// `POST /api/projects/:id/audit/tds/:td_id/talk`: the sheet's own discussion,
/// created with the first message when it does not exist yet.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct TdTalkRequest {
    pub message: String,
    pub targets: Vec<crate::models::MessageTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TdTalkStart {
    pub discussion_id: String,
    /// The message is already its first turn: run it instead of sending it.
    pub created: bool,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct RevalidateAuditRequest {
    pub agent: AgentType,
    /// Apply only deterministic citation repairs, even when agent work remains.
    /// Omitted or false preserves the existing combined reverification flow.
    #[serde(default)]
    #[ts(optional)]
    pub deterministic_only: Option<bool>,
    /// KT-1324 — see [`LaunchAuditRequest::accept_unverified_agents`].
    #[serde(default)]
    #[ts(optional)]
    pub accept_unverified_agents: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub tier: Option<crate::models::ModelTier>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct PartialAuditRequest {
    pub agent: AgentType,
    /// KT-980 — the named external API connection an HTTP agent uses. Required
    /// for a `Custom` agent; for LiteLLM or NVIDIA it picks one of several.
    #[serde(default)]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// Model capability selected by the shared agent picker. Missing values
    /// keep the historical partial-audit behaviour (Reasoning).
    #[serde(default)]
    pub tier: Option<crate::models::ModelTier>,
    pub steps: Vec<usize>,
    /// KT-1324 — see [`LaunchAuditRequest::accept_unverified_agents`].
    #[serde(default)]
    #[ts(optional)]
    pub accept_unverified_agents: Option<bool>,
}

/// KT-977 — one step of the Full audit, known before any run: lets the UI
/// say what a step not yet run will produce.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct AuditStepInfo {
    pub index: u32,
    pub target_file: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct StartBriefingResponse {
    pub discussion_id: String,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct SetBriefingRequest {
    pub notes: Option<String>,
}

// ─── Briefing: closed project answers (KT-1173) ─────────────────────────────
//
// Every choice is a closed set of option ids, like a `kronn-question` card.
// `Unknown` is the default: an unanswered card, never a guess.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingTracker {
    #[default]
    Unknown,
    Jira,
    GithubIssues,
    GitlabIssues,
    Linear,
    Other,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingForge {
    #[default]
    Unknown,
    Github,
    Gitlab,
    Bitbucket,
    AzureDevops,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingDefaultBranch {
    #[default]
    Unknown,
    Main,
    Master,
    Develop,
    Trunk,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingCommitConvention {
    #[default]
    Unknown,
    Conventional,
    TicketPrefixed,
    Free,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingYesNo {
    #[default]
    Unknown,
    Yes,
    No,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingMergeStrategy {
    #[default]
    Unknown,
    Squash,
    Rebase,
    MergeCommit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingReviewPolicy {
    #[default]
    Unknown,
    NoReview,
    OneApproval,
    TwoApprovals,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingReleaseCadence {
    #[default]
    Unknown,
    Continuous,
    Scheduled,
    OnDemand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingEnvironmentKind {
    Local,
    Dev,
    Staging,
    Preprod,
    Production,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BriefingEnvironment {
    pub kind: BriefingEnvironmentKind,
    #[serde(default)]
    pub url: String,
}

/// Where a project's documentation lives outside the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingExternalDocKind {
    Confluence,
    Notion,
    Wiki,
    Other,
}

/// An external documentation space: its kind and its address, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BriefingExternalDoc {
    pub kind: BriefingExternalDocKind,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingPersonRole {
    Arbiter,
    TechLead,
    Devops,
    ProductOwner,
    Qa,
}

/// A role and the name/contact the user typed; nothing else is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BriefingPerson {
    pub role: BriefingPersonRole,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub contact: String,
}

/// The answers `docs/project.md` is rendered from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(default)]
pub struct BriefingProjectAnswers {
    pub tracker: BriefingTracker,
    /// Jira project key, Linear team key, …: checked when a connection exists.
    pub tracker_key: String,
    pub forge: BriefingForge,
    /// `owner/name`; inferred from the project's git remote when empty.
    pub forge_repo: String,
    pub default_branch: BriefingDefaultBranch,
    pub commit_convention: BriefingCommitConvention,
    pub signoff_required: BriefingYesNo,
    pub merge_strategy: BriefingMergeStrategy,
    pub review_policy: BriefingReviewPolicy,
    pub release_cadence: BriefingReleaseCadence,
    pub environments: Vec<BriefingEnvironment>,
    pub people: Vec<BriefingPerson>,
    /// External documentation (Confluence, Notion, a wiki). Omitted when empty
    /// so machine copies written before it stay identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_docs: Vec<BriefingExternalDoc>,
    /// KT-1196 — optional free-text note per fact: the "how" a closed option
    /// cannot say. Omitted when empty so older machine copies stay identical.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub notes: std::collections::BTreeMap<BriefingFact, String>,
}

/// Machine-readable copy of the answers, one line, invisible once rendered.
pub const ANSWERS_PREFIX: &str = "<!-- kronn:project-answers v1 ";
pub const ANSWERS_SUFFIX: &str = " -->";

/// The answers recorded in a briefing, if any.
pub fn parse_answers(notes: &str) -> Option<BriefingProjectAnswers> {
    notes.lines().find_map(|line| {
        let json = line
            .trim()
            .strip_prefix(ANSWERS_PREFIX)?
            .strip_suffix(ANSWERS_SUFFIX)?;
        serde_json::from_str(json).ok()
    })
}

/// A project fact a briefing note can be attached to (KT-1196).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingFact {
    Tracker,
    TrackerKey,
    Forge,
    ForgeRepo,
    DefaultBranch,
    CommitConvention,
    Signoff,
    MergeStrategy,
    Review,
    ReleaseCadence,
    Environments,
    People,
    ExternalDocs,
}

/// The saved briefing as the form's answers (KT-1196), read back from
/// `docs/briefing.md` or the DB notes so the form opens pre-filled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct SavedBriefing {
    pub purpose: String,
    pub team: String,
    pub maturity: String,
    pub dependencies: String,
    pub traps: String,
    pub additional: String,
    pub project: Option<BriefingProjectAnswers>,
    pub existing_docs: Option<BriefingDocsAnswers>,
    /// KT-1193 rules and bans, from their machine copy.
    pub project_rules: Option<BriefingProjectRules>,
    pub td_to_tasks: bool,
    pub cross_audit_agents: Vec<AgentType>,
}

// ─── Existing documentation (KT-999) ───────────────────────────────────────

/// What a documentation location is, classified by Kronn from its path.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS,
)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingDocKind {
    Readme,
    #[default]
    Docs,
    Wiki,
    Adr,
    Api,
    Contributing,
    Markdown,
}

/// The state the user gives a location. `Unknown` is an unanswered state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BriefingDocState {
    #[default]
    Unknown,
    Recent,
    Old,
    Obsolete,
    Partial,
    Reference,
}

/// One documentation location recorded in the briefing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(default)]
pub struct BriefingDocLocation {
    /// Repository-relative, normalised, `/`-separated.
    pub path: String,
    /// Recomputed by Kronn on save; the client's value is ignored.
    pub kind: BriefingDocKind,
    pub state: BriefingDocState,
    pub note: String,
    /// At most one source of truth per kind.
    pub source_of_truth: bool,
    /// `YYYY-MM-DD` of the last commit touching the path, read by Kronn on save.
    pub last_commit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(default)]
pub struct BriefingDocsAnswers {
    pub locations: Vec<BriefingDocLocation>,
}

/// A location found in the repository, offered as a pre-filled answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BriefingDetectedDoc {
    pub path: String,
    pub kind: BriefingDocKind,
    pub is_dir: bool,
    pub last_commit: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct CheckBriefingDocRequest {
    pub path: String,
}

/// The context entry point Kronn found in a linked repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum LinkedRepoAiDoc {
    /// `docs/AGENTS.md`.
    AgentsMd,
    /// Legacy `ai/index.md`.
    LegacyAiIndex,
    ReadmeOnly,
    NoAiDoc,
    /// A URL: nothing on this machine to check.
    Remote,
    /// The local path does not exist.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkedRepoDocStatus {
    pub id: String,
    pub ai_doc: LinkedRepoAiDoc,
    /// Path of the entry point relative to the repository, when there is one.
    pub doc_path: Option<String>,
}

// ─── Project rules and bans (KT-1193) ──────────────────────────────────────

/// A line the team states about the code: something always done, or never.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRuleKind {
    /// « Toujours… »: the code must do it.
    #[default]
    Rule,
    /// « Jamais… »: the code must never do it.
    Ban,
}

/// What a ban's verifiable pattern names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRulePatternKind {
    /// A package declared in package.json, Cargo.toml, composer.json or requirements*.txt.
    Dependency,
    /// An import or module name, word-matched in source files.
    Import,
    /// A file glob (`*` within a segment, `**` across segments).
    FileGlob,
}

/// A deterministic pattern Kronn checks for a ban, read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRulePattern {
    pub kind: ProjectRulePatternKind,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(default)]
pub struct ProjectRule {
    pub kind: ProjectRuleKind,
    pub text: String,
    /// Only on a ban.
    pub pattern: Option<ProjectRulePattern>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(default)]
pub struct BriefingProjectRules {
    pub rules: Vec<ProjectRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TemplateRename {
    pub from: String,
    pub to: String,
    /// An occupied destination is preserved and needs human reconciliation.
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TemplateUpdate {
    pub available: bool,
    pub installed_version: Option<String>,
    pub current_version: Option<String>,
    pub missing_files: Vec<PlaceholderDoc>,
    pub renames: Vec<TemplateRename>,
    /// Removed upstream paths whose successor cannot be proven uniquely.
    pub unresolved_files: Vec<String>,
    pub spec_modified: bool,
}

impl ProjectRepositoryResourceKind {
    pub fn identity_kind(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Workflow => "workflow",
            Self::QuickPrompt => "quick_prompt",
            Self::QuickApi => "quick_api",
            Self::QuickExec => "quick_exec",
            Self::Artifact => "artifact",
        }
    }

    pub fn level(self) -> ProjectRepositoryResourceLevel {
        match self {
            Self::Skill | Self::QuickPrompt | Self::QuickExec => {
                ProjectRepositoryResourceLevel::UsableWithoutKronn
            }
            Self::Workflow | Self::QuickApi | Self::Artifact => {
                ProjectRepositoryResourceLevel::KronnRequired
            }
        }
    }

    pub fn paths(self, slug: &str) -> Vec<String> {
        match self {
            Self::Skill => vec![format!(".agents/skills/{slug}/SKILL.md")],
            Self::Workflow => vec![format!("kronn/workflows/{slug}.yaml")],
            Self::QuickPrompt => vec![format!("kronn/prompts/{slug}.md")],
            Self::QuickApi => vec![format!("kronn/quick-apis/{slug}.yaml")],
            Self::QuickExec => vec![format!("kronn/quick-execs/{slug}.yaml")],
            Self::Artifact => vec![
                format!("kronn/artifacts/{slug}/artifact.yaml"),
                format!("kronn/artifacts/{slug}/index.html"),
            ],
        }
    }
}
