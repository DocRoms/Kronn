//! The ordered audit documents and their locations for a project.

#[derive(Clone, Copy)]
pub struct AnalysisStep {
    pub target_file: &'static str,
    pub prompt: &'static str,
    /// Source file patterns to hash for drift detection.
    /// Special values: "__GIT_SOURCE_TREE__" (F27 content+structure fingerprint of the
    /// source tree, excluding Kronn outputs — the preferred whole-repo signal);
    /// "__GIT_HEAD__"/"__GIT_LS_FILES__" (legacy, kept for back-compat only).
    /// Glob patterns: "*.json", ".github/workflows/*"
    /// Empty = step is excluded from drift detection.
    pub sources: &'static [&'static str],
}

pub const ANALYSIS_STEPS: &[AnalysisStep] = &[
    // Step 1: Project analysis + index
    AnalysisStep {
        target_file: "docs/AGENTS.md",
        prompt: include_str!("../api/audit/prompts/step1-project-index.md"),
        sources: &[
            "README.md",
            "package.json",
            "Cargo.toml",
            "composer.json",
            "go.mod",
            "docker-compose.yml",
            "Makefile",
            "Dockerfile",
        ],
    },
    // Step 2: Glossary (early — defines vocabulary for subsequent steps)
    AnalysisStep {
        target_file: "docs/glossary.md",
        prompt: include_str!("../api/audit/prompts/step2-glossary.md"),
        // The vocabulary of the code: the baseline records the tree it was
        // written from, so a refresh of an unchanged tree is known unchanged.
        sources: &["__GIT_SOURCE_TREE__"],
    },
    // Step 3: Repo map
    AnalysisStep {
        target_file: "docs/repo-map.md",
        prompt: include_str!("../api/audit/prompts/step3-repo-map.md"),
        sources: &["__GIT_SOURCE_TREE__"],
    },
    // Step 4: Coding rules
    AnalysisStep {
        target_file: "docs/coding-rules.md",
        prompt: include_str!("../api/audit/prompts/step4-coding-rules.md"),
        sources: &[
            "package.json",
            "Cargo.toml",
            "tsconfig.json",
            "rustfmt.toml",
            "pyproject.toml",
        ],
    },
    // Step 5: Testing & quality
    AnalysisStep {
        target_file: "docs/testing-quality.md",
        prompt: include_str!("../api/audit/prompts/step5-testing-quality.md"),
        sources: &["package.json", "Cargo.toml", "pyproject.toml"],
    },
    // Step 6: Architecture overview
    AnalysisStep {
        target_file: "docs/architecture/overview.md",
        prompt: include_str!("../api/audit/prompts/step6-architecture.md"),
        sources: &[
            "docker-compose.yml",
            "src/main.*",
            "src/lib.*",
            "src/index.*",
        ],
    },
    // Step 7: Debug operations
    AnalysisStep {
        target_file: "docs/operations/debug-operations.md",
        prompt: include_str!("../api/audit/prompts/step7-debug-operations.md"),
        sources: &["docker-compose.yml", "Makefile", "Dockerfile"],
    },
    // Step 8: Inconsistencies & tech debt
    //
    // The deterministic baseline lives in `core::audit_baseline` detectors
    // (injected as signals, disposition enforced by validation.rs) and the
    // stack-specific items in `core::audit_ecosystems`; this prompt keeps what
    // needs judgement. Sections: A baseline, B dimensions, C priors, D output.
    AnalysisStep {
        target_file: "docs/inconsistencies-tech-debt.md",
        prompt: include_str!("../api/audit/prompts/step8-tech-debt.md"),
        sources: &["__GIT_SOURCE_TREE__"],
    },
    // Step 9: Final review + fill decisions.md
    //
    // Step 9 has a *real* target_file (`docs/decisions.md`) so the
    // validate_step_output guard catches the case where the
    // agent forgets it. The prompt is a TWO-PHASE pass:
    //   (1) Final quality review across current routed docs (reports excluded).
    //   (2) Fill docs/decisions.md with intentional architectural
    //       choices observed during steps 1-8 (kept out of the tech-debt
    //       prompt, where it sat 200 lines deep and was systematically
    //       forgotten).
    //
    // The two phases are deliberately ordered: review first (catches
    // contradictions + cleans up markers), then decisions.md (last
    // free-form write where the agent has the full picture).
    AnalysisStep {
        target_file: "docs/decisions.md",
        prompt: include_str!("../api/audit/prompts/step9-final-review.md"),
        sources: &["__GIT_SOURCE_TREE__"],
    },
];

