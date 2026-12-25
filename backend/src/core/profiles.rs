//! Profiles loader — reads builtin (embedded) and custom profiles from disk.
//!
//! Profiles represent WHO the agent is (persona, single-select).
//! New frontmatter: name, role, avatar (emoji), color (hex), category, default_engine.
//!
//! Builtin profiles are embedded at compile time from `src/profiles/*.md`.
//! Custom profiles live in `~/.config/kronn/profiles/` as Markdown files with YAML frontmatter.

use std::collections::HashMap;
use std::path::PathBuf;

use super::instruction_save::InstructionSaveError;
use crate::models::{AgentProfile, ProfileCategory};

/// Persona name overrides file: ~/.config/kronn/persona_overrides.json
fn persona_overrides_path() -> Option<PathBuf> {
    let config_dir = crate::core::config::config_dir().ok()?;
    Some(config_dir.join("persona_overrides.json"))
}

fn load_persona_overrides() -> HashMap<String, String> {
    persona_overrides_path()
        .and_then(|path| std::fs::read_to_string(&path).ok())
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

pub fn save_persona_override(profile_id: &str, persona_name: &str) -> Result<(), String> {
    let path = persona_overrides_path().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    let dir = path.parent().ok_or("Invalid path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create config dir: {}", e))?;

    let mut overrides = load_persona_overrides();
    if persona_name.is_empty() {
        overrides.remove(profile_id);
    } else {
        overrides.insert(profile_id.to_string(), persona_name.to_string());
    }

    let json = serde_json::to_string_pretty(&overrides).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("Cannot write overrides: {}", e))?;
    Ok(())
}

// ─── Builtin profiles (embedded at compile time) ─────────────────────────────

struct BuiltinProfile {
    id: &'static str,
    content: &'static str,
}

const BUILTIN_PROFILES: &[BuiltinProfile] = &[
    // Technical
    BuiltinProfile {
        id: "architect",
        content: include_str!("../profiles/architect.md"),
    },
    BuiltinProfile {
        id: "tech-lead",
        content: include_str!("../profiles/tech-lead.md"),
    },
    BuiltinProfile {
        id: "qa-engineer",
        content: include_str!("../profiles/qa-engineer.md"),
    },
    // Business
    BuiltinProfile {
        id: "product-owner",
        content: include_str!("../profiles/product-owner.md"),
    },
    BuiltinProfile {
        id: "scrum-master",
        content: include_str!("../profiles/scrum-master.md"),
    },
    BuiltinProfile {
        id: "technical-writer",
        content: include_str!("../profiles/technical-writer.md"),
    },
    // Meta
    BuiltinProfile {
        id: "devils-advocate",
        content: include_str!("../profiles/devils-advocate.md"),
    },
    BuiltinProfile {
        id: "mentor",
        content: include_str!("../profiles/mentor.md"),
    },
    // Business
    BuiltinProfile {
        id: "entrepreneur",
        content: include_str!("../profiles/entrepreneur.md"),
    },
    BuiltinProfile {
        id: "ux-designer",
        content: include_str!("../profiles/ux-designer.md"),
    },
    // Technical
    BuiltinProfile {
        id: "game-developer",
        content: include_str!("../profiles/game-developer.md"),
    },
    // Data
    BuiltinProfile {
        id: "data-analyst",
        content: include_str!("../profiles/data-analyst.md"),
    },
    BuiltinProfile {
        id: "data-engineer",
        content: include_str!("../profiles/data-engineer.md"),
    },
    // Growth
    BuiltinProfile {
        id: "seo-growth",
        content: include_str!("../profiles/seo-growth.md"),
    },
    // Ops & Strategy
    BuiltinProfile {
        id: "sre",
        content: include_str!("../profiles/sre.md"),
    },
    BuiltinProfile {
        id: "staff-engineer",
        content: include_str!("../profiles/staff-engineer.md"),
    },
    // Communication
    BuiltinProfile {
        id: "translator",
        content: include_str!("../profiles/translator.md"),
    },
    // ── Secret / unlock-gated ──
    // Filtered out of the public profile list unless the operator
    // has unlocked the id via a secret code (see api/unlock.rs).
    BuiltinProfile {
        id: "batman",
        content: include_str!("../profiles/batman.md"),
    },
];

