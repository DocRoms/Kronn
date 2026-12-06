# Agent instructions: one place to manage, one picker everywhere

KT-1924. Skills, profiles and directives — the instructions an agent is given —
are created and edited in one place only: Automation › « Consignes des agents »,
three tabs (Skills, Profils, Directives) at `/workflows/skills`,
`/workflows/profiles` and `/workflows/directives`. Every other surface either
links there or picks among them; none edits them. Storage, the API and the MCP
tools are unchanged.

## The management place

- **Skills** — the skill sheet holds its scope (all projects, or the projects
  that load it by default: the only place a skill is attached to or detached
  from a project, through `setDefaultSkills`), « Utilisée par », its
  auto-activation switch (formerly in Settings), its `SKILL.md` rendered or as
  source, and its versions with restore. A `security` slot is reserved on the
  sheet for a later trust signal; nothing fills it yet.
- **Profiles** — every field of a custom profile is editable (avatar, name,
  first name, role, category, colour, default engine, persona); a built-in
  profile only changes its first name. The backend lays its first-name
  overrides (`persona_overrides.json`) over every profile, custom ones
  included, and `update` leaves them: a changed first name on a custom profile
  is also written with `updatePersonaName`. The sheet holds « Profil par défaut
  de ces projets », which calls `setDefaultProfile` per project.
- **Directives** — every field of a custom directive is editable, conflicts
  included; a built-in or third-party one is read-only and links its source.
- Profiles and directives have no project scope in storage: they are available
  everywhere: a project filter keeps all of them. Pins of all three kinds are
  kept in `localStorage`, one key per kind. `?project=<id>` filters the list on
  that project for that arrival only, while the reader stays on the three
  tabs; the saved filter of the other Automation tabs is left as it was.

[src: file: frontend/src/components/AgentInstructionSheets.tsx:46-46#InstructionTabs]
[src: file: frontend/src/components/AgentInstructionSheets.tsx:153-153#ProfileSheet]
[src: file: frontend/src/components/AgentInstructionSheets.tsx:257-257#DirectiveSheet]
[src: file: frontend/src/lib/agentInstructions.ts:20-20#instructionsPath]
[src: file: frontend/src/lib/agentInstructions.ts:33-33#INSTRUCTION_FAVORITES_STORAGE_KEYS]
[src: file: frontend/src/pages/WorkflowsPage.tsx:2014-2014#toggleSkillAttached]
[src: file: frontend/src/pages/WorkflowsPage.tsx:2022-2022#setProjectDefaultProfile]
[src: file: frontend/src/pages/WorkflowsPage.tsx:1968-1968#handleSaveProfile]
[src: file: frontend/src/lib/automationFilters.ts:100-100#UNSCOPED_AUTOMATION_KINDS]

## What links there

- **Settings** › Agents › Capacités des agents shows one link per kind with its
  count. The former anchors `#settings-skills`, `#settings-profiles` and
  `#settings-directives` redirect to the matching tab.
- **Project** › AI & automation opens on « Dans le dépôt » when something there
  needs handling (what the tab's badge counts), else on « Consignes qui
  s'appliquent »: the
  skills that apply (attached by default, scoped to the project, or held by its
  repository), the default profile and the directives, read-only, with
  « Gérer » to the management place filtered on the project. « Dans le dépôt »
  keeps the repository's resources and their `.agents/skills` sync.

[src: file: frontend/src/lib/routes.ts:464-464#legacyInstructionTab]
[src: file: frontend/src/components/ProjectInstructionsPanel.tsx:28-28#ProjectInstructionsPanel]
[src: file: frontend/src/lib/agentInstructions.ts:93-93#appliedSkills]

## One picker

`ContextPicker` is the only skill, profile and directive picker: new
discussion, discussion settings, the workflow wizard's agent step, the Quick
Prompt bindings and the composer's debate. It searches the three kinds at once,
lists what is picked first (an item that no longer exists, or another
project's skill, stays flagged so it can be removed), then the project's skills
before the rest of the catalog (folded), then profiles and directives (a
directive in conflict with a picked one is flagged). The wizard and the Quick
Prompt form turn on version pins for custom skills; the debate narrows the
offered skills with `offeredIds`, shown unfolded. A picked skill is never
flagged before a catalog has arrived. A `securityOf` hook can render a state in a
skill chip; nothing fills it yet.

[src: file: frontend/src/components/ContextPicker.tsx:84-84#ContextPicker]