// ─── Specialized audit kinds (0.8.2 "Design C") ──────────────────────────
//
// Each focused kind reuses Step 8's prompt scaffolding but narrows the
// scope. The Full foundation pipeline keeps all 9 steps. Specialized kinds skip
// the docs-generation steps (1-8) because the user only wants a focused
// re-scan, and they emit findings into a *named* tech-debt index file
// per kind (e.g. `docs/inconsistencies-security.md`) so they don't
// clobber the Full audit's `docs/inconsistencies-tech-debt.md`.
//
// Drift reports checksum mismatches without rewriting documentation.
// The other focused kinds emit their dimension-specific findings.

pub const DRIFT_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "REVIEW",
    prompt: include_str!("../api/audit/prompts/drift.md"),
    sources: &["docs/checksums.json"],
}];

pub const SECURITY_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-security.md",
    prompt: include_str!("../api/audit/prompts/security.md"),
    sources: &[
        "docker-compose.yml",
        "Dockerfile",
        ".github/workflows",
        ".gitlab-ci.yml",
        "package.json",
        "composer.json",
        "Cargo.toml",
        ".env",
        ".env.dist",
        ".env.example",
    ],
}];

pub const DOCKER_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-docker.md",
    prompt: include_str!("../api/audit/prompts/docker.md"),
    sources: &[
        "Dockerfile",
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yaml",
        "compose.yml",
        ".dockerignore",
    ],
}];

pub const PERFORMANCE_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-performance.md",
    prompt: include_str!("../api/audit/prompts/performance.md"),
    sources: &["__GIT_SOURCE_TREE__"],
}];

pub const ACCESSIBILITY_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-accessibility.md",
    prompt: include_str!("../api/audit/prompts/accessibility.md"),
    sources: &["__GIT_SOURCE_TREE__"],
}];

pub const RGAA_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-rgaa.md",
    prompt: include_str!("../api/audit/prompts/rgaa.md"),
    sources: &[],
}];

pub const DATABASE_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-database.md",
    prompt: include_str!("../api/audit/prompts/database.md"),
    sources: &["__GIT_SOURCE_TREE__"],
}];

pub const API_DESIGN_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-api.md",
    prompt: include_str!("../api/audit/prompts/api-design.md"),
    sources: &["__GIT_SOURCE_TREE__"],
}];

/// Dispatch table for `LaunchAuditRequest.kind`. Returns the step
/// slice to drive the agent through. For `Custom`, callers should
/// inline the user-supplied prompt rather than going through this fn.
/// 0.9.0 — Code quality & maintainability. Born from the DOCROMS_WEB
/// dogfooding: a Full audit surfaced docs & infra debt but zero findings
/// about the CODE (templates, styles, backend smells) — "un audit qui ne
/// sort pas de soucis de qualité de code, c'est super limité".
pub const CODE_QUALITY_STEPS: &[AnalysisStep] = &[AnalysisStep {
    target_file: "docs/inconsistencies-code-quality.md",
    prompt: include_str!("../api/audit/prompts/code-quality.md"),
    sources: &["__GIT_SOURCE_TREE__"],
}];

/// The chain for `kind` with every target, source and prompt rewritten under
/// the project's docs root (KT-1192). Identity for `docs/`.
pub fn steps_for(
    kind: crate::models::AuditKind,
    docs_root: &crate::core::docs_location::DocsRoot,
) -> Vec<AnalysisStep> {
    relocate_steps(assemble_chained_steps(kind), docs_root)
}

pub(crate) fn relocate_steps(
    steps: Vec<AnalysisStep>,
    docs_root: &crate::core::docs_location::DocsRoot,
) -> Vec<AnalysisStep> {
    if docs_root.is_default() {
        return steps;
    }
    steps
        .into_iter()
        .map(|step| AnalysisStep {
            target_file: docs_root.relocate_static(step.target_file),
            prompt: docs_root.relocate_static(step.prompt),
            sources: relocate_sources(step.sources, docs_root),
        })
        .collect()
}