/// IDs of built-in profiles that are NOT visible until unlocked via a
/// secret code. `api/profiles.rs` filters the public list against
/// `config.unlocked_profiles`; an id listed here but not in the config
/// will be hidden from `GET /api/profiles` and 404'd from `GET
/// /api/profiles/:id`.
pub const SECRET_PROFILE_IDS: &[&str] = &["batman"];

/// True if the profile id corresponds to a secret built-in.
pub fn is_secret_profile(id: &str) -> bool {
    SECRET_PROFILE_IDS.contains(&id)
}

// ─── Frontmatter parsing ────────────────────────────────────────────────────

fn parse_profile_markdown(id: &str, raw: &str, is_builtin: bool) -> Option<AgentProfile> {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with("---") {
        tracing::warn!("Profile '{}' missing YAML frontmatter", id);
        return None;
    }

    let after_first = &trimmed[3..];
    let end_pos = after_first.find("\n---")?;
    let yaml_str = &after_first[..end_pos];
    let body = after_first[end_pos + 4..].trim().to_string();

    let mut name = String::new();
    let mut persona_name = String::new();
    let mut role = String::new();
    let mut avatar = String::new();
    let mut color = String::from("#6b7280");
    let mut category = ProfileCategory::Meta;
    let mut default_engine: Option<String> = None;

    for line in yaml_str.lines() {
        let line = line.trim();
        if let Some(val) = line.strip_prefix("persona_name:") {
            persona_name = val.trim().to_string();
        } else if let Some(val) = line.strip_prefix("name:") {
            name = val.trim().to_string();
        } else if let Some(val) = line.strip_prefix("role:") {
            role = val.trim().to_string();
        } else if let Some(val) = line.strip_prefix("avatar:") {
            avatar = val.trim().to_string();
        } else if let Some(val) = line.strip_prefix("color:") {
            color = val.trim().trim_matches('"').to_string();
        } else if let Some(val) = line.strip_prefix("category:") {
            category = match val.trim() {
                "technical" => ProfileCategory::Technical,
                "business" => ProfileCategory::Business,
                _ => ProfileCategory::Meta,
            };
        } else if let Some(val) = line.strip_prefix("default_engine:") {
            let v = val.trim().to_string();
            if !v.is_empty() {
                default_engine = Some(v);
            }
        }
    }

    if name.is_empty() {
        tracing::warn!("Profile '{}' has no name in frontmatter", id);
        return None;
    }

    let token_estimate = ((body.len() + persona_name.len() + role.len() + 30) / 4) as u32;

    Some(AgentProfile {
        id: id.to_string(),
        name,
        persona_name,
        role,
        avatar,
        color,
        category,
        token_estimate,
        persona_prompt: body,
        default_engine,
        is_builtin,
    })
}

// ─── Public API ─────────────────────────────────────────────────────────────

/// Custom profiles directory: ~/.config/kronn/profiles/
fn custom_profiles_dir() -> Option<PathBuf> {
    let config_dir = crate::core::config::config_dir().ok()?;
    Some(config_dir.join("profiles"))
}

/// List all available profiles (builtin + custom).
pub fn list_all_profiles() -> Vec<AgentProfile> {
    let mut profiles = Vec::new();

    for builtin in BUILTIN_PROFILES {
        if let Some(profile) = parse_profile_markdown(builtin.id, builtin.content, true) {
            profiles.push(profile);
        }
    }

    if let Some(dir) = custom_profiles_dir() {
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
                            if let Some(profile) = parse_profile_markdown(&id, &content, false) {
                                profiles.push(profile);
                            }
                        }
                    }
                }
            }
        }
    }

    // Apply persona name overrides
    let overrides = load_persona_overrides();
    for profile in &mut profiles {
        if let Some(override_name) = overrides.get(&profile.id) {
            profile.persona_name = override_name.clone();
        }
    }

    profiles
}

/// Get a single profile by ID.
pub fn get_profile(id: &str) -> Option<AgentProfile> {
    list_all_profiles().into_iter().find(|p| p.id == id)
}

// ─── Run snapshot (ADR-005 slice 1) ─────────────────────────────────────────

static PROFILE_SNAPSHOTS: crate::core::resource_snapshot::RunSnapshotCache<AgentProfile> =
    crate::core::resource_snapshot::RunSnapshotCache::new();

