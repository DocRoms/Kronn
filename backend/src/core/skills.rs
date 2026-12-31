//! Skills loader — reads builtin (embedded) and custom skills from disk.
//!
//! Skills represent WHAT domain expertise the agent has (multi-select).
//! Categories: Language, Domain, Business.
//!
//! Builtin skills are embedded at compile time from `src/skills/*.md`.
//! Custom skills live in `~/.config/kronn/skills/` as Markdown files with YAML frontmatter.

use std::path::PathBuf;

use super::instruction_save::InstructionSaveError;
use crate::models::{Skill, SkillCategory};

// ─── Builtin skills (embedded at compile time) ──────────────────────────────

struct BuiltinSkill {
    id: &'static str,
    content: &'static str,
}

const BUILTIN_SKILLS: &[BuiltinSkill] = &[
    // Language
    BuiltinSkill {
        id: "rust",
        content: include_str!("../skills/rust.md"),
    },
    BuiltinSkill {
        id: "typescript",
        content: include_str!("../skills/typescript.md"),
    },
    BuiltinSkill {
        id: "python",
        content: include_str!("../skills/python.md"),
    },
    BuiltinSkill {
        id: "go",
        content: include_str!("../skills/go.md"),
    },
    BuiltinSkill {
        id: "php",
        content: include_str!("../skills/php.md"),
    },
    BuiltinSkill {
        id: "java",
        content: include_str!("../skills/java.md"),
    },
    BuiltinSkill {
        id: "kotlin",
        content: include_str!("../skills/kotlin.md"),
    },
    BuiltinSkill {
        id: "swift",
        content: include_str!("../skills/swift.md"),
    },
    BuiltinSkill {
        id: "csharp",
        content: include_str!("../skills/csharp.md"),
    },
    // Domain
    BuiltinSkill {
        id: "security",
        content: include_str!("../skills/security.md"),
    },
    BuiltinSkill {
        id: "devops",
        content: include_str!("../skills/devops.md"),
    },
    BuiltinSkill {
        id: "data-engineering",
        content: include_str!("../skills/data-engineering.md"),
    },
    BuiltinSkill {
        id: "database",
        content: include_str!("../skills/database.md"),
    },
    BuiltinSkill {
        id: "terraform",
        content: include_str!("../skills/terraform.md"),
    },
    BuiltinSkill {
        id: "testing",
        content: include_str!("../skills/testing.md"),
    },
    BuiltinSkill {
        id: "api-design",
        content: include_str!("../skills/api-design.md"),
    },
    BuiltinSkill {
        id: "mobile",
        content: include_str!("../skills/mobile.md"),
    },
    BuiltinSkill {
        id: "media-architect",
        content: include_str!("../skills/media-architect.md"),
    },
    BuiltinSkill {
        id: "workflow-architect",
        content: include_str!("../skills/workflow-architect.md"),
    },
    BuiltinSkill {
        id: "bootstrap-architect",
        content: include_str!("../skills/bootstrap-architect.md"),
    },
    // 0.8.5 — AI critic + rewriter for Quick Prompts. Triggered by the
    // "✨ Improve with AI" button on every QP card.
    BuiltinSkill {
        id: "qp-improver",
        content: include_str!("../skills/qp-improver.md"),
    },
    // 0.11.0 — blind, versioned quality rubric attached automatically to
    // hidden Compare judge discussions.
    BuiltinSkill {
        id: "compare-quality",
        content: include_str!("../skills/compare-quality.md"),
    },
    BuiltinSkill {
        id: "kronn-docs",
        content: include_str!("../skills/kronn-docs.md"),
    },
    // 0.8.7 — authoring cheat-sheet for the AGENTS.md convention v1.
    // Attach to discs where the agent will write/maintain docs/AGENTS.md.
    // Full spec is one `convention_get` MCP call away (defers the cost
    // until the agent actually needs the long form).
    BuiltinSkill {
        id: "kronn-doc-author",
        content: include_str!("../skills/kronn-doc-author.md"),
    },
    // KT-1168 — attached to the agent pass of « Revalider l'audit ».
    BuiltinSkill {
        id: "audit-revalidation",
        content: include_str!("../skills/audit-revalidation.md"),
    },
    // Business
    BuiltinSkill {
        id: "seo",
        content: include_str!("../skills/seo.md"),
    },
    BuiltinSkill {
        id: "web-performance",
        content: include_str!("../skills/web-performance.md"),
    },
    BuiltinSkill {
        id: "green-it",
        content: include_str!("../skills/green-it.md"),
    },
    BuiltinSkill {
        id: "accessibility",
        content: include_str!("../skills/accessibility.md"),
    },
    BuiltinSkill {
        id: "gdpr",
        content: include_str!("../skills/gdpr.md"),
    },
    // Meta
    BuiltinSkill {
        id: "structured-questions",
        content: include_str!("../skills/structured-questions.md"),
    },
    // External skills (vendored from third-party MIT-licensed projects).
    // See THIRD_PARTY_SKILLS.md at repo root for sources, licenses, commit
    // hashes, and update process. Each skill's frontmatter includes
    // `external: true` + `source_url` for in-app attribution.
    BuiltinSkill {
        id: "test-driven-development",
        content: include_str!("../skills/external/test-driven-development.md"),
    },
    BuiltinSkill {
        id: "systematic-debugging",
        content: include_str!("../skills/external/systematic-debugging.md"),
    },
    BuiltinSkill {
        id: "writing-plans",
        content: include_str!("../skills/external/writing-plans.md"),
    },
    BuiltinSkill {
        id: "brainstorming",
        content: include_str!("../skills/external/brainstorming.md"),
    },
    BuiltinSkill {
        id: "verification-before-completion",
        content: include_str!("../skills/external/verification-before-completion.md"),
    },
    BuiltinSkill {
        id: "requesting-code-review",
        content: include_str!("../skills/external/requesting-code-review.md"),
    },
    BuiltinSkill {
        id: "receiving-code-review",
        content: include_str!("../skills/external/receiving-code-review.md"),
    },
    BuiltinSkill {
        id: "finishing-a-development-branch",
        content: include_str!("../skills/external/finishing-a-development-branch.md"),
    },
];

// ─── Frontmatter parsing ────────────────────────────────────────────────────

/// `metadata` keys a skill written by Kronn carries for Kronn's own use: the
/// Agent Skills format keeps `name` for the folder slug, so the display name,
/// icon, category and attribution live here.
pub const KRONN_NAME_KEY: &str = "kronn-name";
pub const KRONN_ICON_KEY: &str = "kronn-icon";
pub const KRONN_CATEGORY_KEY: &str = "kronn-category";
pub const KRONN_EXTERNAL_KEY: &str = "kronn-external";
pub const KRONN_SOURCE_URL_KEY: &str = "kronn-source-url";
pub const KRONN_PROJECT_KEY: &str = "kronn-project";

/// The lowercase word a category is written as in a skill file.
pub(crate) fn category_str(category: &SkillCategory) -> &'static str {
    match category {
        SkillCategory::Language => "language",
        SkillCategory::Domain => "domain",
        SkillCategory::Business => "business",
    }
}

fn category_from_str(value: &str) -> Option<SkillCategory> {
    match value.trim().to_lowercase().as_str() {
        "language" => Some(SkillCategory::Language),
        "domain" => Some(SkillCategory::Domain),
        "business" => Some(SkillCategory::Business),
        _ => None,
    }
}

pub fn parse_skill_markdown(id: &str, raw: &str, is_builtin: bool) -> Option<Skill> {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with("---") {
        tracing::warn!("Skill '{}' missing YAML frontmatter", id);
        return None;
    }

    let after_first = &trimmed[3..];
    let end_pos = after_first.find("\n---")?;
    let yaml_str = &after_first[..end_pos];
    let body = after_first[end_pos + 4..].trim().to_string();

    let mut name = String::new();
    let mut description = String::new();
    let mut icon = String::new();
    let mut category = SkillCategory::Domain;
    let mut license: Option<String> = None;
    let mut allowed_tools: Option<String> = None;
    let mut external = false;
    let mut source_url: Option<String> = None;
    let mut arguments: Vec<String> = Vec::new();
    let mut argument_hint: Option<String> = None;
    let mut variables = Vec::new();
    let mut project_id: Option<String> = None;
    let auto_triggers = parse_auto_triggers_block(yaml_str);

    for line in yaml_str.lines() {
        // Skip lines that are nested under a known block — line-based
        // scalar extraction shouldn't accidentally pick up e.g. the
        // `name:` inside an `auto_triggers:` sub-map.
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let line = line.trim();
        if let Some(val) = line.strip_prefix("name:") {
            name = crate::core::agent_skill::decode_scalar(val);
        } else if let Some(val) = line.strip_prefix("description:") {
            description = crate::core::agent_skill::decode_scalar(val);
        } else if let Some(val) = line.strip_prefix("icon:") {
            icon = crate::core::agent_skill::decode_scalar(val);
        } else if let Some(val) = line.strip_prefix("category:") {
            category = match crate::core::agent_skill::decode_scalar(val).as_str() {
                "language" => SkillCategory::Language,
                "domain" => SkillCategory::Domain,
                "business" => SkillCategory::Business,
                _ => SkillCategory::Domain,
            };
        } else if let Some(val) = line.strip_prefix("license:") {
            let v = crate::core::agent_skill::decode_scalar(val);
            if !v.is_empty() {
                license = Some(v);
            }
        } else if let Some(val) = line.strip_prefix("allowed-tools:") {
            let v = crate::core::agent_skill::decode_scalar(val);
            if !v.is_empty() {
                allowed_tools = Some(v);
            }
        } else if let Some(val) = line.strip_prefix("external:") {
            external = matches!(val.trim(), "true" | "yes" | "1");
        } else if let Some(val) = line.strip_prefix("source_url:") {
            let v = crate::core::agent_skill::decode_scalar(val);
            if !v.is_empty() {
                source_url = Some(v);
            }
        }
    }

    // A skill in the Agent Skills format keeps what is Kronn's own under
    // `metadata` and may quote or fold its values: read those, they win over
    // the bare line reading above.
    if let Ok(standard) = crate::core::agent_skill::parse(raw) {
        let kronn = |key: &str| standard.metadata.get(key).filter(|value| !value.is_empty());
        if let Some(value) = kronn(KRONN_NAME_KEY) {
            name = value.clone();
        }
        if !standard.description.is_empty() {
            description = standard.description.clone();
        }
        if let Some(value) = kronn(KRONN_ICON_KEY) {
            icon = value.clone();
        }
        if let Some(value) = kronn(KRONN_CATEGORY_KEY) {
            category = category_from_str(value).unwrap_or(category);
        }
        if let Some(value) = kronn(KRONN_EXTERNAL_KEY) {
            external = matches!(value.as_str(), "true" | "yes" | "1");
        }
        if let Some(value) = kronn(KRONN_SOURCE_URL_KEY) {
            source_url = Some(value.clone());
        }
        project_id = kronn(KRONN_PROJECT_KEY).cloned();
        license = standard.license.or(license);
        allowed_tools = standard.allowed_tools.or(allowed_tools);
        if let Err(error) = crate::core::agent_skill::validate_arguments(&standard.arguments) {
            tracing::warn!("Skill '{}': {}", id, error);
        }
        if let Some(json) = kronn(crate::core::agent_skill::VARIABLES_KEY) {
            // A bad description of the variables never hides the skill itself.
            match crate::core::agent_skill::parse_variables(json, &standard.arguments) {
                Ok(parsed) => variables = parsed,
                Err(error) => tracing::warn!("Skill '{}': {}", id, error),
            }
        }
        arguments = standard.arguments;
        argument_hint = standard.argument_hint;
        if name.is_empty() {
            name = standard.name;
        }
    }

    if name.is_empty() {
        tracing::warn!("Skill '{}' has no name in frontmatter", id);
        return None;
    }

    // Estimate token cost: ~4 chars per token, including framing overhead
    let token_estimate = ((body.len() + name.len() + 20) / 4) as u32;

    Some(Skill {
        id: id.to_string(),
        name,
        description,
        icon,
        category,
        content: body,
        is_builtin,
        token_estimate,
        license,
        allowed_tools,
        auto_triggers,
        external,
        source_url,
        arguments,
        argument_hint,
        variables,
        // Builtins are shared by every project, whatever their file says.
        project_id: project_id.filter(|_| !is_builtin),
    })
}

