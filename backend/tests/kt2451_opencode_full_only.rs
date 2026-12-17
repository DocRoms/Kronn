//! KT-2451 — OpenCode starts only at Accès complet. Its own configuration
//! allows every tool, so Kronn's permission broker is never asked, and no
//! system sandbox holds it: below Full, every route is refused before a spawn
//! (`opencode_is_refused_before_any_spawn_below_full_access`, in the runner's tests).

use kronn::agents::runner::{NATIVE_FULL_ACCESS_REQUIRED, NATIVE_FULL_LEVEL_REQUIRED};
use kronn::core::access::{
    AccessSource, Confinement, EffectiveAccess, ProjectInput, ProjectKind, Reason,
};
use kronn::models::discussion_scope::{
    edit_access_with, CheckoutState, CodeEdit, EditAccess, EditBlock, ScopeAccess,
};
use kronn::models::{AgentType, TrustLevel, TrustScope};

fn room_access(agent: &AgentType, level: TrustLevel) -> EffectiveAccess {
    let source = AccessSource {
        scope: TrustScope::Room,
        id: Some("room".into()),
        agent_exception: false,
        migrated: false,
    };
    let own = ProjectInput {
        project_id: Some("own".into()),
        kind: ProjectKind::Own,
        checkout: CheckoutState::Openable,
        overlaps_kronn_data: false,
    };
    kronn::core::access_launch::discussion_access(agent, (level, source, level), true, &[own])
}

// The access decision says it: below Full nothing launches OpenCode, and the
// record names why rather than a broker that would not hold it.
#[test]
fn opencode_below_full_access_is_not_launchable_and_says_why() {
    for level in [TrustLevel::Standard, TrustLevel::Trusted] {
        let access = room_access(&AgentType::OpenCode, level);
        assert_eq!(
            access.launchable,
            Err(Reason::NativeFullLevelRequired),
            "{level:?}"
        );
        assert_ne!(access.confinement, Confinement::Broker, "{level:?}");
        assert_eq!(access.record().reasons, vec!["native_full_level_required"]);
    }
    let full = room_access(&AgentType::OpenCode, TrustLevel::Full);
    assert_eq!(full.launchable, Ok(()));
    assert_eq!(full.confinement, Confinement::None);
    // Another native runtime keeps its broker below Full.
    let gemini = room_access(&AgentType::GeminiCli, TrustLevel::Standard);
    assert_eq!(
        (gemini.launchable, gemini.confinement),
        (Ok(()), Confinement::Broker)
    );
    // The room's project panel never says OpenCode edits a granted project below Full.
    for confined in [false, true] {
        let edit = edit_access_with(
            &AgentType::OpenCode,
            false,
            confined,
            ScopeAccess::Code,
            CheckoutState::Openable,
        );
        assert_eq!(edit, EditAccess::Blocked(EditBlock::FullLevelRequired));
        assert_eq!(CodeEdit::from(edit), CodeEdit::FullLevelRequired);
    }
}

// The user reads the refusal in their language, with the level to choose.
#[test]
fn the_refusal_names_full_access_in_each_language() {
    use kronn::agents::runner::{native_full_level_refusal_in, native_refusal_in};
    let agent = AgentType::OpenCode;
    for (language, level) in [
        ("fr", "Accès complet"),
        ("en", "Full access"),
        ("es", "Acceso total"),
        ("zh", "完全访问"),
    ] {
        let text = native_full_level_refusal_in(&agent, language);
        assert!(text.contains(level) && text.contains("OpenCode"), "{text}");
        let runner_error = format!("{NATIVE_FULL_ACCESS_REQUIRED}: {NATIVE_FULL_LEVEL_REQUIRED}");
        assert_eq!(native_refusal_in(&runner_error, &agent, language), text);
    }
    // The enable refusal keeps its own words.
    let enable = native_refusal_in(NATIVE_FULL_ACCESS_REQUIRED, &agent, "fr");
    assert!(enable.contains("native_not_enabled"), "{enable}");
}