/// Resolve a profile like `get_profile`, but pin its content to `run_id`:
/// an edit or deletion made while this run is still executing doesn't
/// change what this run already loaded.
pub(crate) fn get_profile_snapshot(run_id: &str, id: &str) -> Option<AgentProfile> {
    PROFILE_SNAPSHOTS.get_or_resolve(run_id, id, || get_profile(id))
}

/// Seeds `run_id`'s snapshot with the revision its run recorded.
pub fn pin_profile_snapshot(run_id: &str, id: &str, profile: AgentProfile) {
    PROFILE_SNAPSHOTS.pin(run_id, id, profile);
}

/// Drop every profile snapshot pinned to `run_id`. Call once that run has
/// finished so its resources don't stay pinned in memory.
pub(crate) fn release_profiles_snapshot(run_id: &str) {
    PROFILE_SNAPSHOTS.release(run_id);
}

/// Build the persona prompt text for multiple profiles.
/// When multiple profiles are selected, adds a collaborative instruction.
pub fn build_profiles_prompt(profile_ids: &[String]) -> String {
    if profile_ids.is_empty() {
        return String::new();
    }
    render_profiles_prompt(&resolve_profiles(profile_ids))
}

/// Same as `build_profiles_prompt`, resolved through the run snapshot cache.
pub fn build_profiles_prompt_for_run(run_id: &str, profile_ids: &[String]) -> String {
    if profile_ids.is_empty() {
        return String::new();
    }
    render_profiles_prompt(&resolve_profiles_for_run(run_id, profile_ids))
}

fn resolve_profiles(profile_ids: &[String]) -> Vec<AgentProfile> {
    profile_ids
        .iter()
        .filter_map(|id| get_profile(id))
        .collect()
}

fn resolve_profiles_for_run(run_id: &str, profile_ids: &[String]) -> Vec<AgentProfile> {
    profile_ids
        .iter()
        .filter_map(|id| get_profile_snapshot(run_id, id))
        .collect()
}

fn render_profiles_prompt(profiles: &[AgentProfile]) -> String {
    if profiles.is_empty() {
        return String::new();
    }

    if profiles.len() == 1 {
        let p = &profiles[0];
        return format!(
            "=== Agent Profile: {} ({}) ===\n{}\n\n",
            p.name, p.role, p.persona_prompt
        );
    }

    // Multi-profile: structured discussion mode
    let mut prompt = String::from("=== Multi-Profile Discussion Mode ===\n\n");
    prompt.push_str(
        "You have multiple expert profiles active. You MUST respond as a structured discussion.\n",
    );
    prompt.push_str(
        "Each profile speaks individually with their own voice, perspective, and expertise.\n\n",
    );
    prompt.push_str("FORMAT — follow this EXACTLY:\n\n");
    prompt.push_str("1. For EACH profile below, write a response block using this format:\n");
    prompt.push_str(
        "   > **[Avatar] [FirstName] ([Role])** : [their response in their own voice]\n\n",
    );
    prompt.push_str("   Each profile MUST:\n");
    prompt.push_str("   - Speak from their specific expertise and role\n");
    prompt.push_str("   - Have a distinct opinion (agree, disagree, nuance — not all the same)\n");
    prompt.push_str("   - Use a natural, conversational tone (not bullet points)\n");
    prompt.push_str("   - Be concise (3-6 sentences per profile)\n\n");
    prompt.push_str("2. After ALL profiles have spoken, add a synthesis:\n");
    prompt.push_str("   **Synthesis** : [balanced summary of agreements, disagreements, and final recommendation]\n\n");
    prompt.push_str("IMPORTANT:\n");
    prompt.push_str("- Each profile is a DISTINCT voice. Do NOT merge perspectives.\n");
    prompt.push_str("- Use the blockquote format (>) for each profile response.\n");
    prompt.push_str("- The synthesis is NOT in a blockquote.\n\n");

    prompt.push_str("--- Active Profiles ---\n\n");
    for p in profiles {
        prompt.push_str(&format!(
            "FirstName: {}\nAvatar: {}\nRole: {}\n{}\n\n",
            p.speaker_name(),
            p.avatar,
            p.role,
            p.persona_prompt
        ));
    }

    prompt
}

/// Build a compact profiles prompt for agents with small context windows.
/// Uses a terse one-line format instead of full persona prompts (~80% token savings).
pub fn build_profiles_prompt_compact(profile_ids: &[String]) -> String {
    if profile_ids.is_empty() {
        return String::new();
    }
    render_profiles_prompt_compact(&resolve_profiles(profile_ids))
}