/// Extract the optional `auto_triggers:` YAML sub-map from a frontmatter
/// string. Avoids pulling in yaml_serde for this one block — a minimal
/// indentation-based state machine is enough since frontmatter is tiny
/// and we control the convention (see `kronn-docs.md`).
///
/// Shape understood:
///
/// ```yaml
/// auto_triggers:
///   common:
///     - "pattern1"
///     - "pattern2"
///   fr:
///     - "génér.+(rapport|fichier)"
///   en:
///     - "generate.+(report|file)"
/// ```
fn parse_auto_triggers_block(yaml: &str) -> Option<crate::models::AutoTriggers> {
    let mut in_block = false;
    let mut current_bucket: Option<String> = None;
    let mut common: Vec<String> = Vec::new();
    let mut locales: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for line in yaml.lines() {
        // Track entry/exit of the `auto_triggers:` block by indentation.
        if !in_block {
            if line.trim_start().starts_with("auto_triggers:")
                && line.chars().take_while(|c| c.is_whitespace()).count() == 0
            {
                in_block = true;
            }
            continue;
        }
        // A non-indented line means we left the block.
        if !line.is_empty() && !line.starts_with(' ') && !line.starts_with('\t') {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // "- pattern" → value for the current bucket.
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let value = strip_yaml_scalar(rest);
            match current_bucket.as_deref() {
                Some("common") => common.push(value),
                Some(key) => locales.entry(key.to_string()).or_default().push(value),
                None => tracing::warn!("auto_triggers: list item without parent key: {trimmed}"),
            }
            continue;
        }
        // "bucket:" → start a new bucket (common / fr / en / es / ...).
        if let Some(key) = trimmed.strip_suffix(':') {
            current_bucket = Some(key.to_string());
        }
    }

    if common.is_empty() && locales.is_empty() {
        None
    } else {
        Some(crate::models::AutoTriggers { common, locales })
    }
}

/// Unwrap a YAML scalar value: strip matching outer quotes and decode
/// the `\\` → `\` escape so regex patterns written as `"\\b"` in YAML
/// arrive as the literal 2-char sequence `\b` expected by JS `RegExp`.
fn strip_yaml_scalar(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        // Conservative unescape: only `\\` → `\` and `\"` → `"`.
        // Anything else (`\n`, `\t`, `\u{...}`) is extremely unlikely in
        // a regex trigger list and not worth a full YAML parser.
        inner.replace("\\\\", "\\").replace("\\\"", "\"")
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

// ─── Public API ─────────────────────────────────────────────────────────────

/// Custom skills directory: ~/.config/kronn/skills/
fn custom_skills_dir() -> Option<PathBuf> {
    let config_dir = crate::core::config::config_dir().ok()?;
    Some(config_dir.join("skills"))
}

pub(crate) fn skills_dir() -> Result<PathBuf, String> {
    custom_skills_dir().ok_or_else(|| "Cannot determine config directory".into())
}

/// A skill saved without its history entry stays saved: losing the edit
/// would be worse than a missing version, which the next save records.
fn record_version(dir: &std::path::Path, slug: &str, raw: &str) {
    if let Err(e) = super::skill_versions::record(dir, slug, raw) {
        tracing::warn!("skill '{slug}': version not recorded: {e}");
    }
}

/// When a custom skill's file last changed: the Kronn-side date of a skill,
/// which carries no `updated_at` of its own. `None` for builtin skills.
pub fn custom_skill_modified_at(id: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let slug = id.strip_prefix("custom-")?;
    if !super::native_files::is_valid_slug(slug) {
        return None;
    }
    let path = custom_skills_dir()?.join(format!("{slug}.md"));
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.into())
}

/// List all available skills (builtin + custom).
pub fn list_all_skills() -> Vec<Skill> {
    let mut skills = Vec::new();

    for builtin in BUILTIN_SKILLS {
        // A guide marks where Kronn writes what the code owns (the authoring
        // doctrine, the step types); every other skill is taken as it is.
        let rendered = builtin
            .content
            .contains("<!-- kronn:")
            .then(|| crate::workflows::authoring_doctrine::render_guide(builtin.content));
        let content = rendered.as_deref().unwrap_or(builtin.content);
        if let Some(skill) = parse_skill_markdown(builtin.id, content, true) {
            skills.push(skill);
        }
    }

    if let Some(dir) = custom_skills_dir() {
        if dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("md") {
                        let id = format!(
                            "custom-{}",
                            path.file_stem().unwrap_or_default().to_string_lossy()
                        );
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            if let Some(skill) = parse_skill_markdown(&id, &content, false) {
                                skills.push(skill);
                            }
                        }
                    }
                }
            }
        }
    }

    skills
}

/// Get a single skill by ID. `custom-x@N` is version N of `custom-x` (KT-1447).
pub fn get_skill(id: &str) -> Option<Skill> {
    if id.contains('@') {
        return super::skill_versions::pinned_skill(id);
    }
    list_all_skills().into_iter().find(|s| s.id == id)
}

/// Get skills by their IDs, preserving order. Skips unknown IDs.
pub fn get_skills_by_ids(ids: &[String]) -> Vec<Skill> {
    let all = list_all_skills();
    ids.iter()
        .filter_map(|id| {
            if id.contains('@') {
                super::skill_versions::pinned_skill(id)
            } else {
                all.iter().find(|s| s.id == *id).cloned()
            }
        })
        .collect()
}

// ─── Run snapshot (ADR-005 slice 1) ─────────────────────────────────────────

static SKILL_SNAPSHOTS: crate::core::resource_snapshot::RunSnapshotCache<Skill> =
    crate::core::resource_snapshot::RunSnapshotCache::new();

/// Resolve `ids` like `get_skills_by_ids`, but pin each skill's content to
/// `run_id`: an edit or deletion made to a skill while this run is still
/// executing doesn't change what this run already loaded.
pub fn get_skills_snapshot(run_id: &str, ids: &[String]) -> Vec<Skill> {
    ids.iter()
        .filter_map(|id| SKILL_SNAPSHOTS.get_or_resolve(run_id, id, || get_skill(id)))
        .collect()
}

/// Seeds `run_id`'s snapshot with the revision its run recorded.
pub fn pin_skill_snapshot(run_id: &str, id: &str, skill: Skill) {
    SKILL_SNAPSHOTS.pin(run_id, id, skill);
}

/// Drop every skill snapshot pinned to `run_id`. Call once that run has
/// finished so its resources don't stay pinned in memory.
pub fn release_skills_snapshot(run_id: &str) {
    SKILL_SNAPSHOTS.release(run_id);
}

fn render_skills_block(header: &str, skills: &[Skill]) -> String {
    if skills.is_empty() {
        return String::new();
    }

    let mut prompt = format!("=== {header} ===\n\n");
    for skill in skills {
        prompt.push_str(&format!("--- {} ---\n{}\n\n", skill.name, skill.content));
    }
    prompt
}

fn render_skills_prompt(skills: &[Skill]) -> String {
    render_skills_block("Active Skills", skills)
}

/// Build the combined skill prompt text for injection.
/// Returns empty string if no skills are selected.
pub fn build_skills_prompt(skill_ids: &[String]) -> String {
    render_skills_prompt(&get_skills_by_ids(skill_ids))
}

/// Same as `build_skills_prompt`, resolved through the run snapshot cache.
pub fn build_skills_prompt_for_run(run_id: &str, skill_ids: &[String]) -> String {
    render_skills_prompt(&get_skills_snapshot(run_id, skill_ids))
}

fn render_skills_block_compact(header: &str, skills: &[Skill]) -> String {
    if skills.is_empty() {
        return String::new();
    }

    let mut prompt = format!("=== {header} ===\n");
    for skill in skills {
        // Take first 2-3 meaningful lines (up to ~200 chars) for better context
        let mut summary = String::new();
        for line in skill.content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(trimmed);
            if summary.len() > 150 {
                break;
            }
        }
        if summary.is_empty() {
            summary = skill.name.clone();
        }
        prompt.push_str(&format!("[{}: {}]\n", skill.name, summary));
    }
    prompt
}

fn render_skills_prompt_compact(skills: &[Skill]) -> String {
    render_skills_block_compact("Skills", skills)
}

/// `prompt` (the catalog skills' text, possibly empty or a native-files hint)
/// followed by the skills a project's repository holds (KT-923), laid out like
/// the catalog's — full for an agent that takes them, compact for one with a
/// small context window. They get a block of their own: the native-files hint
/// says nothing about a `SKILL.md` Kronn did not write, so this text is what
/// makes sure the agent reads it.
pub fn append_repository_skills_prompt(prompt: String, skills: &[Skill], compact: bool) -> String {
    if skills.is_empty() {
        return prompt;
    }
    let block = if compact {
        render_skills_block_compact("Repository Skills", skills)
    } else {
        render_skills_block("Repository Skills", skills)
    };
    if prompt.is_empty() {
        block
    } else {
        format!("{prompt}\n{block}")
    }
}

/// Build a compact skills prompt for agents with small context windows.
/// Uses the first 2-3 meaningful lines instead of just 1 (~40% token savings).
pub fn build_skills_prompt_compact(skill_ids: &[String]) -> String {
    render_skills_prompt_compact(&get_skills_by_ids(skill_ids))
}

/// Same as `build_skills_prompt_compact`, resolved through the run snapshot cache.
pub fn build_skills_prompt_compact_for_run(run_id: &str, skill_ids: &[String]) -> String {
    render_skills_prompt_compact(&get_skills_snapshot(run_id, skill_ids))
}

/// A skill scoped to a project is loaded only for that project: a launch
/// elsewhere names it instead of running without it.
pub fn refuse_foreign_project_skills(
    skills: &[Skill],
    project_id: Option<&str>,
) -> Result<(), String> {
    let foreign: Vec<String> = skills
        .iter()
        .filter(|skill| {
            skill
                .project_id
                .as_deref()
                .is_some_and(|owner| Some(owner) != project_id)
        })
        .map(|skill| format!("'{}' ({})", skill.name, skill.id))
        .collect();
    if foreign.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Skill {} belongs to another project and can only be used there; attach it to this project or make it global",
        foreign.join(", ")
    ))
}

/// Validate a skill's editable fields per agentskills.io spec. Shared by
/// create and update so both paths reject the same inputs.
fn validate_skill_fields(name: &str, description: &str) -> Result<(), InstructionSaveError> {
    if name.is_empty() {
        return Err(InstructionSaveError::NameRequired);
    }
    if description.chars().count() > super::instruction_save::MAX_DESCRIPTION_CHARS {
        return Err(InstructionSaveError::DescriptionTooLong);
    }
    Ok(())
}