fn relocate_sources(
    sources: &'static [&'static str],
    docs_root: &crate::core::docs_location::DocsRoot,
) -> &'static [&'static str] {
    if !sources.iter().any(|s| docs_root.relocate(s) != *s) {
        return sources;
    }
    // Interned like the strings: one slice per (root, source list).
    type Interned = std::collections::HashMap<(String, usize), &'static [&'static str]>;
    static SLICES: std::sync::LazyLock<std::sync::Mutex<Interned>> =
        std::sync::LazyLock::new(Default::default);
    let key = (docs_root.rel().to_string(), sources.as_ptr() as usize);
    let mut cache = SLICES.lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(key).or_insert_with(|| {
        let relocated: Vec<&'static str> = sources
            .iter()
            .map(|s| docs_root.relocate_static(s))
            .collect();
        Box::leak(relocated.into_boxed_slice())
    })
}

pub fn assemble_chained_steps(kind: crate::models::AuditKind) -> Vec<AnalysisStep> {
    use crate::models::AuditKind;
    if !matches!(kind, AuditKind::Full) {
        return kind_to_steps(kind).to_vec();
    }
    let mut chain = ANALYSIS_STEPS.to_vec();
    for sub in [
        AuditKind::Security,
        AuditKind::Docker,
        AuditKind::Performance,
        AuditKind::Accessibility,
        AuditKind::Database,
        AuditKind::ApiDesign,
        AuditKind::CodeQuality,
    ] {
        chain.extend_from_slice(kind_to_steps(sub));
    }
    chain
}

/// Whether a chained step can be refreshed via partial-audit: only steps
/// with a REAL docs/ target are verifiable post-run — the synthetic REVIEW
/// pseudo-step (no file) would pass the validator on exit code 0 alone.
pub fn partial_selectable(
    step: &AnalysisStep,
    docs_root: &crate::core::docs_location::DocsRoot,
) -> bool {
    step.target_file != "REVIEW"
        && !step.target_file.is_empty()
        && docs_root.contains(step.target_file)
}

/// The chain step a partial refresh fills a template page with (KT-2473): the
/// step it is the target of, else the step it is a companion of, else the docs
/// entry's step, whose index routes to every page. `within` is under the root.
pub fn template_page_step(
    chain: &[AnalysisStep],
    docs_root: &crate::core::docs_location::DocsRoot,
    within: &str,
) -> Option<usize> {
    let step_of = |within: &str| {
        let target = docs_root.path(within);
        chain
            .iter()
            .position(|s| s.target_file == target && partial_selectable(s, docs_root))
            .map(|i| i + 1)
    };
    step_of(within)
        .or_else(|| companion_owner(within).and_then(step_of))
        .or_else(|| step_of("AGENTS.md"))
}

pub fn kind_to_steps(kind: crate::models::AuditKind) -> &'static [AnalysisStep] {
    use crate::models::AuditKind;
    match kind {
        AuditKind::Full => ANALYSIS_STEPS,
        AuditKind::Drift => DRIFT_STEPS,
        AuditKind::Security => SECURITY_STEPS,
        AuditKind::Docker => DOCKER_STEPS,
        AuditKind::Performance => PERFORMANCE_STEPS,
        AuditKind::Accessibility => ACCESSIBILITY_STEPS,
        AuditKind::Rgaa => RGAA_STEPS,
        AuditKind::Database => DATABASE_STEPS,
        AuditKind::ApiDesign => API_DESIGN_STEPS,
        AuditKind::CodeQuality => CODE_QUALITY_STEPS,
        // Custom is handled at the call site: it builds a one-off
        // AnalysisStep from req.custom_prompt rather than using a const.
        AuditKind::Custom => &[],
    }
}

/// The commit-conventions document, under the docs root.
pub const COMMITS_DOC: &str = "workflow/commits.md";

/// KT-1387 — documents a step must fill besides its target file, under the
/// docs root. The coding-rules step owns the commit conventions: one sample
/// of the A/B left `workflow/commits.md` as the untouched template.
pub fn companion_docs(within_root: &str) -> &'static [&'static str] {
    COMPANIONS
        .iter()
        .find(|(target, _)| *target == within_root)
        .map_or(&[], |(_, companions)| *companions)
}

const COMPANIONS: &[(&str, &[&str])] = &[("coding-rules.md", &[COMMITS_DOC])];

/// The target, under the docs root, whose step fills `within_root` as a companion.
pub fn companion_owner(within_root: &str) -> Option<&'static str> {
    COMPANIONS
        .iter()
        .find(|(_, companions)| companions.contains(&within_root))
        .map(|(target, _)| *target)
}