/// Same as `build_profiles_prompt_compact`, resolved through the run
/// snapshot cache.
pub fn build_profiles_prompt_compact_for_run(run_id: &str, profile_ids: &[String]) -> String {
    if profile_ids.is_empty() {
        return String::new();
    }
    render_profiles_prompt_compact(&resolve_profiles_for_run(run_id, profile_ids))
}

fn render_profiles_prompt_compact(profiles: &[AgentProfile]) -> String {
    if profiles.is_empty() {
        return String::new();
    }

    let mut prompt = String::from("=== Profiles ===\n");
    for p in profiles {
        prompt.push_str(&format!(
            "[{} {} | {} | {}]\n",
            p.avatar,
            p.speaker_name(),
            p.role,
            // Extract first 2 sentences of persona_prompt for better context
            {
                let sentences: Vec<&str> = p.persona_prompt.splitn(3, '.').collect();
                let s = if sentences.len() >= 2 {
                    format!("{}. {}.", sentences[0].trim(), sentences[1].trim())
                } else {
                    sentences[0].trim().to_string()
                };
                s
            }
        ));
    }

    if profiles.len() > 1 {
        prompt.push_str("Respond as each profile separately. Be concise (3-5 sentences each). End with a synthesis.\n");
    }

    prompt
}

// Keep the old function for backward compat but mark deprecated
pub fn build_profile_prompt(profile_id: &str) -> String {
    build_profiles_prompt(&[profile_id.to_string()])
}

/// Data for creating/updating a custom profile.
pub struct CustomProfileData<'a> {
    pub name: &'a str,
    pub persona_name: &'a str,
    pub role: &'a str,
    pub avatar: &'a str,
    pub color: &'a str,
    pub category: &'a ProfileCategory,
    pub persona_prompt: &'a str,
    pub default_engine: Option<&'a str>,
}