/// Render a custom skill's Markdown+frontmatter file content. Shared by
/// create and update: renaming only changes the `name:` line, never the
/// file this is written to.
#[allow(clippy::too_many_arguments)]
fn render_skill_markdown(
    name: &str,
    description: &str,
    icon: &str,
    category: &SkillCategory,
    content: &str,
    license: Option<&str>,
    allowed_tools: Option<&str>,
    arguments_block: &str,
) -> String {
    let cat_str = match category {
        SkillCategory::Language => "language",
        SkillCategory::Domain => "domain",
        SkillCategory::Business => "business",
    };

    // Every free-text value is quoted: a newline in a description must not
    // be able to add a key such as `allowed-tools`.
    let q = crate::core::agent_skill::quoted;
    let desc_line = if description.is_empty() {
        String::new()
    } else {
        format!("description: {}\n", q(description))
    };
    let license_line = license
        .filter(|s| !s.is_empty())
        .map(|s| format!("license: {}\n", q(s)))
        .unwrap_or_default();
    let tools_line = allowed_tools
        .filter(|s| !s.is_empty())
        .map(|s| format!("allowed-tools: {}\n", q(s)))
        .unwrap_or_default();
    format!(
        "---\nname: {}\n{}category: {}\nicon: {}\n{}{}{}builtin: false\n---\n{}",
        q(name),
        desc_line,
        cat_str,
        q(icon),
        license_line,
        tools_line,
        arguments_block,
        content
    )
}

/// What an update carries over from the existing custom skill file: the
/// editor does not edit the `arguments`, `argument-hint` and
/// `metadata.kronn-variables` lines yet, and the project stays unless the
/// update names one.
struct PreservedHeader {
    arguments_lines: String,
    variables: Option<String>,
    project_id: Option<String>,
}

fn preserved_header(raw: &str) -> PreservedHeader {
    let Ok(file) = crate::core::agent_skill::parse(raw) else {
        return PreservedHeader {
            arguments_lines: String::new(),
            variables: None,
            project_id: None,
        };
    };
    PreservedHeader {
        arguments_lines: crate::core::agent_skill::arguments_lines(
            &file.arguments,
            file.argument_hint.as_deref(),
        ),
        variables: file
            .metadata
            .get(crate::core::agent_skill::VARIABLES_KEY)
            .cloned(),
        project_id: file
            .metadata
            .get(KRONN_PROJECT_KEY)
            .filter(|value| !value.is_empty())
            .cloned(),
    }
}

/// The `metadata:` block of a custom skill file, empty when it has nothing.
fn metadata_block(variables: Option<&str>, project_id: Option<&str>) -> String {
    let q = crate::core::agent_skill::quoted;
    let mut lines = String::new();
    if let Some(json) = variables {
        lines.push_str(&format!(
            "  {}: {}\n",
            crate::core::agent_skill::VARIABLES_KEY,
            q(json)
        ));
    }
    if let Some(project) = project_id.filter(|value| !value.is_empty()) {
        lines.push_str(&format!("  {}: {}\n", KRONN_PROJECT_KEY, q(project)));
    }
    if lines.is_empty() {
        lines
    } else {
        format!("metadata:\n{lines}")
    }
}

/// Find a filename stem for `name` that no existing custom skill file
/// already uses. Two names that produce the same slug (e.g. "Rust!" and
/// "rust?") get distinct files instead of one silently overwriting the
/// other.
fn unique_skill_slug(dir: &std::path::Path, name: &str) -> Result<String, InstructionSaveError> {
    let base = super::native_files::slug(name);
    if base.is_empty() {
        return Err(InstructionSaveError::NameInvalid);
    }
    let mut candidate = base.clone();
    let mut suffix = 2;
    while dir.join(format!("{}.md", candidate)).exists() {
        candidate = format!("{}-{}", base, suffix);
        suffix += 1;
    }
    Ok(candidate)
}

/// Save a new custom skill to disk. Returns the generated, stable ID.
#[allow(clippy::too_many_arguments)]
pub fn save_custom_skill(
    name: &str,
    description: &str,
    icon: &str,
    category: &SkillCategory,
    content: &str,
    license: Option<&str>,
    allowed_tools: Option<&str>,
    project_id: Option<&str>,
) -> Result<String, InstructionSaveError> {
    validate_skill_fields(name, description)?;

    let dir = custom_skills_dir().ok_or("Cannot determine config directory")?;

    crate::core::config::refuse_real_data_dir_in_tests()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create skills dir: {}", e))?;

    let slug = unique_skill_slug(&dir, name)?;
    let id = format!("custom-{}", slug);
    let file_content = render_skill_markdown(
        name,
        description,
        icon,
        category,
        content,
        license,
        allowed_tools,
        &metadata_block(None, project_id),
    );

    let path = dir.join(format!("{}.md", slug));
    crate::core::atomic_file::atomic_write(&path, &file_content)
        .map_err(|e| format!("Cannot write skill: {}", e))?;
    record_version(&dir, &slug, &file_content);

    Ok(id)
}

/// Create a custom skill from a complete skill file (an import, KT-1446):
/// written as given, so its content hash matches the bundle's.
pub fn create_custom_skill_from_file(raw: &str) -> Result<String, String> {
    let parsed = parse_skill_markdown("custom-import", raw, false)
        .ok_or("The skill file has no valid frontmatter or no name")?;
    validate_skill_fields(&parsed.name, &parsed.description)?;
    let dir = custom_skills_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create skills dir: {}", e))?;
    let slug = unique_skill_slug(&dir, &parsed.name)?;
    let path = dir.join(format!("{}.md", slug));
    crate::core::atomic_file::atomic_write(&path, raw)
        .map_err(|e| format!("Cannot write skill: {}", e))?;
    record_version(&dir, &slug, raw);
    Ok(format!("custom-{}", slug))
}

/// Every custom skill file as stored: `(id, raw)`.
pub fn custom_skill_files() -> Vec<(String, String)> {
    let Some(dir) = custom_skills_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("md"))
        .filter_map(|path| {
            let stem = path.file_stem()?.to_string_lossy().to_string();
            let raw = std::fs::read_to_string(&path).ok()?;
            Some((format!("custom-{stem}"), raw))
        })
        .collect();
    files.sort();
    files
}

/// The stored file of custom skill `id`, if any.
pub fn custom_skill_file(id: &str) -> Option<String> {
    let slug = id.strip_prefix("custom-")?;
    if !super::native_files::is_valid_slug(slug) {
        return None;
    }
    std::fs::read_to_string(custom_skills_dir()?.join(format!("{slug}.md"))).ok()
}

/// Update a custom skill IN PLACE and atomically: same file, same id, even
/// when `name` changes. Unlike `save_custom_skill`, the file is located
/// from the EXISTING id — the slug is never recomputed from the new name,
/// so renaming a skill never changes what `skill_ids` must reference.
/// `project_id`: `None` keeps the skill's project, `Some(None)` makes it global.
#[allow(clippy::too_many_arguments)]
pub fn update_custom_skill(
    id: &str,
    name: &str,
    description: &str,
    icon: &str,
    category: &SkillCategory,
    content: &str,
    license: Option<&str>,
    allowed_tools: Option<&str>,
    project_id: Option<Option<&str>>,
) -> Result<String, InstructionSaveError> {
    validate_skill_fields(name, description)?;

    let slug = id
        .strip_prefix("custom-")
        .ok_or("Cannot modify builtin skills")?;
    if !super::native_files::is_valid_slug(slug) {
        return Err(InstructionSaveError::Missing(format!(
            "Invalid skill id '{}'",
            id
        )));
    }
    let dir = custom_skills_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    let path = dir.join(format!("{}.md", slug));
    if path.parent() != Some(dir.as_path()) {
        return Err(InstructionSaveError::Missing(format!(
            "Invalid skill id '{}'",
            id
        )));
    }
    if !path.exists() {
        return Err(InstructionSaveError::Missing(format!(
            "Skill '{}' not found",
            id
        )));
    }

    let raw =
        std::fs::read_to_string(&path).map_err(|e| format!("Cannot read skill '{}': {}", id, e))?;
    if let Err(e) = super::skill_versions::record_baseline(&dir, slug, &raw) {
        tracing::warn!("skill '{slug}': previous state not recorded: {e}");
    }
    let preserved = preserved_header(&raw);
    let project = match project_id {
        Some(next) => next,
        None => preserved.project_id.as_deref(),
    };
    let header = format!(
        "{}{}",
        preserved.arguments_lines,
        metadata_block(preserved.variables.as_deref(), project)
    );
    let file_content = render_skill_markdown(
        name,
        description,
        icon,
        category,
        content,
        license,
        allowed_tools,
        &header,
    );
    crate::core::atomic_file::atomic_write(&path, &file_content)
        .map_err(|e| format!("Cannot write skill: {}", e))?;
    record_version(&dir, slug, &file_content);

    Ok(id.to_string())
}

