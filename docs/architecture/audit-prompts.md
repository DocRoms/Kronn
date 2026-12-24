# Audit prompt sources

Static audit instructions live in `backend/src/api/audit/prompts/` as Markdown
files embedded at compile time with `include_str!`. Rust still defines step
ordering, target files, source patterns, and dynamic prompt assembly. The
anti-hallucination section remains shared with the bootstrap template through
the existing synchronization test.
[src: file: backend/src/api/audit/mod.rs:190#PROMPT_PREAMBLE]
[src: file: backend/src/core/anti_hallu_step.rs:39-40#ANTI_HALLU_SECTION_BODY]
[src: file: backend/src/core/audit_steps.rs:16#ANALYSIS_STEPS]

The extraction preserves prompt bytes, including whitespace. Validation-card
instructions and briefing prompts retain their three existing locales; Rust
still substitutes the briefing values at the call site.
[src: file: backend/src/api/audit/helpers.rs:844-860#validation_card_protocol]
[src: file: backend/src/api/audit/helpers.rs:1005-1025#build_briefing_review_prompt@use]
[src: file: backend/src/api/audit/helpers.rs:1059-1067#build_briefing_legacy_prompt]

The Drift prompt asks the agent to report checksum mismatches without rewriting
documentation. Its title no longer describes an unfinished placeholder; this
prompt is separate from the deterministic drift API.
[src: file: backend/src/api/audit/prompts/drift.md:1-2]

Prompt contract tests continue to exercise the embedded strings rather than
separate copies of the Markdown content.
[src: file: backend/src/api/audit/mod.rs:700-712#drift_kind_consumes_checksums]