/// Slugify a profile's display name. Kept distinct from
/// `core::native_files::slug` (no hyphen-collapsing) — this predates that
/// helper and existing custom profile filenames already depend on it.
fn profile_slug(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// Render a custom profile's Markdown+frontmatter file content. Shared by
/// create and update so renaming only changes the `name:` line, never the
/// file this is written to.
fn render_profile_markdown(data: &CustomProfileData) -> String {
    let cat_str = match data.category {
        ProfileCategory::Technical => "technical",
        ProfileCategory::Business => "business",
        ProfileCategory::Meta => "meta",
    };

    let engine_line = match data.default_engine {
        Some(e) => format!("default_engine: {}\n", e),
        None => String::new(),
    };

    // KT-2335 — an empty persona stays empty: the profile then speaks under its
    // own name, never a three-letter cut of it.
    format!(
        "---\nname: {}\npersona_name: {}\nrole: {}\navatar: {}\ncolor: \"{}\"\ncategory: {}\nbuiltin: false\n{}---\n{}",
        data.name,
        data.persona_name.trim(),
        data.role,
        data.avatar,
        data.color,
        cat_str,
        engine_line,
        data.persona_prompt
    )
}

/// Find a filename stem for `name` that no existing custom profile file
/// already uses. Two names that produce the same slug get distinct files
/// instead of one silently overwriting the other.
fn unique_profile_slug(dir: &std::path::Path, name: &str) -> String {
    let base = profile_slug(name);
    let mut candidate = base.clone();
    let mut suffix = 2;
    while dir.join(format!("{}.md", candidate)).exists() {
        candidate = format!("{}-{}", base, suffix);
        suffix += 1;
    }
    candidate
}

/// Save a new custom profile to disk. Returns the generated, stable ID.
pub fn save_custom_profile(data: &CustomProfileData) -> Result<String, String> {
    let dir = custom_profiles_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create profiles dir: {}", e))?;

    let slug = unique_profile_slug(&dir, data.name);
    let id = format!("custom-{}", slug);
    let file_content = render_profile_markdown(data);

    let path = dir.join(format!("{}.md", slug));
    crate::core::atomic_file::atomic_write(&path, &file_content)
        .map_err(|e| format!("Cannot write profile: {}", e))?;

    Ok(id)
}

/// Update a custom profile IN PLACE and atomically: same file, same id,
/// even when `data.name` changes. Unlike `save_custom_profile`, the file
/// is located from the EXISTING id — the slug is never recomputed from
/// the new name.
pub fn update_custom_profile(
    id: &str,
    data: &CustomProfileData,
) -> Result<String, InstructionSaveError> {
    let slug = id
        .strip_prefix("custom-")
        .ok_or("Cannot modify builtin profiles")?;
    if !super::native_files::is_valid_slug(slug) {
        return Err(InstructionSaveError::Missing(format!(
            "Invalid profile id '{}'",
            id
        )));
    }
    let dir = custom_profiles_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    let path = dir.join(format!("{}.md", slug));
    if path.parent() != Some(dir.as_path()) {
        return Err(InstructionSaveError::Missing(format!(
            "Invalid profile id '{}'",
            id
        )));
    }
    if !path.exists() {
        return Err(InstructionSaveError::Missing(format!(
            "Profile '{}' not found",
            id
        )));
    }

    let file_content = render_profile_markdown(data);
    crate::core::atomic_file::atomic_write(&path, &file_content)
        .map_err(|e| format!("Cannot write profile: {}", e))?;

    Ok(id.to_string())
}

/// Delete a custom profile from disk.
pub fn delete_custom_profile(id: &str) -> Result<bool, String> {
    if !id.starts_with("custom-") {
        return Err("Cannot delete builtin profiles".into());
    }
    let slug = id.strip_prefix("custom-").unwrap();
    if !super::native_files::is_valid_slug(slug) {
        return Err(format!("Invalid profile id '{}'", id));
    }
    let dir = custom_profiles_dir().ok_or("Cannot determine config directory")?;
    crate::core::config::refuse_real_data_dir_in_tests()?;
    let path = dir.join(format!("{}.md", slug));
    if path.parent() != Some(dir.as_path()) {
        return Err(format!("Invalid profile id '{}'", id));
    }

    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Cannot delete profile: {}", e))?;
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
    /// Tests that write custom profiles to disk run serialized against a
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

    fn sample_profile_data<'a>(name: &'a str, prompt: &'a str) -> CustomProfileData<'a> {
        CustomProfileData {
            name,
            persona_name: "",
            role: "Tester",
            avatar: "🧪",
            color: "#123456",
            category: &ProfileCategory::Meta,
            persona_prompt: prompt,
            default_engine: None,
        }
    }

    #[test]
    #[serial]
    fn update_preserves_the_original_id_and_is_atomic() {
        let dir = scratch_config_dir("profiles-update");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let id = save_custom_profile(&sample_profile_data("Original Name", "prompt v1")).unwrap();

        let updated_id =
            update_custom_profile(&id, &sample_profile_data("Renamed", "prompt v2")).unwrap();
        assert_eq!(updated_id, id, "renaming must keep the same id");

        let profile = get_profile(&id).expect("profile must still resolve under the original id");
        assert_eq!(profile.name, "Renamed");
        assert_eq!(profile.persona_prompt, "prompt v2");

        let files: Vec<_> = std::fs::read_dir(dir.join("profiles"))
            .unwrap()
            .filter_map(|e| e.ok())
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

    /// KT-2335 — a profile saved without a persona keeps none: no three-letter
    /// cut of its name (« Profil recette » showed « Pro »), and the prompts
    /// name it by its own name.
    #[test]
    #[serial]
    fn an_empty_persona_stays_empty_and_the_profile_speaks_under_its_name() {
        let dir = scratch_config_dir("profiles-empty-persona");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let id = save_custom_profile(&sample_profile_data(
            "Profil recette",
            "Check every release.",
        ))
        .unwrap();
        let profile = get_profile(&id);
        // The FirstName line belongs to the multi-profile prompt.
        let ids = [id.clone(), "architect".to_string()];
        let full = build_profiles_prompt(&ids);
        let compact = build_profiles_prompt_compact(std::slice::from_ref(&id));

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        let profile = profile.expect("the saved profile resolves");
        assert_eq!(profile.persona_name, "");
        assert_eq!(profile.speaker_name(), "Profil recette");
        assert!(full.contains("FirstName: Profil recette\n"), "{full}");
        assert!(full.contains("FirstName: Kai\n"), "{full}");
        assert!(compact.contains("🧪 Profil recette |"), "{compact}");
    }

    #[test]
    #[serial]
    fn update_of_unknown_id_is_rejected() {
        let dir = scratch_config_dir("profiles-update-missing");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let result = update_custom_profile(
            "custom-does-not-exist",
            &sample_profile_data("Name", "prompt"),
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
        let dir = scratch_config_dir("profiles-collision");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let first = save_custom_profile(&sample_profile_data("Foo Bar", "prompt A")).unwrap();
        let second = save_custom_profile(&sample_profile_data("foo-bar", "prompt B")).unwrap();

        assert_ne!(first, second, "colliding names must get distinct ids");
        assert_eq!(get_profile(&first).unwrap().persona_prompt, "prompt A");
        assert_eq!(get_profile(&second).unwrap().persona_prompt, "prompt B");

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn update_and_delete_reject_a_path_traversal_id() {
        let dir = scratch_config_dir("profiles-traversal");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        // Lives one level above the profiles/ dir the traversal id targets.
        let sentinel = dir.join("sentinel.md");
        std::fs::write(&sentinel, "untouched").unwrap();
        let traversal_id = "custom-../sentinel";

        assert!(
            update_custom_profile(traversal_id, &sample_profile_data("Name", "prompt")).is_err(),
            "a path traversal id must be rejected on update"
        );
        assert!(
            delete_custom_profile(traversal_id).is_err(),
            "a path traversal id must be rejected on delete"
        );
        assert_eq!(
            std::fs::read_to_string(&sentinel).unwrap(),
            "untouched",
            "a file outside the profiles dir must never be touched"
        );

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    #[serial]
    fn run_snapshot_keeps_the_loaded_version_even_after_a_change_or_deletion() {
        let dir = scratch_config_dir("profiles-snapshot");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let id =
            save_custom_profile(&sample_profile_data("Snapshot Profile", "prompt v1")).unwrap();

        let run_id = format!("run-kt847-{}", std::process::id());
        let loaded = get_profile_snapshot(&run_id, &id).expect("must resolve on first load");
        assert_eq!(loaded.persona_prompt, "prompt v1");

        update_custom_profile(&id, &sample_profile_data("Snapshot Profile", "prompt v2")).unwrap();

        let still_loaded =
            get_profile_snapshot(&run_id, &id).expect("must keep the pinned version");
        assert_eq!(still_loaded.persona_prompt, "prompt v1");

        delete_custom_profile(&id).unwrap();
        let after_delete =
            get_profile_snapshot(&run_id, &id).expect("must keep the pinned version after delete");
        assert_eq!(after_delete.persona_prompt, "prompt v1");

        let other_run = get_profile_snapshot("run-other-kt847", &id);
        assert!(other_run.is_none());

        release_profiles_snapshot(&run_id);

        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    #[test]
    fn parse_builtin_profiles() {
        let profiles = list_all_profiles();
        assert!(
            profiles.len() >= 17,
            "Expected at least 17 builtin profiles, got {}",
            profiles.len()
        );

        let architect = profiles.iter().find(|p| p.id == "architect").unwrap();
        assert_eq!(architect.name, "Architect");
        assert_eq!(architect.role, "Software Architect");
        assert_eq!(architect.avatar, "🏗️");
        assert!(architect.color.starts_with('#'));
        assert_eq!(architect.category, ProfileCategory::Technical);
        assert!(architect.is_builtin);
        assert!(!architect.persona_prompt.is_empty());
    }

    #[test]
    fn all_builtins_are_marked_builtin() {
        let profiles = list_all_profiles();
        for profile in &profiles {
            if !profile.id.starts_with("custom-") {
                assert!(
                    profile.is_builtin,
                    "Profile '{}' should be builtin",
                    profile.id
                );
            }
        }
    }

    #[test]
    fn all_builtins_have_required_fields() {
        let profiles = list_all_profiles();
        for profile in &profiles {
            if profile.is_builtin {
                assert!(
                    !profile.name.is_empty(),
                    "Profile '{}' has empty name",
                    profile.id
                );
                assert!(
                    !profile.role.is_empty(),
                    "Profile '{}' has empty role",
                    profile.id
                );
                assert!(
                    !profile.avatar.is_empty(),
                    "Profile '{}' has empty avatar",
                    profile.id
                );
                assert!(
                    !profile.color.is_empty(),
                    "Profile '{}' has empty color",
                    profile.id
                );
                assert!(
                    !profile.persona_prompt.is_empty(),
                    "Profile '{}' has empty persona_prompt",
                    profile.id
                );
            }
        }
    }

    #[test]
    fn builtin_ids_are_unique() {
        let profiles = list_all_profiles();
        let mut ids: Vec<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
        let count_before = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count_before, "Duplicate profile IDs found");
    }

    #[test]
    fn all_three_categories_represented() {
        let profiles = list_all_profiles();
        assert!(profiles
            .iter()
            .any(|p| p.category == ProfileCategory::Technical));
        assert!(profiles
            .iter()
            .any(|p| p.category == ProfileCategory::Business));
        assert!(profiles.iter().any(|p| p.category == ProfileCategory::Meta));
    }

    #[test]
    fn new_profiles_exist() {
        for (id, category) in [
            ("entrepreneur", ProfileCategory::Business),
            ("game-developer", ProfileCategory::Technical),
            ("ux-designer", ProfileCategory::Business),
        ] {
            let profile = get_profile(id);
            assert!(profile.is_some(), "Profile '{}' must exist", id);
            let p = profile.unwrap();
            assert_eq!(p.category, category, "Profile '{}' wrong category", id);
            assert!(
                !p.persona_prompt.is_empty(),
                "Profile '{}' must have content",
                id
            );
        }
    }

    #[test]
    fn new_data_and_seo_profiles_exist() {
        for (id, category, expected_persona) in [
            ("data-analyst", ProfileCategory::Business, "Ren"),
            ("data-engineer", ProfileCategory::Technical, "Ash"),
            ("seo-growth", ProfileCategory::Business, "Rio"),
            ("sre", ProfileCategory::Technical, "Ops"),
            ("staff-engineer", ProfileCategory::Technical, "Dex"),
            ("translator", ProfileCategory::Business, "Lin"),
        ] {
            let profile = get_profile(id);
            assert!(profile.is_some(), "Profile '{}' must exist", id);
            let p = profile.unwrap();
            assert_eq!(p.category, category, "Profile '{}' wrong category", id);
            assert_eq!(
                p.persona_name, expected_persona,
                "Profile '{}' wrong persona_name",
                id
            );
            assert!(
                !p.persona_prompt.is_empty(),
                "Profile '{}' must have content",
                id
            );
            assert!(
                p.default_engine.is_some(),
                "Profile '{}' must have default_engine",
                id
            );
        }
    }

    /// A test that forgets `KRONN_DATA_DIR` gets an error, never a write into
    /// the developer's own data directory.
    #[test]
    #[serial]
    fn a_custom_write_without_a_data_dir_is_refused_in_tests() {
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let profile = save_custom_profile(&sample_profile_data("Leak", "prompt"));
        let persona = save_persona_override("builtin-x", "Leak");
        if let Some(value) = previous {
            crate::core::child_env::set_var("KRONN_DATA_DIR", value);
        }
        assert!(profile.unwrap_err().contains("real Kronn data directory"));
        assert!(persona.unwrap_err().contains("real Kronn data directory"));
    }

    #[test]
    #[serial]
    fn all_persona_names_are_unique() {
        // Builtins only: an isolated data dir, never the developer's own profiles.
        let dir = scratch_config_dir("persona-names");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);
        let profiles = list_all_profiles();
        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        let mut names: Vec<&str> = profiles.iter().map(|p| p.persona_name.as_str()).collect();
        let count_before = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count_before, "Duplicate persona names found");
    }

    #[test]
    fn bootstrap_includes_entrepreneur() {
        // The bootstrap discussion should include the entrepreneur profile.
        // This is a documentation test — the actual code is in api/projects.rs
        // but we verify the profile exists and is usable.
        let profile = get_profile("entrepreneur");
        assert!(
            profile.is_some(),
            "entrepreneur profile must exist for bootstrap"
        );
        assert_eq!(profile.unwrap().category, ProfileCategory::Business);
    }

    #[test]
    fn entrepreneur_has_unique_persona_and_engine() {
        let p = get_profile("entrepreneur").expect("entrepreneur must exist");
        assert_eq!(
            p.persona_name, "Lea",
            "Entrepreneur persona should be Lea (not Max)"
        );
        assert!(
            p.default_engine.is_some(),
            "Entrepreneur must have default_engine"
        );
        // No other profile should share the name "Lea"
        let all = list_all_profiles();
        let lea_count = all.iter().filter(|p| p.persona_name == "Lea").count();
        assert_eq!(lea_count, 1, "Only entrepreneur should be named Lea");
    }

    #[test]
    fn game_developer_has_default_engine() {
        let p = get_profile("game-developer").expect("game-developer must exist");
        assert!(
            p.default_engine.is_some(),
            "Game Developer must have default_engine"
        );
    }

    #[test]
    fn qa_engineer_is_technical_category() {
        let p = get_profile("qa-engineer").expect("qa-engineer must exist");
        assert_eq!(
            p.category,
            ProfileCategory::Technical,
            "QA Engineer should be Technical, not Business"
        );
    }

    #[test]
    fn multi_profile_synthesis_label_is_english() {
        // The synthesis label should be language-neutral (English)
        let prompt = build_profiles_prompt(&["architect".into(), "tech-lead".into()]);
        assert!(
            prompt.contains("Synthesis"),
            "Multi-profile prompt should use 'Synthesis' (English)"
        );
        assert!(
            !prompt.contains("Synthese"),
            "Should NOT use French 'Synthese'"
        );
    }

    #[test]
    fn get_profile_found() {
        let profile = get_profile("architect");
        assert!(profile.is_some());
        assert_eq!(profile.unwrap().name, "Architect");
    }

    #[test]
    fn get_profile_not_found() {
        let profile = get_profile("nonexistent-profile");
        assert!(profile.is_none());
    }

    #[test]
    fn build_profile_prompt_found() {
        let prompt = build_profile_prompt("architect");
        assert!(prompt.contains("=== Agent Profile: Architect"));
        assert!(prompt.contains("Software Architect"));
    }

    #[test]
    fn build_profile_prompt_not_found() {
        let prompt = build_profile_prompt("nonexistent");
        assert!(prompt.is_empty());
    }

    #[test]
    fn parse_frontmatter_valid() {
        let raw = "---\nname: Test\nrole: Tester\navatar: 🧪\ncolor: \"#ff0000\"\ncategory: technical\nbuiltin: false\n---\nYou are a test agent.";
        let profile = parse_profile_markdown("test", raw, false).unwrap();
        assert_eq!(profile.name, "Test");
        assert_eq!(profile.role, "Tester");
        assert_eq!(profile.avatar, "🧪");
        assert_eq!(profile.color, "#ff0000");
        assert_eq!(profile.category, ProfileCategory::Technical);
        assert_eq!(profile.persona_prompt, "You are a test agent.");
        assert!(!profile.is_builtin);
    }

    #[test]
    fn parse_frontmatter_with_default_engine() {
        let raw = "---\nname: X\nrole: R\navatar: A\ncolor: \"#000\"\ncategory: meta\ndefault_engine: claude-code\n---\ncontent";
        let profile = parse_profile_markdown("x", raw, false).unwrap();
        assert_eq!(profile.default_engine, Some("claude-code".to_string()));
    }

    #[test]
    fn parse_frontmatter_missing_yields_none() {
        let raw = "No frontmatter here.";
        assert!(parse_profile_markdown("bad", raw, false).is_none());
    }

    #[test]
    fn parse_frontmatter_no_name_yields_none() {
        let raw = "---\nrole: R\navatar: A\ncolor: \"#000\"\ncategory: meta\n---\ncontent";
        assert!(parse_profile_markdown("bad", raw, false).is_none());
    }

    #[test]
    fn delete_builtin_profile_rejected() {
        let result = delete_custom_profile("architect");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("builtin"));
    }

    // Regression guard: the compact profile prompt MUST carry the persona
    // identity (name + role) so that callers using it as a fallback when
    // native agent files don't get auto-loaded (see EW-7189) still push
    // the persona into the model context. A silent empty result would
    // re-introduce the "translator activated but ignored" bug.
    #[test]
    fn build_profiles_prompt_compact_includes_persona_and_role() {
        let prompt = build_profiles_prompt_compact(&["translator".into()]);
        assert!(
            !prompt.is_empty(),
            "compact prompt must not be empty for a known profile"
        );
        assert!(prompt.contains("Lin"), "persona_name missing: {}", prompt);
        assert!(
            prompt.to_lowercase().contains("translator"),
            "role missing: {}",
            prompt
        );
    }

    #[test]
    fn build_profiles_prompt_compact_empty_for_no_ids() {
        assert!(build_profiles_prompt_compact(&[]).is_empty());
    }
}