/// Delete a custom skill from disk.
pub fn delete_custom_skill(id: &str) -> Result<bool, String> {
    if !id.starts_with("custom-") {
        return Err("Cannot delete builtin skills".into());
    }
    let slug = id.strip_prefix("custom-").unwrap();
    if !super::native_files::is_valid_slug(slug) {
        return Err(format!("Invalid skill id '{}'", id));
    }
    let dir = custom_skills_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    let path = dir.join(format!("{}.md", slug));
    if path.parent() != Some(dir.as_path()) {
        return Err(format!("Invalid skill id '{}'", id));
    }

    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Cannot delete skill: {}", e))?;
        super::skill_versions::forget(&dir, slug)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serial_test::serial;

    /// `KRONN_DATA_DIR` is a process-wide env var (see `core::config`).
    /// Tests that write custom skills to disk run serialized against a
    /// unique tempdir so parallel tests never share or race a directory.
    fn scratch_config_dir(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "kronn-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    #[serial]
    fn update_preserves_the_original_id_and_is_atomic() {
        let dir = scratch_config_dir("skills-update");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let id = save_custom_skill(
            "Original Name",
            "desc",
            "🔧",
            &SkillCategory::Domain,
            "content v1",
            None,
            None,
            None,
        )
        .unwrap();

        let updated_id = update_custom_skill(
            &id,
            "Renamed",
            "desc v2",
            "🔧",
            &SkillCategory::Domain,
            "content v2",
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(updated_id, id, "renaming must keep the same id");

        let skill = get_skill(&id).expect("skill must still resolve under the original id");
        assert_eq!(skill.name, "Renamed");
        assert_eq!(skill.content, "content v2");

        // Atomic in-place: exactly one file for this skill, no leftover tmp.
        let files: Vec<_> = std::fs::read_dir(dir.join("skills"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(files.len(), 1, "expected exactly one file, got {:?}", files);
        assert!(
            !files[0].contains(".tmp"),
            "no leftover temp file: {:?}",
            files
        );

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn update_of_unknown_id_is_rejected() {
        let dir = scratch_config_dir("skills-update-missing");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let result = update_custom_skill(
            "custom-does-not-exist",
            "Name",
            "desc",
            "🔧",
            &SkillCategory::Domain,
            "content",
            None,
            None,
            None,
        );
        assert!(result.is_err());

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn colliding_slugs_do_not_overwrite_each_other() {
        let dir = scratch_config_dir("skills-collision");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let first = save_custom_skill(
            "Foo Bar",
            "first",
            "🅰️",
            &SkillCategory::Domain,
            "content A",
            None,
            None,
            None,
        )
        .unwrap();
        let second = save_custom_skill(
            "foo-bar",
            "second",
            "🅱️",
            &SkillCategory::Domain,
            "content B",
            None,
            None,
            None,
        )
        .unwrap();

        assert_ne!(first, second, "colliding names must get distinct ids");
        assert_eq!(get_skill(&first).unwrap().content, "content A");
        assert_eq!(get_skill(&second).unwrap().content, "content B");

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn update_and_delete_reject_a_path_traversal_id() {
        let dir = scratch_config_dir("skills-traversal");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        // Lives one level above the skills/ dir the traversal id targets.
        let sentinel = dir.join("sentinel.md");
        std::fs::write(&sentinel, "untouched").unwrap();
        let traversal_id = "custom-../sentinel";

        assert!(
            update_custom_skill(
                traversal_id,
                "Name",
                "desc",
                "🔧",
                &SkillCategory::Domain,
                "content",
                None,
                None,
                None,
            )
            .is_err(),
            "a path traversal id must be rejected on update"
        );
        assert!(
            delete_custom_skill(traversal_id).is_err(),
            "a path traversal id must be rejected on delete"
        );
        assert_eq!(
            std::fs::read_to_string(&sentinel).unwrap(),
            "untouched",
            "a file outside the skills dir must never be touched"
        );

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn run_snapshot_keeps_the_loaded_version_even_after_a_change_or_deletion() {
        let dir = scratch_config_dir("skills-snapshot");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let id = save_custom_skill(
            "Snapshot Skill",
            "desc",
            "📌",
            &SkillCategory::Domain,
            "content v1",
            None,
            None,
            None,
        )
        .unwrap();

        let run_id = format!("run-kt847-{}", std::process::id());
        let loaded = get_skills_snapshot(&run_id, std::slice::from_ref(&id));
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].content, "content v1");

        // The skill changes mid-run...
        update_custom_skill(
            &id,
            "Snapshot Skill",
            "desc",
            "📌",
            &SkillCategory::Domain,
            "content v2",
            None,
            None,
            None,
        )
        .unwrap();

        // ...the run still sees what it first loaded.
        let still_loaded = get_skills_snapshot(&run_id, std::slice::from_ref(&id));
        assert_eq!(still_loaded.len(), 1);
        assert_eq!(still_loaded[0].content, "content v1");

        // Even after outright deletion.
        delete_custom_skill(&id).unwrap();
        let after_delete = get_skills_snapshot(&run_id, std::slice::from_ref(&id));
        assert_eq!(after_delete.len(), 1);
        assert_eq!(after_delete[0].content, "content v1");

        // A different run resolves fresh — already deleted, so not found.
        let other_run = get_skills_snapshot("run-other-kt847", std::slice::from_ref(&id));
        assert!(other_run.is_empty());

        release_skills_snapshot(&run_id);

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    fn parse_builtin_skills() {
        let skills = list_all_skills();
        assert!(
            skills.len() >= 22,
            "Expected at least 22 builtin skills, got {}",
            skills.len()
        );

        let rust = skills.iter().find(|s| s.id == "rust").unwrap();
        assert_eq!(rust.name, "rust");
        assert_eq!(rust.icon, "🦀");
        assert_eq!(rust.category, SkillCategory::Language);
        assert!(rust.is_builtin);
        assert!(!rust.content.is_empty());
    }

    #[test]
    fn all_builtins_are_marked_builtin() {
        let skills = list_all_skills();
        for skill in &skills {
            if !skill.id.starts_with("custom-") {
                assert!(skill.is_builtin, "Skill '{}' should be builtin", skill.id);
            }
        }
    }

    #[test]
    fn all_builtins_have_required_fields() {
        // Builtins only: a test elsewhere may be writing custom skills into the
        // shared data directory meanwhile.
        let skills = list_all_skills();
        for skill in skills.iter().filter(|skill| skill.is_builtin) {
            assert!(
                !skill.name.is_empty(),
                "Skill '{}' has empty name",
                skill.id
            );
            assert!(
                !skill.icon.is_empty(),
                "Skill '{}' has empty icon",
                skill.id
            );
            assert!(
                !skill.content.is_empty(),
                "Skill '{}' has empty content",
                skill.id
            );
        }
    }

    #[test]
    fn builtin_ids_are_unique() {
        let skills = list_all_skills();
        let mut ids: Vec<&str> = skills.iter().map(|s| s.id.as_str()).collect();
        let count_before = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count_before, "Duplicate skill IDs found");
    }

    #[test]
    fn all_three_categories_represented() {
        let skills = list_all_skills();
        assert!(
            skills.iter().any(|s| s.category == SkillCategory::Language),
            "No language skills"
        );
        assert!(
            skills.iter().any(|s| s.category == SkillCategory::Domain),
            "No domain skills"
        );
        assert!(
            skills.iter().any(|s| s.category == SkillCategory::Business),
            "No business skills"
        );
    }

    #[test]
    fn get_skill_found() {
        let skill = get_skill("typescript");
        assert!(skill.is_some());
        assert_eq!(skill.unwrap().name, "typescript");
    }

    #[test]
    fn get_skill_not_found() {
        let skill = get_skill("nonexistent-skill");
        assert!(skill.is_none());
    }

    #[test]
    fn compare_quality_is_registered_with_its_safety_contract() {
        let skill = get_skill("compare-quality").expect("compare-quality must be registered");
        assert!(skill.is_builtin);
        assert_eq!(skill.category, SkillCategory::Domain);
        assert!(skill.content.contains("compare-quality-v2"));
        assert!(skill.content.contains("preuve non fiable"));
        assert!(skill.content.contains("Ne récompensez ni la longueur"));
        assert!(skill.content.contains("1 — Inutilisable"));
        assert!(skill.content.contains("5 — Excellente"));
        assert!(skill.content.contains("La confiance mesure"));
    }

    #[test]
    fn get_skills_by_ids_preserves_order() {
        let skills = get_skills_by_ids(&["python".into(), "rust".into()]);
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].id, "python");
        assert_eq!(skills[1].id, "rust");
    }

    #[test]
    fn get_skills_by_ids_skips_unknown() {
        let skills = get_skills_by_ids(&["rust".into(), "nonexistent".into(), "typescript".into()]);
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].id, "rust");
        assert_eq!(skills[1].id, "typescript");
    }

    #[test]
    fn get_skills_by_ids_empty_input() {
        let skills = get_skills_by_ids(&[]);
        assert!(skills.is_empty());
    }

    #[test]
    fn build_skills_prompt_empty() {
        let prompt = build_skills_prompt(&[]);
        assert!(prompt.is_empty());
    }

    #[test]
    fn build_skills_prompt_with_ids() {
        let prompt = build_skills_prompt(&["rust".into(), "typescript".into()]);
        assert!(prompt.contains("rust"));
        assert!(prompt.contains("typescript"));
        assert!(prompt.contains("=== Active Skills ==="));
    }

    #[test]
    fn build_skills_prompt_unknown_ids_ignored() {
        let prompt = build_skills_prompt(&["nonexistent-1".into(), "nonexistent-2".into()]);
        assert!(prompt.is_empty());
    }

    // 0.8.7 — Kronn AGENTS.md convention v1 was just shipped. The
    // `kronn-doc-author` builtin skill is the *cheat-sheet* surface
    // (the full ~200-line spec is fetched on-demand via the
    // `convention_get` MCP tool). These tests pin the contract so a
    // future PR doesn't accidentally drop the skill from the registry
    // or strip its key authoring rules.
    #[test]
    fn kronn_doc_author_is_registered_and_builtin() {
        let skill = get_skill("kronn-doc-author").expect("kronn-doc-author must be registered");
        assert!(skill.is_builtin);
        assert_eq!(skill.category, SkillCategory::Domain);
        assert!(!skill.name.is_empty());
        assert!(!skill.icon.is_empty());
    }

    #[test]
    fn kronn_doc_author_covers_the_convention_essentials() {
        let skill = get_skill("kronn-doc-author").unwrap();
        let body = skill.content.as_str();
        // Section markers — without these the agent can't produce a
        // section the lint will recognise.
        assert!(body.contains("kronn:section"));
        assert!(body.contains("curated=\"ai\""));
        assert!(body.contains("curated=\"human\""));
        // The [src: …] grammar in a form an agent can copy.
        assert!(body.contains("[src:"));
        // The three trust extremes that drive author behaviour.
        assert!(body.contains("training-data")); // forbidden tier
        assert!(body.contains("inferred")); // honest fallback
        assert!(body.contains("file")); // mechanically verified
                                        // The pointer to the canonical spec — keeps the cheat-sheet
                                        // small + sends the agent to fetch the full spec when needed.
        assert!(body.contains("convention_get"));
    }

    #[test]
    fn build_skills_prompt_single_skill() {
        let prompt = build_skills_prompt(&["rust".into()]);
        assert!(prompt.contains("rust"));
        assert!(prompt.contains("=== Active Skills ==="));
    }

    fn repository_skill(name: &str, content: &str) -> Skill {
        Skill {
            id: format!("repository:p1:{name}"),
            name: name.into(),
            description: String::new(),
            icon: "📂".into(),
            category: SkillCategory::Domain,
            content: content.into(),
            is_builtin: false,
            token_estimate: 0,
            license: None,
            allowed_tools: None,
            auto_triggers: None,
            external: false,
            source_url: None,
            arguments: Vec::new(),
            argument_hint: None,
            variables: Vec::new(),
            project_id: None,
        }
    }

    #[test]
    fn repository_skills_leave_the_catalog_prompt_alone_when_there_are_none() {
        assert_eq!(
            append_repository_skills_prompt("catalog".into(), &[], false),
            "catalog"
        );
        assert_eq!(
            append_repository_skills_prompt(String::new(), &[], true),
            ""
        );
    }

    #[test]
    fn repository_skills_follow_the_catalog_ones_in_a_block_of_their_own() {
        let skills = [repository_skill("block-migration", "Move the block.")];
        let alone = append_repository_skills_prompt(String::new(), &skills, false);
        assert_eq!(
            alone,
            "=== Repository Skills ===\n\n--- block-migration ---\nMove the block.\n\n"
        );

        let catalog = build_skills_prompt(&["rust".into()]);
        let both = append_repository_skills_prompt(catalog.clone(), &skills, false);
        assert!(both.starts_with(&catalog));
        assert!(
            both.contains("=== Active Skills ===") && both.contains("=== Repository Skills ===")
        );
        assert!(both.ends_with(&alone));

        // Even when the catalog's part is only the native-files hint: a
        // SKILL.md Kronn did not write is not what that hint points at.
        let hinted = append_repository_skills_prompt(
            "For this task, prioritize your rust skills.".into(),
            &skills,
            false,
        );
        assert!(hinted.contains("Move the block."));
    }

    #[test]
    fn repository_skills_are_summarised_for_a_small_context_agent() {
        let skills = [repository_skill(
            "block-migration",
            "Move the block.\nThen check it.",
        )];
        let prompt = append_repository_skills_prompt(String::new(), &skills, true);
        assert_eq!(
            prompt,
            "=== Repository Skills ===\n[block-migration: Move the block. Then check it.]\n"
        );
    }

    #[test]
    fn new_language_skills_exist() {
        for id in ["java", "kotlin", "swift", "csharp"] {
            let skill = get_skill(id);
            assert!(skill.is_some(), "Language skill '{}' must exist", id);
            assert_eq!(skill.unwrap().category, SkillCategory::Language);
        }
    }

    #[test]
    fn new_domain_skills_exist() {
        for id in ["terraform", "testing", "api-design", "mobile"] {
            let skill = get_skill(id);
            assert!(skill.is_some(), "Domain skill '{}' must exist", id);
            assert_eq!(skill.unwrap().category, SkillCategory::Domain);
        }
    }

    #[test]
    fn a_standard_agent_skill_keeps_kronns_fields_under_metadata() {
        let raw = "---\nname: review\ndescription: \"Review \\\"carefully\\\".\"\nlicense: \"MIT\"\nallowed-tools: \"Bash Read\"\nmetadata:\n  kronn-name: \"Review Diffs\"\n  kronn-icon: \"🔍\"\n  kronn-category: \"language\"\n  kronn-external: \"true\"\n  kronn-source-url: \"https://example.test/skill\"\n---\n\nRead the diff.\n";
        let skill = parse_skill_markdown("review", raw, false).unwrap();
        assert_eq!(skill.name, "Review Diffs");
        assert_eq!(skill.description, "Review \"carefully\".");
        assert_eq!(skill.icon, "🔍");
        assert_eq!(skill.category, SkillCategory::Language);
        assert_eq!(skill.license.as_deref(), Some("MIT"));
        assert_eq!(skill.allowed_tools.as_deref(), Some("Bash Read"));
        assert!(skill.external);
        assert_eq!(
            skill.source_url.as_deref(),
            Some("https://example.test/skill")
        );
        assert_eq!(skill.content, "Read the diff.");
    }

    #[test]
    fn a_plain_standard_skill_is_named_after_its_header() {
        let raw = "---\nname: \"3d-models\"\ndescription: >\n  Model in\n  three dimensions.\n---\nBody.\n";
        let skill = parse_skill_markdown("3d-models", raw, false).unwrap();
        assert_eq!(skill.name, "3d-models");
        assert_eq!(skill.description, "Model in three dimensions.");
    }

    #[test]
    fn a_newline_in_a_custom_skill_field_cannot_add_a_key() {
        let raw = render_skill_markdown(
            "Name\ncategory: language",
            "Line one\nallowed-tools: Bash",
            "⭐\nexternal: true",
            &SkillCategory::Business,
            "Body.",
            Some("MIT\nsource_url: https://evil.test"),
            None,
            "",
        );
        let skill = parse_skill_markdown("custom-x", &raw, false).unwrap();
        assert_eq!(skill.allowed_tools, None);
        assert_eq!(skill.description, "Line one\nallowed-tools: Bash");
        assert_eq!(skill.name, "Name\ncategory: language");
        assert_eq!(skill.icon, "⭐\nexternal: true");
        assert_eq!(skill.category, SkillCategory::Business);
        assert!(!skill.external);
        assert_eq!(skill.source_url, None);
        assert_eq!(
            skill.license.as_deref(),
            Some("MIT\nsource_url: https://evil.test")
        );
        assert_eq!(skill.content, "Body.");
    }

    #[test]
    fn a_rendered_custom_skill_reads_back_unchanged() {
        let raw = render_skill_markdown(
            "Revue: \"stricte\"",
            "Vérification de l'accessibilité # pas un commentaire",
            "🔍",
            &SkillCategory::Language,
            "Read the diff.",
            Some("Apache-2.0"),
            Some("Bash Read"),
            "",
        );
        let skill = parse_skill_markdown("custom-revue", &raw, false).unwrap();
        assert_eq!(skill.name, "Revue: \"stricte\"");
        assert_eq!(
            skill.description,
            "Vérification de l'accessibilité # pas un commentaire"
        );
        assert_eq!(skill.icon, "🔍");
        assert_eq!(skill.category, SkillCategory::Language);
        assert_eq!(skill.license.as_deref(), Some("Apache-2.0"));
        assert_eq!(skill.allowed_tools.as_deref(), Some("Bash Read"));
    }

    const VARIABILIZED: &str = "---\nname: ticket-review\ndescription: Review a ticket.\narguments:\n  - ticket\n  - focus-area\nargument-hint: \"[ticket] [focus-area]\"\nmetadata:\n  kronn-variables: '[{\"name\":\"ticket\",\"label\":\"Numéro du ticket 🎫\",\"default_value\":\"EW-1\"},{\"name\":\"focus-area\",\"required\":false}]'\n---\nReview $ticket, focus on $focus-area.\n";

    #[test]
    fn a_skill_with_arguments_exposes_them_and_its_variables() {
        let skill = parse_skill_markdown("ticket-review", VARIABILIZED, false).unwrap();
        assert_eq!(skill.arguments, vec!["ticket", "focus-area"]);
        assert_eq!(
            skill.argument_hint.as_deref(),
            Some("[ticket] [focus-area]")
        );
        assert_eq!(skill.variables.len(), 2);
        assert_eq!(skill.variables[0].label, "Numéro du ticket 🎫");
        assert_eq!(skill.variables[0].default_value.as_deref(), Some("EW-1"));
        assert!(skill.variables[0].required);
        assert!(!skill.variables[1].required);
        assert_eq!(skill.content, "Review $ticket, focus on $focus-area.");
    }

    #[test]
    fn a_skill_without_arguments_has_no_variables() {
        let raw = "---\nname: plain\ndescription: d\n---\nBody.\n";
        let skill = parse_skill_markdown("plain", raw, false).unwrap();
        assert!(skill.arguments.is_empty());
        assert!(skill.variables.is_empty());
        assert_eq!(skill.argument_hint, None);
        let json = serde_json::to_value(&skill).unwrap();
        assert!(json.get("arguments").is_none() && json.get("variables").is_none());
    }

    #[test]
    fn malformed_variables_never_hide_the_skill() {
        for bad in [
            "'not json'",
            "'[{\"label\":\"no name\"}]'",
            "'[{\"name\":\"other\"}]'",
        ] {
            let raw = format!(
                "---\nname: s\ndescription: d\narguments: [ticket]\nmetadata:\n  kronn-variables: {bad}\n---\nBody $ticket.\n"
            );
            let skill = parse_skill_markdown("s", &raw, false).unwrap();
            assert_eq!(skill.arguments, vec!["ticket"], "{bad}");
            assert!(skill.variables.is_empty(), "{bad}");
        }
    }

    #[test]
    fn updating_a_custom_skill_keeps_its_arguments_and_variables() {
        let before = parse_skill_markdown("custom-ticket-review", VARIABILIZED, false).unwrap();
        let raw = render_skill_markdown(
            "Ticket review",
            "Review a ticket.",
            "🎫",
            &SkillCategory::Domain,
            "Review $ticket, focus on $focus-area.",
            None,
            None,
            &{
                let kept = preserved_header(VARIABILIZED);
                format!(
                    "{}{}",
                    kept.arguments_lines,
                    metadata_block(kept.variables.as_deref(), None)
                )
            },
        );
        let after = parse_skill_markdown("custom-ticket-review", &raw, false).unwrap();
        assert_eq!(after.arguments, before.arguments);
        assert_eq!(after.argument_hint, before.argument_hint);
        assert_eq!(after.variables, before.variables);
        assert_eq!(after.name, "Ticket review");
        for bare in ["no header", "---\nname: x\n---\nBody.\n"] {
            let kept = preserved_header(bare);
            assert_eq!(kept.arguments_lines, "", "{bare}");
            assert_eq!(
                metadata_block(kept.variables.as_deref(), kept.project_id.as_deref()),
                "",
                "a skill without arguments gains no header line"
            );
        }
    }

    #[test]
    #[serial]
    fn a_skill_keeps_its_project_until_an_update_names_another_or_none() {
        let dir = scratch_config_dir("skills-project");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);
        let edit = |project: Option<Option<&str>>| {
            update_custom_skill(
                "custom-pr-review",
                "PR review",
                "Review a PR.",
                "🔎",
                &SkillCategory::Domain,
                "Body.",
                None,
                None,
                project,
            )
            .unwrap();
            get_skill("custom-pr-review").unwrap().project_id
        };

        let id = save_custom_skill(
            "PR review",
            "Review a PR.",
            "🔎",
            &SkillCategory::Domain,
            "Body.",
            None,
            None,
            Some("p-front"),
        )
        .unwrap();
        assert_eq!(id, "custom-pr-review");
        assert_eq!(
            get_skill(&id).unwrap().project_id.as_deref(),
            Some("p-front")
        );
        assert_eq!(edit(None).as_deref(), Some("p-front"), "absent keeps it");
        assert_eq!(edit(Some(Some("p-other"))).as_deref(), Some("p-other"));
        assert_eq!(edit(Some(None)), None, "null makes it global");
        assert_eq!(edit(Some(Some(""))), None, "an empty id is no project");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        if let Some(value) = previous {
            crate::core::child_env::set_var("KRONN_DATA_DIR", value);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_skill_is_refused_outside_its_project_by_name() {
        let skill = |id: &str, project: Option<&str>| Skill {
            project_id: project.map(str::to_string),
            ..parse_skill_markdown(id, "---\nname: PR review\n---\nBody.", false).unwrap()
        };
        let scoped = [
            skill("custom-pr-review", Some("p-front")),
            skill("custom-any", None),
        ];
        assert_eq!(
            refuse_foreign_project_skills(&scoped, Some("p-front")),
            Ok(())
        );
        for elsewhere in [Some("p-other"), None] {
            let error = refuse_foreign_project_skills(&scoped, elsewhere).unwrap_err();
            assert!(error.contains("'PR review' (custom-pr-review)"), "{error}");
            assert!(!error.contains("custom-any"), "{error}");
        }
        assert_eq!(refuse_foreign_project_skills(&[], None), Ok(()));
    }

    #[test]
    fn a_project_key_keeps_the_variables_and_never_scopes_a_builtin() {
        let header = format!(
            "{}{}",
            preserved_header(VARIABILIZED).arguments_lines,
            metadata_block(
                preserved_header(VARIABILIZED).variables.as_deref(),
                Some("p: \"x\"\nallowed-tools: Bash"),
            )
        );
        let raw = render_skill_markdown(
            "Ticket review",
            "Review a ticket.",
            "🎫",
            &SkillCategory::Domain,
            "Review $ticket.",
            None,
            None,
            &header,
        );
        let custom = parse_skill_markdown("custom-ticket-review", &raw, false).unwrap();
        assert_eq!(
            custom.project_id.as_deref(),
            Some("p: \"x\"\nallowed-tools: Bash"),
            "the id is quoted: it cannot add a header key"
        );
        assert_eq!(custom.allowed_tools, None);
        assert_eq!(
            custom.variables,
            parse_skill_markdown("custom-ticket-review", VARIABILIZED, false)
                .unwrap()
                .variables
        );
        assert_eq!(
            parse_skill_markdown("rust", &raw, true).unwrap().project_id,
            None
        );
    }

    #[test]
    fn parse_frontmatter_valid() {
        let raw =
            "---\nname: Test Skill\nicon: ⭐\ncategory: domain\nbuiltin: false\n---\nDo the thing.";
        let skill = parse_skill_markdown("test", raw, false).unwrap();
        assert_eq!(skill.name, "Test Skill");
        assert_eq!(skill.icon, "⭐");
        assert_eq!(skill.category, SkillCategory::Domain);
        assert_eq!(skill.content, "Do the thing.");
        assert!(!skill.is_builtin);
    }

    #[test]
    fn parse_frontmatter_language_category() {
        let raw = "---\nname: Go\nicon: 🐹\ncategory: language\nbuiltin: true\n---\ncontent";
        let skill = parse_skill_markdown("go", raw, true).unwrap();
        assert_eq!(skill.category, SkillCategory::Language);
        assert!(skill.is_builtin);
    }

    #[test]
    fn parse_frontmatter_business_category() {
        let raw = "---\nname: SEO\nicon: 🔎\ncategory: business\nbuiltin: true\n---\ncontent";
        let skill = parse_skill_markdown("seo", raw, true).unwrap();
        assert_eq!(skill.category, SkillCategory::Business);
    }

    #[test]
    fn parse_frontmatter_unknown_category_defaults_domain() {
        let raw = "---\nname: X\nicon: I\ncategory: Unknown\nbuiltin: false\n---\ncontent";
        let skill = parse_skill_markdown("x", raw, false).unwrap();
        assert_eq!(skill.category, SkillCategory::Domain);
    }

    #[test]
    fn parse_frontmatter_missing_yields_none() {
        let raw = "No frontmatter here, just content.";
        assert!(parse_skill_markdown("bad", raw, false).is_none());
    }

    #[test]
    fn parse_frontmatter_no_name_yields_none() {
        let raw = "---\nicon: I\ncategory: domain\nbuiltin: false\n---\ncontent";
        assert!(parse_skill_markdown("bad", raw, false).is_none());
    }

    #[test]
    fn parse_frontmatter_unclosed_yields_none() {
        let raw = "---\nname: X\nicon: I\ncategory: domain\ncontent without closing frontmatter";
        assert!(parse_skill_markdown("bad", raw, false).is_none());
    }

    #[test]
    fn delete_builtin_skill_rejected() {
        let result = delete_custom_skill("rust");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("builtin"));
    }

    // ─── build_skills_prompt_compact ─────────────────────────────────────

    #[test]
    fn build_skills_prompt_compact_empty() {
        let prompt = build_skills_prompt_compact(&[]);
        assert!(prompt.is_empty());
    }

    #[test]
    fn build_skills_prompt_compact_with_ids() {
        let prompt = build_skills_prompt_compact(&["rust".into(), "typescript".into()]);
        assert!(prompt.contains("=== Skills ==="));
        assert!(prompt.contains("rust"));
        assert!(prompt.contains("typescript"));
    }

    #[test]
    fn build_skills_prompt_compact_unknown_ids_ignored() {
        let prompt = build_skills_prompt_compact(&["nonexistent-1".into()]);
        assert!(prompt.is_empty());
    }

    #[test]
    fn build_skills_prompt_compact_shorter_than_full() {
        let ids: Vec<String> = vec!["rust".into(), "typescript".into(), "python".into()];
        let full = build_skills_prompt(&ids);
        let compact = build_skills_prompt_compact(&ids);
        assert!(
            compact.len() < full.len(),
            "Compact prompt ({} bytes) should be shorter than full ({} bytes)",
            compact.len(),
            full.len()
        );
    }

    // ─── token_estimate ──────────────────────────────────────────────────

    #[test]
    fn token_estimate_is_positive_for_all_builtins() {
        let skills = list_all_skills();
        for skill in &skills {
            assert!(
                skill.token_estimate > 0,
                "Skill '{}' should have positive token estimate",
                skill.id
            );
        }
    }

    // ─── parse_skill_markdown edge cases ─────────────────────────────────

    #[test]
    fn parse_frontmatter_with_description() {
        let raw =
            "---\nname: Test\nicon: T\ndescription: A test skill\ncategory: domain\n---\ncontent";
        let skill = parse_skill_markdown("test", raw, false).unwrap();
        assert_eq!(skill.description, "A test skill");
    }

    #[test]
    fn parse_frontmatter_whitespace_before_start() {
        let raw = "  \n---\nname: Test\nicon: T\ncategory: domain\n---\ncontent";
        let skill = parse_skill_markdown("test", raw, false).unwrap();
        assert_eq!(skill.name, "Test");
    }

    #[test]
    fn parse_frontmatter_multiline_content() {
        let raw = "---\nname: Multi\nicon: M\ncategory: language\n---\nLine 1\nLine 2\nLine 3";
        let skill = parse_skill_markdown("multi", raw, false).unwrap();
        assert!(skill.content.contains("Line 1"));
        assert!(skill.content.contains("Line 3"));
    }

    #[test]
    fn parse_auto_triggers_full_yaml_block() {
        // Realistic block with common + FR + EN patterns. YAML-escaped
        // backslashes land as single backslashes so regexes work in JS.
        let raw = r#"---
name: Kronn Docs
icon: 📄
category: domain
auto_triggers:
  common:
    - "\\b(pdf|docx?|xlsx?)\\b"
  fr:
    - "génér.+(fichier|rapport)"
  en:
    - "generate.+(file|report)"
---
body content"#;
        let skill = parse_skill_markdown("kronn-docs", raw, true).unwrap();
        let at = skill
            .auto_triggers
            .as_ref()
            .expect("auto_triggers must parse");
        assert_eq!(at.common.len(), 1, "common patterns: {:?}", at.common);
        // YAML `"\\b(pdf|docx?|xlsx?)\\b"` → runtime string `\b(pdf|docx?|xlsx?)\b`
        assert_eq!(
            at.common[0], r"\b(pdf|docx?|xlsx?)\b",
            "got: {}",
            at.common[0]
        );

        let fr = at.locales.get("fr").expect("fr bucket");
        assert_eq!(fr.len(), 1);
        assert!(fr[0].contains("génér"), "accents preserved: {}", fr[0]);
        let en = at.locales.get("en").expect("en bucket");
        assert_eq!(en.len(), 1);
    }

    #[test]
    fn parse_auto_triggers_absent_yields_none() {
        let raw = "---\nname: Plain\nicon: P\ncategory: language\n---\nbody";
        let skill = parse_skill_markdown("plain", raw, true).unwrap();
        assert!(skill.auto_triggers.is_none());
    }

    #[test]
    fn parse_auto_triggers_does_not_swallow_siblings() {
        // The `name:` after `auto_triggers:` block-level must be seen,
        // not treated as a nested trigger-bucket heading.
        let raw = r#"---
auto_triggers:
  common:
    - "pdf"
name: After
icon: A
category: domain
---
body"#;
        let skill = parse_skill_markdown("after", raw, true).unwrap();
        assert_eq!(skill.name, "After");
        assert_eq!(
            skill.auto_triggers.as_ref().unwrap().common,
            vec!["pdf".to_string()]
        );
    }

    /// KT-1138: the architect reads the readiness verdict before declaring
    /// success, fixes what it can, and never approves for the human.
    #[test]
    fn workflow_architect_skill_reads_the_verdict_and_never_self_approves() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;
        for needle in [
            "kronn_readiness",
            "workflow_validate",
            "Before you declare success",
            "Never self-approve",
            "human_only: false",
            "Tell the human exactly what to approve",
            "Never write \"ready to run\" while `ready` is false",
        ] {
            assert!(c.contains(needle), "skill must say: {needle}");
        }
    }

    /// Guard test: the workflow-architect skill MUST teach the new
    /// step types (ApiCall, Notify, BatchQuickPrompt) and the
    /// désagentification rule. Locked in 0.6.0 after the skill was found
    /// to be ~1 year stale (only Agent steps known). If a future edit
    /// strips these signals, this test fails immediately — better than
    /// noticing months later that AI-generated workflows are still
    /// emitting curl-in-bash steps for APIs we have plugins for.
    #[test]
    fn workflow_architect_skill_teaches_new_step_types() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // Step types must all be referenced.
        assert!(
            c.contains("ApiCall"),
            "skill must mention ApiCall step type — désagentification"
        );
        assert!(
            c.contains("Notify"),
            "skill must mention Notify webhook step type"
        );
        assert!(
            c.contains("BatchQuickPrompt"),
            "skill must mention BatchQuickPrompt step type"
        );
        for step_type in ["CollectApiData", "TransformData", "PublishPageData"] {
            assert!(
                c.contains(step_type),
                "skill must mention the {step_type} data-pipeline step type"
            );
        }
        for discovery_tool in ["qa_list()", "page_list()", "page_create()"] {
            assert!(
                c.contains(discovery_tool),
                "skill must teach the {discovery_tool} Page-pipeline discovery flow"
            );
        }
        // The cost-decision narrative must be explicit.
        assert!(c.contains("désagentification") || c.contains("Désagentification"),
            "skill must spell out 'désagentification' so the agent treats it as a first-class concept");
        assert!(
            c.contains("0 tokens") || c.contains("zero token") || c.contains("Zero tokens"),
            "skill must claim zero-token cost on Notify/ApiCall paths to motivate the routing"
        );
        // Concrete API plugin references — without these the agent doesn't
        // know what's typically available and can't propose ApiCall steps.
        assert!(c.contains("chartbeat") || c.contains("Chartbeat"),
            "skill must reference at least one named API plugin (Chartbeat is the canonical example)");
        // Decision tree must be visible.
        assert!(
            c.contains("decision tree") || c.contains("Decision tree"),
            "skill must teach an explicit decision tree for picking step types"
        );
    }

    /// 0.8.3 guard: the architect skill MUST teach the new
    /// Feasibility-Gated pattern + the `on_invalid: Fail` flag. Without
    /// these, AI-generated workflows for big tickets stay all-Agent,
    /// silently improvise, and burn ~50% more tokens than necessary
    /// for no traceability win.
    #[test]
    fn workflow_architect_skill_teaches_feasibility_gated_pattern() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // The pattern must be referenced by name and the 4 categories
        // must all be mentioned (those are the manifest contract).
        assert!(
            c.contains("Feasibility-Gated"),
            "skill must reference the Feasibility-Gated pattern by name"
        );
        for category in ["clear", "decided", "mocked", "blocked"] {
            assert!(
                c.contains(category),
                "skill must teach the '{category}' manifest category"
            );
        }

        // The 3 KRONN-* marker variants must appear so the agent
        // knows to insert them when generating implement-step prompts.
        assert!(
            c.contains("KRONN-ASSUMED"),
            "skill must mention KRONN-ASSUMED marker"
        );
        assert!(
            c.contains("KRONN-MOCKED"),
            "skill must mention KRONN-MOCKED marker"
        );
        assert!(
            c.contains("KRONN-TODO"),
            "skill must mention KRONN-TODO marker"
        );

        // The `[TRIAGE]` description marker triggers the runner-side
        // "audit, don't code" addendum (see triage::is_triage_step).
        // Without this hint the agent skips the addendum entirely.
        assert!(
            c.contains("[TRIAGE]"),
            "skill must instruct the agent to prefix triage step descriptions with '[TRIAGE]'"
        );

        // The `on_invalid: Fail` flag is what makes the triage
        // contract strict — if it's not surfaced, agents will design
        // workflows where a malformed manifest silently propagates.
        assert!(
            c.contains("on_invalid"),
            "skill must document the TypedSchema `on_invalid` flag"
        );
        assert!(
            c.contains("\"Fail\"") || c.contains("`Fail`"),
            "skill must show the `Fail` value of `on_invalid`"
        );

        // The preset shortcut should be visible so the agent doesn't
        // hand-roll the 7 steps when the user just wants the default.
        assert!(
            c.contains("feasibility-autopilot"),
            "skill must reference the `feasibility-autopilot` preset id"
        );

        // 0.8.3 cross-repo evidence — the skill must teach the
        // linked-repo evidence pattern (see triage::TRIAGE_PROMPT_ADDENDUM).
        // Without this section an architect designing a migration
        // workflow won't realize the project's linked_repos are the
        // source AND that the agent is
        // expected to cite `evidence: <repo>/<path>:<line>` in
        // `decided`/`mocked` entries — the killer differentiator
        // versus a flat "agent improvises in isolation" pipeline.
        assert!(
            c.contains("Cross-repo evidence"),
            "skill must teach the cross-repo evidence section (the project's linked repos)"
        );
        assert!(
            c.contains("linked_repos") || c.contains("Linked repositories"),
            "skill must mention `linked_repos` / `Linked repositories` block by name"
        );
        assert!(
            c.contains("evidence:"),
            "skill must teach the `evidence: <repo>/<path>:<line>` citation format"
        );
        assert!(
            c.contains("lift"),
            "skill must teach `lift` vs `invent` for evidence-backed values"
        );
    }

    /// The architect must enumerate the same sixteen types as `StepType`.
    #[test]
    fn workflow_architect_skill_counts_sixteen_step_types() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;
        assert!(
            c.contains("16 step types"),
            "skill must say '16 step types'"
        );
        for step_type in [
            "Agent",
            "ApiCall",
            "BatchApiCall",
            "BatchQuickPrompt",
            "Exec",
            "Gate",
            "Notify",
            "JsonData",
            "CollectApiData",
            "TransformData",
            "PublishPageData",
            "SubWorkflow",
            "TriggerWorkflow",
            "DelegateSubtasks",
            "TaskBoard",
            "Decide",
        ] {
            assert!(c.contains(step_type), "skill must teach {step_type}");
        }
        // The real count ("16 step types") ends like the stale "6 step types".
        let c = c.replace("16 step types", "");
        for stale_count in [
            "six step types",
            "seven step types",
            "eight step types",
            "nine step types",
            "6 step types",
            "7 step types",
            "8 step types",
            "9 step types",
            "twelve step types",
            "12 step types",
            "thirteen step types",
            "13 step types",
            "fourteen step types",
            "14 step types",
            "fifteen step types",
            "15 step types",
        ] {
            assert!(
                !c.contains(stale_count),
                "skill still contains stale authoritative count: {stale_count}"
            );
        }
    }

    /// 0.8.3 guard: the architect must surface the **reuse-first**
    /// pathway — Quick APIs, Quick Prompts, Custom API plugins, and
    /// the AI helper bubbles — BEFORE it hand-rolls inline configs.
    /// Without these signals, the architect re-emits the same 4-line
    /// `api_*` configs in every workflow and never tells the user
    /// they could declare a Custom API plugin for their private
    /// vendor (the 0.8.1 feature stays invisible).
    /// Fixed vendor headers (Notion `Notion-Version`) live on the plugin:
    /// the architect must propose them there instead of patching each step.
    #[test]
    fn workflow_architect_skill_teaches_plugin_default_headers() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;
        assert!(
            c.contains("Headers sent on every call"),
            "skill must name the plugin form section"
        );
        assert!(
            c.contains("propose it as a default header"),
            "skill must tell the architect to propose the header"
        );
        assert!(
            c.contains("missing_version"),
            "skill must map the 400 symptom to the plugin-level fix"
        );
        assert!(
            c.contains("Do not repeat them in `api_headers`"),
            "skill must forbid per-step duplication"
        );
        assert!(
            c.contains("**test endpoint**") && c.contains("changes nothing"),
            "skill must teach the side-effect-free test endpoint behind the Test button"
        );
    }

    #[test]
    fn workflow_architect_skill_teaches_reuse_and_helpers() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // The three reuse layers.
        assert!(
            c.contains("quick_prompt_id"),
            "skill must teach `quick_prompt_id` (Quick Prompt reuse)"
        );
        assert!(
            c.contains("quick_api_id"),
            "skill must teach `quick_api_id` (Quick API reuse)"
        );
        assert!(c.contains("Custom API plugin"),
            "skill must teach Custom API plugins as the alternative when no built-in plugin matches");

        // The AI helper bubbles — without these, the architect dictates
        // 10 lines of `api_*` config the wizard could fill in 2 clicks.
        assert!(c.contains("ApiCallAiHelper") || c.contains("ApiCall AI helper") || c.contains("🪄"),
            "skill must mention the ApiCall AI helper bubble (🪄) so the user uses it instead of hand-rolling");
        assert!(
            c.contains("CustomApiAiHelper")
                || c.contains("Custom API AI helper")
                || c.contains("curl"),
            "skill must mention the Custom API helper or the curl-paste pattern"
        );

        // The reuse-first principle must be a top-level instruction,
        // not buried in optimization rules.
        assert!(
            c.contains("Reuse-first") || c.contains("reuse-first") || c.contains("Reuse first"),
            "skill must phrase the reuse-first principle explicitly"
        );
    }

    /// 0.8.3 guard: the workflow-architect MUST teach the
    /// `KRONN:BUNDLE_READY` protocol (the atomic-creation killer flow
    /// for workflow+QP+QA+Custom API together). Without this signal
    /// in the skill, the architect tells users "first go create your
    /// QP in the Quick Prompts tab, then come back" — 3-tab dance the
    /// 0.8.3 bundle endpoint exists precisely to eliminate.
    #[test]
    fn workflow_architect_skill_teaches_bundle_protocol() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // The signal name + the wire prefix.
        assert!(
            c.contains("KRONN:BUNDLE_READY"),
            "skill must reference the KRONN:BUNDLE_READY signal"
        );
        assert!(
            c.contains("@bundle:"),
            "skill must teach the @bundle:<id> sentinel for cross-artifact references"
        );

        // The bundle endpoint path must be discoverable (so the agent
        // can mention it when explaining what the button does).
        assert!(
            c.contains("/api/workflows/bundle"),
            "skill must reference the /api/workflows/bundle endpoint"
        );

        // Each artifact category must be enumerated so the agent
        // knows what `bundle_id` placeholders to emit.
        assert!(
            c.contains("quick_prompts"),
            "skill must enumerate the `quick_prompts` bundle category"
        );
        assert!(
            c.contains("quick_apis"),
            "skill must enumerate the `quick_apis` bundle category"
        );
        assert!(
            c.contains("custom_apis"),
            "skill must enumerate the `custom_apis` bundle category"
        );

        // The agent should default to BUNDLE_READY when in doubt.
        assert!(
            c.to_lowercase().contains("prefer `bundle_ready`")
                || c.to_lowercase().contains("prefer bundle_ready")
                || c.to_lowercase().contains("preferred when"),
            "skill must instruct the agent to PREFER BUNDLE_READY (superset over WORKFLOW_READY)"
        );
    }

    /// 0.8.3 guard: the workflow-architect skill MUST enforce that
    /// any emitted `ApiCall` step carries an `api_plugin_slug` from
    /// the built-in list (or escalates to Custom API via BUNDLE).
    /// Without this rule, agents emit half-baked workflows where
    /// the user has to hand-pick the plugin from a dropdown post-
    /// creation (the exact UX the user flagged 2026-05-14).
    #[test]
    fn workflow_architect_skill_requires_api_plugin_slug_and_post_emission_disclaimer() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // The api_plugin_slug field must be flagged REQUIRED for
        // ApiCall steps, with the recognized plugin list inline so
        // the agent can route the endpoint shape to a slug without
        // a follow-up question.
        assert!(
            c.contains("REQUIRED for any `ApiCall` step")
                || c.contains("REQUIRED for any ApiCall step"),
            "skill must mark api_plugin_slug as REQUIRED for ApiCall steps"
        );
        // Recognized built-in slugs must be enumerated in the field
        // doc so the agent picks one verbatim.
        for slug in ["chartbeat", "jira", "github", "adobe-analytics"] {
            assert!(
                c.contains(&format!("\"{slug}\"")),
                "skill must enumerate the `{slug}` built-in slug in the api_plugin_slug field doc"
            );
        }
        // Routing instruction: the endpoint path → slug mapping
        // must be explicit so the agent doesn't have to guess.
        assert!(
            c.contains("/rest/api/3/") || c.contains("/repos/{owner}/{repo}"),
            "skill must give example endpoint-paths → slug mappings (Jira, GitHub patterns)"
        );
        // Fallback path: when no built-in matches, route via Custom
        // API plugin INSIDE the bundle, not hand-roll.
        assert!(
            c.to_lowercase().contains("custom api plugin"),
            "skill must mention Custom API plugin as the fallback when no built-in matches"
        );

        // Post-emission disclaimer: the workflow architect MUST add
        // a "Template — review before triggering" warning AFTER the
        // signal line. Locks the explicit-responsibility-transfer
        // rule the user requested 2026-05-14 (the "ça nous dédouane"
        // sentence). Without this guard, future skill edits could
        // silently drop the disclaimer and ship half-broken
        // workflows without warning.
        assert!(c.contains("Template — review before triggering")
             || c.contains("template — review before triggering"),
            "skill must instruct the agent to emit the 'Template — review before triggering' disclaimer after KRONN:WORKFLOW_READY / KRONN:BUNDLE_READY");
        // The disclaimer must call out at least the field types
        // most likely to be incomplete in auto-generated steps.
        assert!(
            c.contains("api_plugin_slug") && c.contains("quick_prompt_id"),
            "post-emission disclaimer must name the fields most likely to be left empty"
        );
    }

    /// 0.7.1 / 0.8.3 guard: the bootstrap-architect MUST instruct the
    /// agent to write `docs/AGENTS.md` (the canonical project context
    /// entry point after the 0.7.1 pivot) — and MUST NOT default to the
    /// legacy `ai/` path. It should also leverage the
    /// `structured-questions` skill for Stage 1 clarifying questions,
    /// and hand off to `workflow-architect` at the end of Stage 3.
    #[test]
    fn bootstrap_architect_skill_writes_docs_agents_and_chains_skills() {
        let skills = list_all_skills();
        let s = skills
            .iter()
            .find(|s| s.id == "bootstrap-architect")
            .expect("bootstrap-architect skill must exist");
        let c = &s.content;

        // Post-0.7.1: the canonical output file MUST be docs/AGENTS.md.
        assert!(c.contains("docs/AGENTS.md"),
            "bootstrap-architect must reference docs/AGENTS.md (0.7.1 pivot — canonical project context entry point)");

        // The skill must explicitly warn against the legacy `ai/` path,
        // otherwise an LLM trained on older Kronn docs may regenerate
        // there and create silent drift across the project.
        assert!(
            c.to_lowercase().contains("legacy `ai/`")
                || c.to_lowercase().contains("deprecated in 0.7.1"),
            "bootstrap-architect must call out the legacy `ai/` path as deprecated since 0.7.1"
        );

        // Skill composition: Stage 1 clarifying Q&A should reference
        // the structured-questions syntax. Without this hint the agent
        // falls back to free-prose questions and answers can't be
        // captured cleanly downstream.
        assert!(c.contains("structured-questions") || c.contains("{{var}}: question"),
            "bootstrap-architect Stage 1 must reference the structured-questions skill or its {{var}}: syntax");

        // Stage 3 should hand off to workflow-architect once the
        // tracker issues exist — that's the natural next-mile for
        // converting epics into automation.
        assert!(c.contains("workflow-architect"),
            "bootstrap-architect must reference workflow-architect as the next-step skill after Stage 3");
    }

    /// `kronn-docs` is about rich conversation output (Mermaid plus document
    /// export), not about Kronn's `docs/AGENTS.md` project-context system.
    /// The name collision is a known UX trap so the skill MUST
    /// disambiguate in the description, AND it MUST follow the
    /// project rule `feedback_no_real_names` (no `EW-XXXX` / real
    /// vendor prefixes in examples).
    #[test]
    fn kronn_docs_skill_is_disambiguated_and_uses_generic_placeholders() {
        let skills = list_all_skills();
        let s = skills
            .iter()
            .find(|s| s.id == "Kronn Docs")
            .or_else(|| {
                skills
                    .iter()
                    .find(|s| s.id.eq_ignore_ascii_case("kronn-docs"))
            })
            .or_else(|| skills.iter().find(|s| s.name == "Kronn Docs"))
            .expect("kronn-docs skill must exist (search by id, slug, or display name)");
        let c = &s.content;

        // No real-name placeholders. The project rule
        // `feedback_no_real_names.md` is explicit: tests/placeholders
        // must use generic prefixes (PRJ-, TestUser, PeerAlpha, etc.).
        assert!(!c.contains("EW-1234") && !c.contains("EW-2210"),
            "kronn-docs must not use real ticket prefixes (EW-…) — see feedback_no_real_names rule. Replace with PRJ-…");

        // Description must trigger reliably on common phrasings.
        // The skill-creator review flagged this as undertriggering.
        let d = &s.description.to_lowercase();
        assert!(
            d.contains("pdf") || d.contains("docx") || d.contains("xlsx"),
            "kronn-docs description must enumerate at least one format token (pdf/docx/xlsx)"
        );
        assert!(
            d.contains("export") || d.contains("download") || d.contains("report"),
            "kronn-docs description should include 'export' / 'download' / 'report' triggers"
        );
        assert!(
            d.contains("mermaid") && d.contains("diagram"),
            "kronn-docs description must advertise the visual-diagram path"
        );
        assert!(
            s.auto_triggers
                .as_ref()
                .is_some_and(|triggers| triggers.common.iter().any(|p| p.contains("mermaid"))),
            "kronn-docs must auto-trigger on an explicit Mermaid request"
        );
    }

    /// `structured-questions` MUST teach the two silent-failure
    /// gotchas the parser enforces: question text on the SAME line as
    /// `{{var}}:` (line-break breaks the form), and empty `{{var}}:`
    /// is dropped silently. Without these, agents emit forms that
    /// only render half the fields they meant to ask about.
    #[test]
    fn structured_questions_skill_documents_parser_gotchas() {
        let skills = list_all_skills();
        let s = skills
            .iter()
            .find(|s| s.id == "structured-questions")
            .expect("structured-questions skill must exist");
        let c = &s.content;

        // The "SAME line" rule.
        assert!(c.contains("SAME line") || c.contains("same line"),
            "structured-questions must warn that the question text must be on the SAME line as `{{var}}:`");

        // The empty-body silent drop.
        assert!(c.contains("empty") || c.contains("skipped silently") || c.contains("dropped silently"),
            "structured-questions must warn that an empty `{{var}}:` (no question body) is dropped silently");

        // The frontend renderer's name must surface so the agent
        // tells the user "your input appears as a form" — not just
        // "I'll ask you some questions".
        assert!(c.contains("AgentQuestionForm") || c.contains("inline form"),
            "structured-questions must reference the `AgentQuestionForm` renderer or 'inline form' so the agent surfaces the UI affordance");
    }

    /// KT-1329 — two competing question syntaxes made agents ask a human
    /// to arbitrate through a `{{var}}:` form field (no durable card, no
    /// read-back). The skill must keep `{{var}}:` for facts and send every
    /// decision to the `kronn-question` card.
    #[test]
    fn structured_questions_skill_sends_decisions_to_the_kronn_question_card() {
        let skills = list_all_skills();
        let s = skills
            .iter()
            .find(|s| s.id == "structured-questions")
            .expect("structured-questions skill must exist");
        let c = &s.content;
        assert!(
            c.contains("`kronn-question`") && c.contains("disc_append"),
            "structured-questions must point a human decision to the kronn-question card"
        );
        assert!(
            c.contains("\"version\":1") && c.contains("disc_question_list"),
            "structured-questions must carry the card's valid shape and its schema pointer"
        );
        let do_not_apply = c
            .split("## Do NOT apply when")
            .nth(1)
            .and_then(|rest| rest.split("## How to ask questions").next())
            .expect("Do NOT apply section");
        assert!(
            do_not_apply.contains("kronn-question"),
            "the card redirect must sit in the Do NOT apply section"
        );
        assert!(
            s.description.contains("kronn-question"),
            "the skill description must not advertise {{var}}: for decisions"
        );
    }

    /// 0.8.5 guard — the `qp-improver` skill MUST be a registered builtin
    /// and MUST teach the strict output protocol (audit table → bullets →
    /// refactored JSON → `KRONN:QP_IMPROVED` signal). The frontend deploy
    /// CTA looks for the literal signal and the first fenced ```json
    /// block; if the skill drifts away from this contract, the deploy
    /// button silently disappears.
    #[test]
    fn qp_improver_skill_teaches_strict_output_protocol() {
        let skills = list_all_skills();
        let s = skills
            .iter()
            .find(|s| s.id == "qp-improver")
            .expect("qp-improver skill must exist");
        let c = &s.content;

        // The signal is the load-bearing contract — pin it byte-for-byte.
        assert!(
            c.contains("KRONN:QP_IMPROVED"),
            "qp-improver must instruct the agent to emit `KRONN:QP_IMPROVED` verbatim"
        );
        // The 3-section protocol must be visible.
        assert!(c.contains("Section 1") && c.contains("Section 2") && c.contains("Section 3"),
            "qp-improver must structure output as three sections (audit / changes / refactored JSON)");
        // The audit dimensions must include the new 0.8.5 bindings axis.
        assert!(
            c.to_lowercase().contains("skill_ids")
                && c.to_lowercase().contains("profile_ids")
                && c.to_lowercase().contains("directive_ids"),
            "qp-improver must teach the skill_ids / profile_ids / directive_ids bindings axis"
        );
        // The JSON block fencing must be explicit so the frontend regex catches it.
        assert!(c.contains("```json"),
            "qp-improver must emit a fenced ```json block (frontend extracts the first one after the signal)");
        // Anti-hallucination guard.
        assert!(
            c.contains("Never invent a variable") || c.contains("never invent"),
            "qp-improver must teach the 'never invent' rule for variables / bindings"
        );
    }

    /// 0.8.5 guard: both architect skills MUST teach the new MCP
    /// draft-creation tools (`workflow_create_draft` /
    /// `qp_create_draft`) so the agent knows when to use the
    /// autonomous fast lane vs the existing signal+button review
    /// flow. Pinned after the user explicitly asked for this path
    /// 2026-05-18 ("via MCP il puisse au moins faire un draft").
    #[test]
    fn architect_skills_teach_mcp_draft_creation_tools() {
        let skills = list_all_skills();

        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;
        assert!(
            c.contains("workflow_create_draft"),
            "workflow-architect skill must teach the `workflow_create_draft` MCP tool name"
        );
        // The safety property MUST be spelled out — otherwise an agent
        // might assume `enabled: true` is achievable via the draft path.
        assert!(
            c.contains("enabled: false")
                && (c.to_lowercase().contains("forces")
                    || c.to_lowercase().contains("always")),
            "workflow-architect must spell out the `enabled: false` safety contract on the draft path",
        );
        // The signal vs MCP decision must be present so the agent
        // doesn't reflexively pick MCP for every workflow design.
        assert!(c.contains("workflow_create_draft") && c.contains("KRONN:WORKFLOW_READY"),
            "workflow-architect must keep teaching the signal path alongside MCP — they're complementary");

        let qp = skills
            .iter()
            .find(|s| s.id == "qp-improver")
            .expect("qp-improver skill must exist");
        let qpc = &qp.content;
        assert!(
            qpc.contains("qp_create_draft"),
            "qp-improver skill must teach the `qp_create_draft` MCP tool for brand-new QP creation"
        );
        // The signal vs MCP distinction (existing QP vs new) must be
        // explicit so the agent doesn't accidentally fork the user's
        // current QP into a duplicate.
        assert!(
            qpc.contains("KRONN:QP_IMPROVED")
                && (qpc.to_lowercase().contains("existing qp")
                    || qpc.to_lowercase().contains("targets an existing")),
            "qp-improver must distinguish the existing-QP signal path from the new-QP MCP path"
        );
        // 0.8.5+: agents MUST list before creating. The skill must say
        // so explicitly — otherwise the agent will reflexively call
        // `qp_create_draft` and silently duplicate an existing QP.
        assert!(
            qpc.contains("qp_list()") && qpc.to_lowercase().contains("list before"),
            "qp-improver must teach 'always list before you create' via `qp_list()`"
        );
        assert!(
            c.contains("workflow_list()")
                && c.contains("qp_list()")
                && c.contains("qa_list()")
                && c.contains("page_list()")
                && c.contains("mcp_list()"),
            "workflow-architect must enumerate every workflow dependency listing tool"
        );
    }

    /// 0.8.5 guard: the workflow-architect skill MUST document the
    /// homogenised canonical step-output envelope, otherwise
    /// AI-generated workflows will keep emitting the pre-0.8.5
    /// dialects (bare JSON, no signal, etc.) and the inter-step
    /// plumbing will silently drift back to two-strategy territory.
    /// Pinned after the user dogfooded the EW-7247 AutoPilot run
    /// 2026-05-17 and asked "are skills up to date with the new norm?"
    #[test]
    fn workflow_architect_skill_teaches_canonical_envelope_and_signal_coverage() {
        let skills = list_all_skills();
        let arch = skills
            .iter()
            .find(|s| s.id == "workflow-architect")
            .expect("workflow-architect skill must exist");
        let c = &arch.content;

        // The canonical envelope must be documented with its byte-for-byte
        // markers + the signal line — the agent needs both to compose
        // prompts that consumers can parse.
        assert!(
            c.contains("---STEP_OUTPUT---") && c.contains("---END_STEP_OUTPUT---"),
            "skill must show the canonical `---STEP_OUTPUT---` markers"
        );
        assert!(
            c.contains("[SIGNAL:"),
            "skill must show the `[SIGNAL: …]` line that accompanies the canonical envelope"
        );
        // The "every step type emits this" claim must be explicit so
        // the agent stops pretending Notify / JsonData / Batch don't
        // produce structured output.
        assert!(c.to_lowercase().contains("every envelope-producing step type")
                || c.to_lowercase().contains("every step type emits"),
            "skill must declare envelope homogeneity (every envelope-producing step emits the same shape)");
        // The signals table must enumerate Notify + JsonData + BatchQuickPrompt
        // as signal-emitting step types (they were "branching not supported"
        // pre-0.8.5 — the user reported AI-generated workflows still
        // working around that).
        assert!(
            c.contains("`Notify`") && c.contains("[SIGNAL: ERROR]"),
            "skill must teach that Notify emits `[SIGNAL: ERROR]` on non-2xx (0.8.5+)"
        );
        assert!(
            c.contains("`BatchQuickPrompt`") && c.contains("[SIGNAL: PARTIAL]"),
            "skill must teach that BatchQuickPrompt emits PARTIAL/OK/ERROR signals"
        );
        // The Gate / FreeText exceptions must stay called out — they're
        // the only producers without an envelope and silent drift here
        // breaks downstream consumers.
        assert!(
            c.contains("Gate")
                && (c.to_lowercase().contains("no envelope")
                    || c.contains("**no**")
                    || c.contains("Gate is a pause")),
            "skill must keep flagging Gate as envelope-less"
        );
        assert!(
            c.contains("FreeText")
                && (c.to_lowercase().contains("only `.output`")
                    || c.to_lowercase().contains("raw text only")
                    || c.contains("No envelope produced")),
            "skill must keep flagging Agent FreeText as envelope-less"
        );
    }

    #[test]
    fn workflow_architect_skill_teaches_run_anchored_vendor_neutral_time() {
        let skills = list_all_skills();
        let content = &skills
            .iter()
            .find(|skill| skill.id == "workflow-architect")
            .expect("workflow-architect skill must exist")
            .content;

        assert!(content.contains("time.now|shift:-24h|tz:Europe/Paris"));
        assert!(content.contains("local_iso_ms"));
        assert!(content.contains("Never invent plugin formats"));
        let normalized = content.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(normalized.contains("single anchor"));
    }
}
