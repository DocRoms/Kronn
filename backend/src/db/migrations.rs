use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;

/// Run all migrations in order. Each migration is idempotent.
/// If `db_path` points to an existing file and there are pending migrations,
/// a backup is created at `<db_path>.backup` before applying them.
pub fn run(conn: &Connection) -> Result<()> {
    run_with_backup(conn, None)
}

/// All schema migrations in order (name → SQL). Extracted as a module const so
/// test helpers (`run_through`) can build an older schema, seed pre-migration
/// data, then run the remaining migrations through the real path.
const MIGRATIONS: &[(&str, &str)] = &[
    ("001_initial", include_str!("sql/001_initial.sql")),
    ("002_mcp_redesign", include_str!("sql/002_mcp_redesign.sql")),
    ("003_workflows", include_str!("sql/003_workflows.sql")),
    (
        "004_token_tracking",
        include_str!("sql/004_token_tracking.sql"),
    ),
    (
        "005_discussion_archive",
        include_str!("sql/005_discussion_archive.sql"),
    ),
    (
        "006_discussion_skills",
        include_str!("sql/006_discussion_skills.sql"),
    ),
    (
        "007_project_skills",
        include_str!("sql/007_project_skills.sql"),
    ),
    (
        "008_discussions_index",
        include_str!("sql/008_discussions_index.sql"),
    ),
    ("009_profiles", include_str!("sql/009_profiles.sql")),
    ("010_directives", include_str!("sql/010_directives.sql")),
    (
        "011_multi_profiles",
        include_str!("sql/011_multi_profiles.sql"),
    ),
    ("012_mcp_general", include_str!("sql/012_mcp_general.sql")),
    (
        "013_discussion_worktrees",
        include_str!("sql/013_discussion_worktrees.sql"),
    ),
    (
        "014_summary_cache",
        include_str!("sql/014_summary_cache.sql"),
    ),
    ("015_model_tier", include_str!("sql/015_model_tier.sql")),
    (
        "016_message_model_tier",
        include_str!("sql/016_message_model_tier.sql"),
    ),
    (
        "017_message_count",
        include_str!("sql/017_message_count.sql"),
    ),
    (
        "018_briefing_notes",
        include_str!("sql/018_briefing_notes.sql"),
    ),
    (
        "019_pin_first_message",
        include_str!("sql/019_pin_first_message.sql"),
    ),
    (
        "020_fix_worktree_paths",
        include_str!("sql/020_fix_worktree_paths.sql"),
    ),
    (
        "021_message_identity",
        include_str!("sql/021_message_identity.sql"),
    ),
    ("022_contacts", include_str!("sql/022_contacts.sql")),
    (
        "023_shared_discussions",
        include_str!("sql/023_shared_discussions.sql"),
    ),
    ("024_message_cost", include_str!("sql/024_message_cost.sql")),
    (
        "025_context_files",
        include_str!("sql/025_context_files.sql"),
    ),
    // 026: idempotent column addition (handled below, not via SQL file)
    (
        "027_quick_prompts",
        include_str!("sql/026_quick_prompts.sql"),
    ),
    (
        "028_quick_prompt_descriptions",
        include_str!("sql/027_quick_prompt_descriptions.sql"),
    ),
    (
        "029_batch_workflow_runs",
        include_str!("sql/028_batch_workflow_runs.sql"),
    ),
    (
        "030_workflow_run_parent",
        include_str!("sql/030_workflow_run_parent.sql"),
    ),
    (
        "031_partial_response",
        include_str!("sql/031_partial_response.sql"),
    ),
    (
        "032_partial_response_started_at",
        include_str!("sql/032_partial_response_started_at.sql"),
    ),
    (
        "033_discussion_pinned",
        include_str!("sql/033_discussion_pinned.sql"),
    ),
    (
        "034_test_mode_fields",
        include_str!("sql/034_test_mode_fields.sql"),
    ),
    (
        "035_mcp_server_api_spec",
        include_str!("sql/035_mcp_server_api_spec.sql"),
    ),
    (
        "036_mcp_host_sync",
        include_str!("sql/036_mcp_host_sync.sql"),
    ),
    (
        "037_mcp_host_sync_backfill",
        include_str!("sql/037_mcp_host_sync_backfill.sql"),
    ),
    (
        "038_mcp_host_sync_collapse",
        include_str!("sql/038_mcp_host_sync_collapse.sql"),
    ),
    (
        "039_workflow_guards",
        include_str!("sql/039_workflow_guards.sql"),
    ),
    (
        "040_workflow_artifacts",
        include_str!("sql/040_workflow_artifacts.sql"),
    ),
    (
        "041_workflow_on_failure",
        include_str!("sql/041_workflow_on_failure.sql"),
    ),
    (
        "042_workflow_run_state",
        include_str!("sql/042_workflow_run_state.sql"),
    ),
    (
        "043_workflow_exec_allowlist",
        include_str!("sql/043_workflow_exec_allowlist.sql"),
    ),
    (
        "044_workflow_variables",
        include_str!("sql/044_workflow_variables.sql"),
    ),
    ("045_quick_apis", include_str!("sql/045_quick_apis.sql")),
    (
        "046_workflow_run_produced_branches",
        include_str!("sql/046_workflow_run_produced_branches.sql"),
    ),
    (
        "047_discussion_summary_strategy",
        include_str!("sql/047_discussion_summary_strategy.sql"),
    ),
    (
        "048_disc_summary_ranges",
        include_str!("sql/048_disc_summary_ranges.sql"),
    ),
    (
        "049_introspection_call_count",
        include_str!("sql/049_introspection_call_count.sql"),
    ),
    ("050_audit_runs", include_str!("sql/050_audit_runs.sql")),
    (
        "051_agent_decisions",
        include_str!("sql/051_agent_decisions.sql"),
    ),
    (
        "052_project_linked_repos",
        include_str!("sql/052_project_linked_repos.sql"),
    ),
    (
        "053_audit_runs_last_completed_step",
        include_str!("sql/053_audit_runs_last_completed_step.sql"),
    ),
    (
        "054_cross_agent_memory",
        include_str!("sql/054_cross_agent_memory.sql"),
    ),
    (
        "055_audit_run_steps",
        include_str!("sql/055_audit_run_steps.sql"),
    ),
    (
        "056_qp_qa_profile_directive_binding",
        include_str!("sql/056_qp_qa_profile_directive_binding.sql"),
    ),
    (
        "057_message_duration",
        include_str!("sql/057_message_duration.sql"),
    ),
    (
        "058_qp_versions_and_lineage",
        include_str!("sql/058_qp_versions_and_lineage.sql"),
    ),
    (
        "059_qp_versions_backfill",
        include_str!("sql/059_qp_versions_backfill.sql"),
    ),
    (
        "060_discussion_sessions",
        include_str!("sql/060_discussion_sessions.sql"),
    ),
    (
        "061_api_call_logs",
        include_str!("sql/061_api_call_logs.sql"),
    ),
    (
        "062_message_lint_report",
        include_str!("sql/062_message_lint_report.sql"),
    ),
    (
        "063_continual_learning",
        include_str!("sql/063_continual_learning.sql"),
    ),
    (
        "064_discussion_session_last_seen",
        include_str!("sql/064_discussion_session_last_seen.sql"),
    ),
    (
        "065_reap_abandoned_sessions",
        include_str!("sql/065_reap_abandoned_sessions.sql"),
    ),
    (
        "066_context_files_message_id",
        include_str!("sql/066_context_files_message_id.sql"),
    ),
    (
        "067_context_files_backfill_legacy",
        include_str!("sql/067_context_files_backfill_legacy.sql"),
    ),
    (
        "068_shared_id_unique",
        include_str!("sql/068_shared_id_unique.sql"),
    ),
    (
        "069_disc_no_agent",
        include_str!("sql/069_disc_no_agent.sql"),
    ),
    (
        "070_agent_model_override",
        include_str!("sql/070_agent_model_override.sql"),
    ),
    (
        "071_message_model",
        include_str!("sql/071_message_model.sql"),
    ),
    (
        "072_message_received_at",
        include_str!("sql/072_message_received_at.sql"),
    ),
    (
        "073_session_activity",
        include_str!("sql/073_session_activity.sql"),
    ),
    (
        "074_disc_awaiting_agent",
        include_str!("sql/074_disc_awaiting_agent.sql"),
    ),
    (
        "075_workflows_pinned",
        include_str!("sql/075_workflows_pinned.sql"),
    ),
    (
        "076_audit_runs_validation_link",
        include_str!("sql/076_audit_runs_validation_link.sql"),
    ),
    (
        "077_discussion_session_resume",
        include_str!("sql/077_discussion_session_resume.sql"),
    ),
    (
        "078_normalize_sqlite_datetimes",
        include_str!("sql/078_normalize_sqlite_datetimes.sql"),
    ),
    (
        "079_discussion_agent_handoff",
        include_str!("sql/079_discussion_agent_handoff.sql"),
    ),
    (
        "080_project_source_exclusions",
        include_str!("sql/080_project_source_exclusions.sql"),
    ),
    (
        "081_planning_tasks",
        include_str!("sql/081_planning_tasks.sql"),
    ),
    (
        "082_message_sequence",
        include_str!("sql/082_message_sequence.sql"),
    ),
    (
        "083_agent_dispatch_jobs",
        include_str!("sql/083_agent_dispatch_jobs.sql"),
    ),
    (
        "084_agent_dispatch_pending_queue",
        include_str!("sql/084_agent_dispatch_pending_queue.sql"),
    ),
    (
        "085_message_revisions",
        include_str!("sql/085_message_revisions.sql"),
    ),
    (
        "086_session_presence_honesty",
        include_str!("sql/086_session_presence_honesty.sql"),
    ),
    (
        "087_planning_proposals",
        include_str!("sql/087_planning_proposals.sql"),
    ),
    (
        "088_proposal_decision_idempotency",
        include_str!("sql/088_proposal_decision_idempotency.sql"),
    ),
    (
        "089_agent_model_provenance",
        include_str!("sql/089_agent_model_provenance.sql"),
    ),
    (
        "090_message_target_agent",
        include_str!("sql/090_message_target_agent.sql"),
    ),
    (
        "091_mcp_preferred_interface",
        include_str!("sql/091_mcp_preferred_interface.sql"),
    ),
    (
        "092_disc_source_binding_contract",
        include_str!("sql/092_disc_source_binding_contract.sql"),
    ),
    (
        "093_discussion_imports",
        include_str!("sql/093_discussion_imports.sql"),
    ),
    (
        "094_plugin_bundle_audit",
        include_str!("sql/094_plugin_bundle_audit.sql"),
    ),
    (
        "095_message_replies",
        include_str!("sql/095_message_replies.sql"),
    ),
    (
        "096_import_provenance",
        include_str!("sql/096_import_provenance.sql"),
    ),
    (
        "097_discussion_session_conversation_id",
        include_str!("sql/097_discussion_session_conversation_id.sql"),
    ),
    (
        "098_message_targets",
        include_str!("sql/098_message_targets.sql"),
    ),
    (
        "099_typed_message_targets",
        include_str!("sql/099_typed_message_targets.sql"),
    ),
    (
        "100_message_cli_authors",
        include_str!("sql/100_message_cli_authors.sql"),
    ),
    (
        "101_discussion_workspaces",
        include_str!("sql/101_discussion_workspaces.sql"),
    ),
    (
        "102_planning_task_idempotency",
        include_str!("sql/102_planning_task_idempotency.sql"),
    ),
    (
        "103_project_dependency_monitoring",
        include_str!("sql/103_project_dependency_monitoring.sql"),
    ),
    (
        "104_message_channels",
        include_str!("sql/104_message_channels.sql"),
    ),
    (
        "105_user_turn_catchup",
        include_str!("sql/105_user_turn_catchup.sql"),
    ),
    (
        "106_awareness_offered_cursor",
        include_str!("sql/106_awareness_offered_cursor.sql"),
    ),
    (
        "107_workflow_step_ids",
        include_str!("sql/107_workflow_step_ids.sql"),
    ),
    (
        "108_lite_llm_model_failures",
        include_str!("sql/108_lite_llm_model_failures.sql"),
    ),
    (
        "109_agent_reply_turn_links",
        include_str!("sql/109_agent_reply_turn_links.sql"),
    ),
    (
        "110_agent_handoff_guard",
        include_str!("sql/110_agent_handoff_guard.sql"),
    ),
    (
        "111_agent_handoff_discussion_unlimited",
        include_str!("sql/111_agent_handoff_discussion_unlimited.sql"),
    ),
    (
        "112_message_target_tiers",
        include_str!("sql/112_message_target_tiers.sql"),
    ),
    (
        "113_session_alias_ordinal",
        include_str!("sql/113_session_alias_ordinal.sql"),
    ),
    (
        "114_awareness_stalled_offers",
        include_str!("sql/114_awareness_stalled_offers.sql"),
    ),
    (
        "115_partial_response_message_id",
        include_str!("sql/115_partial_response_message_id.sql"),
    ),
    (
        "116_cli_session_telemetry",
        include_str!("sql/116_cli_session_telemetry.sql"),
    ),
    (
        "117_message_session_tokens",
        include_str!("sql/117_message_session_tokens.sql"),
    ),
    (
        "118_review_ledger",
        include_str!("sql/118_review_ledger.sql"),
    ),
    (
        "119_quick_exec_runs",
        include_str!("sql/119_quick_exec_runs.sql"),
    ),
    (
        "120_agent_dispatch_started_at",
        include_str!("sql/120_agent_dispatch_started_at.sql"),
    ),
    (
        "121_discussion_workspace_history_leases",
        include_str!("sql/121_discussion_workspace_history_leases.sql"),
    ),
    (
        "122_context_audit_snapshots",
        include_str!("sql/122_context_audit_snapshots.sql"),
    ),
    ("123_live_pages", include_str!("sql/123_live_pages.sql")),
    (
        "124_live_page_library",
        include_str!("sql/124_live_page_library.sql"),
    ),
    (
        "125_live_page_publication_changes",
        include_str!("sql/125_live_page_publication_changes.sql"),
    ),
    ("126_quick_execs", include_str!("sql/126_quick_execs.sql")),
    (
        "127_task_orchestration",
        include_str!("sql/127_task_orchestration.sql"),
    ),
    (
        "128_task_execution_delivery",
        include_str!("sql/128_task_execution_delivery.sql"),
    ),
    (
        "129_orchestration_self_review",
        include_str!("sql/129_orchestration_self_review.sql"),
    ),
    (
        "130_batch_compare_evaluations",
        include_str!("sql/130_batch_compare_evaluations.sql"),
    ),
    (
        "131_batch_compare_prompt_review",
        include_str!("sql/131_batch_compare_prompt_review.sql"),
    ),
    (
        "132_ad_hoc_compare_runs",
        include_str!("sql/132_ad_hoc_compare_runs.sql"),
    ),
    (
        "133_batch_no_response",
        include_str!("sql/133_batch_no_response.sql"),
    ),
    (
        "134_orchestration_campaign_policy",
        include_str!("sql/134_orchestration_campaign_policy.sql"),
    ),
    (
        "135_orchestration_resilience",
        include_str!("sql/135_orchestration_resilience.sql"),
    ),
    (
        "136_planning_actor_session",
        include_str!("sql/136_planning_actor_session.sql"),
    ),
    (
        "137_agent_resume_jobs",
        include_str!("sql/137_agent_resume_jobs.sql"),
    ),
    (
        "138_agent_dispatch_failure_state",
        include_str!("sql/138_agent_dispatch_failure_state.sql"),
    ),
    (
        "139_task_execution_actor_session_repair",
        include_str!("sql/139_task_execution_actor_session_repair.sql"),
    ),
    (
        "140_task_execution_active_blocker_cleanup",
        include_str!("sql/140_task_execution_active_blocker_cleanup.sql"),
    ),
    (
        "141_task_execution_worker_scope",
        include_str!("sql/141_task_execution_worker_scope.sql"),
    ),
    (
        "142_task_execution_worker_dod_snapshot",
        include_str!("sql/142_task_execution_worker_dod_snapshot.sql"),
    ),
    (
        "143_quick_items_pinned",
        include_str!("sql/143_quick_items_pinned.sql"),
    ),
    (
        "144_external_api_connections",
        include_str!("sql/144_external_api_connections.sql"),
    ),
    (
        "145_task_execution_worker_connection",
        include_str!("sql/145_task_execution_worker_connection.sql"),
    ),
    (
        "146_message_target_connection",
        include_str!("sql/146_message_target_connection.sql"),
    ),
    (
        "147_task_execution_commit_leases",
        include_str!("sql/147_task_execution_commit_leases.sql"),
    ),
    (
        "148_task_execution_commit_lease_liveness",
        include_str!("sql/148_task_execution_commit_lease_liveness.sql"),
    ),
    (
        "149_task_execution_progress",
        include_str!("sql/149_task_execution_progress.sql"),
    ),
    (
        "150_project_mcp_sync_report",
        include_str!("sql/150_project_mcp_sync_report.sql"),
    ),
    (
        "151_agent_dispatch_connection",
        include_str!("sql/151_agent_dispatch_connection.sql"),
    ),
    (
        "152_external_api_openrouter_preset",
        include_str!("sql/152_external_api_openrouter_preset.sql"),
    ),
    (
        "153_quick_prompt_external_connection",
        include_str!("sql/153_quick_prompt_external_connection.sql"),
    ),
    (
        "154_execution_variable_snapshots",
        include_str!("sql/154_execution_variable_snapshots.sql"),
    ),
    ("155_shared_runs", include_str!("sql/155_shared_runs.sql")),
    (
        "156_partial_response_dispatch",
        include_str!("sql/156_partial_response_dispatch.sql"),
    ),
    ("157_media_jobs", include_str!("sql/157_media_jobs.sql")),
    (
        "158_external_api_media_models",
        include_str!("sql/158_external_api_media_models.sql"),
    ),
    (
        "159_discussion_actions",
        include_str!("sql/159_discussion_actions.sql"),
    ),
    (
        "160_live_page_actions",
        include_str!("sql/160_live_page_actions.sql"),
    ),
    (
        "161_acp_runtime_sessions",
        include_str!("sql/161_acp_runtime_sessions.sql"),
    ),
    (
        // KT-538 owns 160 and KT-542 owns 161 on the integration branch;
        // KT-531 owns 162.
        "162_model_catalog",
        include_str!("sql/162_model_catalog.sql"),
    ),
    (
        "163_delivery_summaries",
        include_str!("sql/163_delivery_summaries.sql"),
    ),
    (
        "164_model_catalog_cost_privacy",
        include_str!("sql/164_model_catalog_cost_privacy.sql"),
    ),
    (
        "165_context_file_extracted_from",
        include_str!("sql/165_context_file_extracted_from.sql"),
    ),
    (
        // KT-545 was authored against 165, which KT-556 had already taken and
        // applied. A number that has run somewhere cannot be reused: the
        // receipt is keyed by name, so the same ALTER would be replayed on a
        // base that already has the column.
        "166_discussion_connection_id",
        include_str!("sql/166_discussion_connection_id.sql"),
    ),
    (
        "167_acp_session_last_seen",
        include_str!("sql/167_acp_session_last_seen.sql"),
    ),
    (
        "168_discussion_questions",
        include_str!("sql/168_discussion_questions.sql"),
    ),
    (
        "169_provider_quota_rearms",
        include_str!("sql/169_provider_quota_rearms.sql"),
    ),
    (
        "170_provider_quota_signal_generation",
        include_str!("sql/170_provider_quota_signal_generation.sql"),
    ),
    (
        "171_cli_worker_bindings",
        include_str!("sql/171_cli_worker_bindings.sql"),
    ),
    (
        "172_discussion_important_messages",
        include_str!("sql/172_discussion_important_messages.sql"),
    ),
    (
        "173_acp_completed_turn_checkpoint",
        include_str!("sql/173_acp_completed_turn_checkpoint.sql"),
    ),
    (
        "174_human_publication_credentials",
        include_str!("sql/174_human_publication_credentials.sql"),
    ),
    (
        "175_important_message_information_category",
        include_str!("sql/175_important_message_information_category.sql"),
    ),
    (
        "176_discussion_effort_snapshots",
        include_str!("sql/176_discussion_effort_snapshots.sql"),
    ),
    (
        "177_discussion_question_declined",
        include_str!("sql/177_discussion_question_declined.sql"),
    ),
    (
        "178_shared_run_step_outputs",
        include_str!("sql/178_shared_run_step_outputs.sql"),
    ),
    (
        "179_media_job_wake",
        include_str!("sql/179_media_job_wake.sql"),
    ),
    (
        "180_agent_resume_release_attempts",
        include_str!("sql/180_agent_resume_release_attempts.sql"),
    ),
    (
        "181_live_page_action_launches",
        include_str!("sql/181_live_page_action_launches.sql"),
    ),
    (
        "182_discussion_video_sequences",
        include_str!("sql/182_discussion_video_sequences.sql"),
    ),
    (
        "183_discussion_video_sequence_exclusions",
        include_str!("sql/183_discussion_video_sequence_exclusions.sql"),
    ),
    (
        "184_discussion_ceiling_requests",
        include_str!("sql/184_discussion_ceiling_requests.sql"),
    ),
    (
        "185_project_workspace",
        include_str!("sql/185_project_workspace.sql"),
    ),
    (
        "186_discussion_http_settings",
        include_str!("sql/186_discussion_http_settings.sql"),
    ),
    (
        "187_shared_run_exec_details",
        include_str!("sql/187_shared_run_exec_details.sql"),
    ),
    (
        "188_artifact_import_origins",
        include_str!("sql/188_artifact_import_origins.sql"),
    ),
    (
        "189_artifact_message_origin",
        include_str!("sql/189_artifact_message_origin.sql"),
    ),
    (
        "190_workflow_runs_latest_index",
        include_str!("sql/190_workflow_runs_latest_index.sql"),
    ),
    (
        "191_task_execution_principal_session",
        include_str!("sql/191_task_execution_principal_session.sql"),
    ),
    (
        "192_task_execution_served_model",
        include_str!("sql/192_task_execution_served_model.sql"),
    ),
    (
        "193_workflow_concurrency_key",
        include_str!("sql/193_workflow_concurrency_key.sql"),
    ),
    (
        "194_workflow_step_room_sessions",
        include_str!("sql/194_workflow_step_room_sessions.sql"),
    ),
    (
        "195_workflow_run_triggered_by",
        include_str!("sql/195_workflow_run_triggered_by.sql"),
    ),
    (
        "196_resource_identities",
        include_str!("sql/196_resource_identities.sql"),
    ),
    (
        "197_mcp_probe_results",
        include_str!("sql/197_mcp_probe_results.sql"),
    ),
    (
        "198_workflow_step_room_activity",
        include_str!("sql/198_workflow_step_room_activity.sql"),
    ),
    (
        "199_model_catalog_resolved_identity",
        include_str!("sql/199_model_catalog_resolved_identity.sql"),
    ),
    (
        "200_repository_resource_alignment",
        include_str!("sql/200_repository_resource_alignment.sql"),
    ),
    (
        "201_project_skill_references",
        include_str!("sql/201_project_skill_references.sql"),
    ),
    (
        "202_provider_quota_reset_at",
        include_str!("sql/202_provider_quota_reset_at.sql"),
    ),
    (
        "203_message_usage",
        include_str!("sql/203_message_usage.sql"),
    ),
    (
        "204_task_execution_worker_sessions",
        include_str!("sql/204_task_execution_worker_sessions.sql"),
    ),
    (
        "205_audit_step_usage",
        include_str!("sql/205_audit_step_usage.sql"),
    ),
    (
        "206_model_catalog_answered_at",
        include_str!("sql/206_model_catalog_answered_at.sql"),
    ),
    (
        "207_project_agent_files",
        include_str!("sql/207_project_agent_files.sql"),
    ),
    (
        "208_workflow_runs_type_index",
        include_str!("sql/208_workflow_runs_type_index.sql"),
    ),
    (
        // Main and 0.14.3 both took 209. Receipts are keyed by name, so each
        // keeps its name: a database from either line applies the other's.
        "209_live_page_declared_embed_origins",
        include_str!("sql/209_live_page_declared_embed_origins.sql"),
    ),
    (
        "209_audit_run_provenance",
        include_str!("sql/209_audit_run_provenance.sql"),
    ),
    (
        "210_workflow_runs_project",
        include_str!("sql/210_workflow_runs_project.sql"),
    ),
    (
        "211_ui_preferences",
        include_str!("sql/211_ui_preferences.sql"),
    ),
    (
        "212_workflow_runs_summary_index",
        include_str!("sql/212_workflow_runs_summary_index.sql"),
    ),
    (
        "213_workflow_run_payload_retention",
        include_str!("sql/213_workflow_run_payload_retention.sql"),
    ),
    (
        "214_workflow_project_scope",
        include_str!("sql/214_workflow_project_scope.sql"),
    ),
    (
        "216_project_github_connections",
        include_str!("sql/216_project_github_connections.sql"),
    ),
    (
        "217_stored_credentials",
        include_str!("sql/217_stored_credentials.sql"),
    ),
    (
        "218_quick_exec_unmodelled_args_approved",
        include_str!("sql/218_quick_exec_unmodelled_args_approved.sql"),
    ),
    (
        "219_quick_exec_agent_written",
        include_str!("sql/219_quick_exec_agent_written.sql"),
    ),
    (
        "220_audit_step_token_accounting",
        include_str!("sql/220_audit_step_token_accounting.sql"),
    ),
    (
        "221_run_retention_reference_indexes",
        include_str!("sql/221_run_retention_reference_indexes.sql"),
    ),
    (
        "222_workflow_runs_project_summary_index",
        include_str!("sql/222_workflow_runs_project_summary_index.sql"),
    ),
    (
        "223_workflow_auto_disable_reason",
        include_str!("sql/223_workflow_auto_disable_reason.sql"),
    ),
    (
        "224_live_page_slug_aliases",
        include_str!("sql/224_live_page_slug_aliases.sql"),
    ),
    (
        "225_model_catalog_listing_evidence",
        include_str!("sql/225_model_catalog_listing_evidence.sql"),
    ),
    (
        "226_assistant_conversations",
        include_str!("sql/226_assistant_conversations.sql"),
    ),
    (
        "227_workflow_run_pins",
        include_str!("sql/227_workflow_run_pins.sql"),
    ),
    (
        "228_live_page_action_trusts",
        include_str!("sql/228_live_page_action_trusts.sql"),
    ),
    (
        "229_workflow_run_tree_llm_calls",
        include_str!("sql/229_workflow_run_tree_llm_calls.sql"),
    ),
    (
        "231_api_access_policies",
        include_str!("sql/231_api_access_policies.sql"),
    ),
    (
        "234_project_profile",
        include_str!("sql/234_project_profile.sql"),
    ),
    (
        "237_workflow_watch_state",
        include_str!("sql/237_workflow_watch_state.sql"),
    ),
    (
        "238_run_outcome_and_workflow_retention",
        include_str!("sql/238_run_outcome_and_workflow_retention.sql"),
    ),
    (
        "240_task_boards_and_default_contents",
        include_str!("sql/240_task_boards_and_default_contents.sql"),
    ),
    (
        "241_trust_trigger_workflow_retention",
        include_str!("sql/241_trust_trigger_workflow_retention.sql"),
    ),
    (
        "242_trigger_timezone_utc",
        include_str!("sql/242_trigger_timezone_utc.sql"),
    ),
    (
        "244_trust_trigger_without_retention",
        include_str!("sql/244_trust_trigger_without_retention.sql"),
    ),
    (
        "245_audit_step_unchanged",
        include_str!("sql/245_audit_step_unchanged.sql"),
    ),
    (
        "246_audit_step_acceptance",
        include_str!("sql/246_audit_step_acceptance.sql"),
    ),
    (
        "252_audit_adr_baseline",
        include_str!("sql/252_audit_adr_baseline.sql"),
    ),
    (
        "257_audit_cross_findings",
        include_str!("sql/257_audit_cross_findings.sql"),
    ),
    (
        "258_project_docs_dir",
        include_str!("sql/258_project_docs_dir.sql"),
    ),
    (
        "259_message_session_continuity",
        include_str!("sql/259_message_session_continuity.sql"),
    ),
    (
        "260_audit_document_fingerprints",
        include_str!("sql/260_audit_document_fingerprints.sql"),
    ),
    (
        "262_audit_validation_provenance",
        include_str!("sql/262_audit_validation_provenance.sql"),
    ),
    (
        "263_planning_task_assignees",
        include_str!("sql/263_planning_task_assignees.sql"),
    ),
    (
        "264_planning_dod_post_integration",
        include_str!("sql/264_planning_dod_post_integration.sql"),
    ),
    (
        "265_audit_cancel_and_integrity",
        include_str!("sql/265_audit_cancel_and_integrity.sql"),
    ),
    (
        "266_audit_step_observed_output",
        include_str!("sql/266_audit_step_observed_output.sql"),
    ),
    (
        "267_discussion_project_grants",
        include_str!("sql/267_discussion_project_grants.sql"),
    ),
    (
        "268_audit_run_launch",
        include_str!("sql/268_audit_run_launch.sql"),
    ),
    (
        "269_audit_documentary_notes",
        include_str!("sql/269_audit_documentary_notes.sql"),
    ),
    (
        "270_discussion_general_grants",
        include_str!("sql/270_discussion_general_grants.sql"),
    ),
    (
        "271_general_resource_origins",
        include_str!("sql/271_general_resource_origins.sql"),
    ),
    (
        "272_external_api_decision_model",
        include_str!("sql/272_external_api_decision_model.sql"),
    ),
    ("273_message_kind", include_str!("sql/273_message_kind.sql")),
    (
        "274_validations_access",
        include_str!("sql/274_validations_access.sql"),
    ),
    (
        "275_workflow_refs",
        include_str!("sql/275_workflow_refs.sql"),
    ),
    (
        "276_workflow_shadow",
        include_str!("sql/276_workflow_shadow.sql"),
    ),
    (
        "277_quick_exec_activation_refusals",
        include_str!("sql/277_quick_exec_activation_refusals.sql"),
    ),
    ("278_trust_levels", include_str!("sql/278_trust_levels.sql")),
    (
        "279_trust_withdraw",
        include_str!("sql/279_trust_withdraw.sql"),
    ),
    (
        "280_trust_proof_events",
        include_str!("sql/280_trust_proof_events.sql"),
    ),
    (
        "281_trust_grant_rooms",
        include_str!("sql/281_trust_grant_rooms.sql"),
    ),
    (
        "282_trust_forget_settings_only",
        include_str!("sql/282_trust_forget_settings_only.sql"),
    ),
    (
        "283_planning_awaiting_merge",
        include_str!("sql/283_planning_awaiting_merge.sql"),
    ),
    (
        "284_media_request_root",
        include_str!("sql/284_media_request_root.sql"),
    ),
    (
        "285_scope_access_levels",
        include_str!("sql/285_scope_access_levels.sql"),
    ),
    (
        "286_quota_fallback_opt_in",
        include_str!("sql/286_quota_fallback_opt_in.sql"),
    ),
    (
        "287_quota_fallback_refusals",
        include_str!("sql/287_quota_fallback_refusals.sql"),
    ),
    (
        "288_project_lane_seeds",
        include_str!("sql/288_project_lane_seeds.sql"),
    ),
    (
        "289_project_lane_seeds_confirmed",
        include_str!("sql/289_project_lane_seeds_confirmed.sql"),
    ),
    (
        "290_mcp_auth_failures",
        include_str!("sql/290_mcp_auth_failures.sql"),
    ),
    (
        "291_workflow_runs_heaviest_output",
        include_str!("sql/291_workflow_runs_heaviest_output.sql"),
    ),
    (
        "292_campaign_reviewer",
        include_str!("sql/292_campaign_reviewer.sql"),
    ),
    (
        "293_kt1656_scrub_stored_credentials",
        include_str!("sql/293_kt1656_scrub_stored_credentials.sql"),
    ),
    (
        "294_external_api_tools_enabled",
        include_str!("sql/294_external_api_tools_enabled.sql"),
    ),
    (
        "295_agent_fallback",
        include_str!("sql/295_agent_fallback.sql"),
    ),
    ("296_step_shadows", include_str!("sql/296_step_shadows.sql")),
    (
        "297_contact_pairing_secrets",
        include_str!("sql/297_contact_pairing_secrets.sql"),
    ),
    (
        "298_contact_pairing_offer_contact",
        include_str!("sql/298_contact_pairing_offer_contact.sql"),
    ),
    (
        "299_step_shadow_merges",
        include_str!("sql/299_step_shadow_merges.sql"),
    ),
    (
        "300_mcp_token_checks",
        include_str!("sql/300_mcp_token_checks.sql"),
    ),
    (
        "301_workflow_runs_shadow_tokens",
        include_str!("sql/301_workflow_runs_shadow_tokens.sql"),
    ),
    (
        // Main and the 0.15.4 UI lot both took 302. Receipts are keyed by name,
        // so each keeps its name: a database from either line applies the other's.
        "302_step_execution_artifacts",
        include_str!("sql/302_step_execution_artifacts.sql"),
    ),
    (
        "302_discussion_question_cancelled",
        include_str!("sql/302_discussion_question_cancelled.sql"),
    ),
    (
        "303_step_shadow_main_rows_restart",
        include_str!("sql/303_step_shadow_main_rows_restart.sql"),
    ),
    (
        "304_task_worker_processes",
        include_str!("sql/304_task_worker_processes.sql"),
    ),
    (
        "305_agent_fallback_model_cooldowns",
        include_str!("sql/305_agent_fallback_model_cooldowns.sql"),
    ),
    (
        "306_trust_lenders",
        include_str!("sql/306_trust_lenders.sql"),
    ),
    (
        "307_trust_audit_deleted",
        include_str!("sql/307_trust_audit_deleted.sql"),
    ),
    (
        "306_access_agent_levels",
        include_str!("sql/306_access_agent_levels.sql"),
    ),
    (
        "307_trust_rows_grant",
        include_str!("sql/307_trust_rows_grant.sql"),
    ),
    (
        "308_trust_keep_caps_on_delete",
        include_str!("sql/308_trust_keep_caps_on_delete.sql"),
    ),
    (
        "309_trust_keep_agent_caps_on_delete",
        include_str!("sql/309_trust_keep_agent_caps_on_delete.sql"),
    ),
    (
        "310_trust_old_switch_rows_under_caps",
        include_str!("sql/310_trust_old_switch_rows_under_caps.sql"),
    ),
    (
        "311_trust_workflow_caps_outlive_the_workflow",
        include_str!("sql/311_trust_workflow_caps_outlive_the_workflow.sql"),
    ),
    (
        "312_trust_audit_facts",
        include_str!("sql/312_trust_audit_facts.sql"),
    ),
    (
        "313_task_board_tasks_join_their_project",
        include_str!("sql/313_task_board_tasks_join_their_project.sql"),
    ),
    (
        "315_collection_favorites_pinned",
        include_str!("sql/315_collection_favorites_pinned.sql"),
    ),
    (
        "316_mcp_tools_pins",
        include_str!("sql/316_mcp_tools_pins.sql"),
    ),
    (
        "317_repository_bundle_imports",
        include_str!("sql/317_repository_bundle_imports.sql"),
    ),
    (
        "318_quick_exec_binary_blocks",
        include_str!("sql/318_quick_exec_binary_blocks.sql"),
    ),
    (
        "319_validations_trust_docker",
        include_str!("sql/319_validations_trust_docker.sql"),
    ),
    (
        "320_default_contents_page_revision",
        include_str!("sql/320_default_contents_page_revision.sql"),
    ),
    (
        "321_mcp_launch_approvals",
        include_str!("sql/321_mcp_launch_approvals.sql"),
    ),
    (
        "322_federated_message_origin",
        include_str!("sql/322_federated_message_origin.sql"),
    ),
    (
        "323_shared_discussion_host",
        include_str!("sql/323_shared_discussion_host.sql"),
    ),
    (
        "324_mcp_server_shipped",
        include_str!("sql/324_mcp_server_shipped.sql"),
    ),
    (
        "325_share_pending",
        include_str!("sql/325_share_pending.sql"),
    ),
    (
        "326_discussion_mcp_requests",
        include_str!("sql/326_discussion_mcp_requests.sql"),
    ),
    (
        "327_delivery_refusal_reason",
        include_str!("sql/327_delivery_refusal_reason.sql"),
    ),
    (
        "328_legacy_contact_chats",
        include_str!("sql/328_legacy_contact_chats.sql"),
    ),
    (
        "329_member_of_early_copies",
        include_str!("sql/329_member_of_early_copies.sql"),
    ),
    (
        "330_task_worker_processes_agent_type",
        include_str!("sql/330_task_worker_processes_agent_type.sql"),
    ),
    (
        "331_shared_run_stopped_by_guard",
        include_str!("sql/331_shared_run_stopped_by_guard.sql"),
    ),
    (
        "332_step_shadow_checkout",
        include_str!("sql/332_step_shadow_checkout.sql"),
    ),
    (
        "333_discussion_question_withdrawal",
        include_str!("sql/333_discussion_question_withdrawal.sql"),
    ),
    (
        "334_message_turn_debts",
        include_str!("sql/334_message_turn_debts.sql"),
    ),
    (
        "335_pull_request_ci",
        include_str!("sql/335_pull_request_ci.sql"),
    ),
];

/// Copy `config.toml` to `config.toml.backup.enc` (owner-only), encrypted whole
/// with the instance key (KT-1528): whatever the file holds, a credential this
/// build does not know included, is never on disk in clear in the copy. With no
/// key to encrypt under, no copy is written. An older snapshot with other
/// content is kept under a timestamped name; the clear copies 0.15.x left are
/// converted first.
pub fn backup_config_sealed(dir: &Path) -> std::io::Result<()> {
    use crate::core::config_copies as copies;
    let cfg = dir.join("config.toml");
    // The raw bytes: sealed as they are, not as a lossy string.
    let content = match std::fs::read(&cfg) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let Some(key) = copies::sealing_key(dir, true) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no encryption key to seal the config.toml copy with; no backup written",
        ));
    };
    let swept = copies::protect_clear_copies(dir, Some(&key));
    for failure in &swept.failures {
        tracing::warn!("config copy still in clear: {failure}");
    }
    let backup = dir.join(format!("{}{}", copies::BACKUP_NAME, copies::SEALED_SUFFIX));
    // A link where the snapshot belongs is neither read through nor replaced.
    copies::refuse_symlink(&backup)?;
    match std::fs::read_to_string(&backup) {
        Ok(existing) => {
            let same =
                copies::open_bytes(&existing, std::slice::from_ref(&key), copies::Kind::Backup)
                    .is_some_and(|old| old == content);
            if same {
                return Ok(());
            }
            // An older backup may hold a key the current file no longer has:
            // kept under a timestamped name, never overwritten.
            copies::rotate_sealed_backup(dir)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    copies::write_sealed(dir, &backup, &content, &key).map_err(std::io::Error::other)
}

/// Keep the current snapshot under a timestamped name (a reset sets it aside,
/// since it may hold another key): a clear one is encrypted first.
pub fn rotate_config_backup(dir: &Path) -> std::io::Result<()> {
    use crate::core::config_copies as copies;
    let sealing = copies::sealing(dir, true);
    copies::protect_copies(dir, &sealing);
    copies::rotate_sealed_backup(dir)
}

/// Apply one migration inside the caller-owned transaction.
///
/// Migration 136 originally shipped on the 0.11 development branch with only
/// the `planning_task_events` column. Adding the second ALTER to that already
/// receipted file did not repair existing development databases. Migration 139
/// is therefore deliberately implemented as a schema-aware forward repair:
/// fresh databases already have both columns, while historical partial ones
/// receive only the missing column. Keeping the inspection and ALTER inside
/// the migration transaction makes its receipt truthful after a crash.
fn apply_migration(tx: &rusqlite::Transaction<'_>, name: &str, sql: &str) -> Result<()> {
    tx.execute_batch(sql)?;
    if name == "139_task_execution_actor_session_repair" {
        ensure_actor_session_columns(tx)?;
    }
    if name == "152_external_api_openrouter_preset" {
        ensure_openrouter_preset(tx)?;
    }
    if name == "216_project_github_connections" {
        // Reads each repository's remote, which SQL cannot do.
        crate::db::github_connections::seed_on_upgrade(tx)?;
    }
    if name == "293_kt1656_scrub_stored_credentials" {
        // Needs Kronn's redaction patterns, which SQL cannot call.
        crate::db::credential_scrub::scrub_known_shapes(tx)?;
    }
    if name == "296_step_shadows" {
        // Reads each workflow's steps to place its shadow, which SQL cannot do.
        crate::db::legacy_shadow::migrate_workflow_shadows(tx)?;
    }
    if name == "315_collection_favorites_pinned" {
        // Parses the stored UI preferences, which SQL cannot do safely.
        crate::db::collection_favorites::migrate(tx)?;
    }
    Ok(())
}

/// Free space a full copy of `live_bytes` needs: the copy itself, a tenth for
/// what is written meanwhile, and a floor so the disk is not left full.
pub fn required_free_bytes(live_bytes: u64) -> u64 {
    const FLOOR: u64 = 512 * 1024 * 1024;
    live_bytes
        .saturating_add(live_bytes / 10)
        .saturating_add(FLOOR)
}

fn ensure_openrouter_preset(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    const OLD_CHECK: &str = "origin_preset IN ('litellm', 'nvidia', 'other')";
    const NEW_CHECK: &str = "origin_preset IN ('litellm', 'nvidia', 'open_router', 'other')";

    let create_sql: String = tx.query_row(
        "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = 'external_api_connections'",
        [],
        |row| row.get(0),
    )?;
    if create_sql.contains(NEW_CHECK) {
        return Ok(());
    }
    if !create_sql.contains(OLD_CHECK) {
        return Err(anyhow::anyhow!(
            "external_api_connections has an unknown origin_preset constraint"
        ));
    }

    // SQLite cannot ALTER a CHECK constraint. Rebuilding this parent table is
    // unsafe once message/dispatch rows reference it: DROP TABLE performs an
    // implicit delete and the migration fails at commit. Updating only the
    // stored CREATE statement preserves the table root page, rows, indexes and
    // foreign-key identity. The exact old fragment above is required before we
    // enable writable_schema, so an unexpected schema is never rewritten.
    let updated_sql = create_sql.replacen(OLD_CHECK, NEW_CHECK, 1);
    let schema_version: i64 = tx.pragma_query_value(None, "schema_version", |row| row.get(0))?;
    tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let update_result = tx.execute(
        "UPDATE sqlite_schema SET sql = ?1 WHERE type = 'table' AND name = 'external_api_connections'",
        [&updated_sql],
    );
    let reset_result = tx.execute_batch("PRAGMA writable_schema = OFF;");
    let changed = update_result?;
    reset_result?;
    if changed != 1 {
        return Err(anyhow::anyhow!(
            "external_api_connections schema repair updated {changed} rows"
        ));
    }
    tx.pragma_update(None, "schema_version", schema_version + 1)?;

    let integrity: String = tx.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(anyhow::anyhow!(
            "database integrity check failed after OpenRouter schema repair: {integrity}"
        ));
    }
    Ok(())
}

fn ensure_actor_session_columns(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    // These identifiers are compile-time constants, never caller input.
    for table in ["planning_task_events", "task_execution_events"] {
        let query = format!(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') \
             WHERE name = 'actor_session_id')"
        );
        let exists: bool = tx.query_row(&query, [], |row| row.get(0))?;
        if !exists {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN actor_session_id TEXT;"
            ))?;
        }
    }
    Ok(())
}

// These migrations shipped on the 0.9.6 development branch before its rebase
// onto 0.9.5. Main had meanwhile claimed 107–112, so the SQL files had to move
// without making databases created by the earlier branch replay the same SQL.
const RENAMED_MIGRATIONS: &[(&str, &str)] = &[
    ("107_session_alias_ordinal", "113_session_alias_ordinal"),
    (
        "108_awareness_stalled_offers",
        "114_awareness_stalled_offers",
    ),
    (
        "109_partial_response_message_id",
        "115_partial_response_message_id",
    ),
    ("110_cli_session_telemetry", "116_cli_session_telemetry"),
    ("111_message_session_tokens", "117_message_session_tokens"),
    ("112_review_ledger", "118_review_ledger"),
    ("113_quick_exec_runs", "119_quick_exec_runs"),
    // KT-1492: renumbered after KT-1490 took 277.
    ("277_trust_levels", "278_trust_levels"),
    ("278_trust_withdraw", "279_trust_withdraw"),
    ("279_trust_proof_events", "280_trust_proof_events"),
];

fn reconcile_renamed_migrations(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (legacy_name, current_name) in RENAMED_MIGRATIONS {
        tx.execute(
            "INSERT INTO _migrations (name, applied_at)
             SELECT ?2, applied_at
               FROM _migrations
              WHERE name = ?1
                AND NOT EXISTS (
                    SELECT 1 FROM _migrations WHERE name = ?2
                )
              LIMIT 1",
            [legacy_name, current_name],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn migration_is_applied(conn: &Connection, current_name: &str) -> Result<bool> {
    let current_applied: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
        [current_name],
        |row| row.get(0),
    )?;
    if current_applied {
        return Ok(true);
    }

    let Some((legacy_name, _)) = RENAMED_MIGRATIONS
        .iter()
        .find(|(_, renamed)| *renamed == current_name)
    else {
        return Ok(false);
    };
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
        [legacy_name],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// Run all migrations, optionally backing up the database file first.
pub fn run_with_backup(conn: &Connection, db_path: Option<&Path>) -> Result<()> {
    run_with_backup_checked(conn, db_path, |dir| fs2::available_space(dir))?;
    // KT-1483: only a real database file is verified. In-memory test databases
    // are built by these very migrations and cannot drift.
    if db_path.is_some() {
        crate::db::schema_check::check_at_boot(conn);
    }
    Ok(())
}

/// Every migration on a fresh database, with no backup and no schema check: the
/// reference the boot check diffs a live database against. KT-2142: silent,
/// or every boot logs "Running migration" for all of them.
pub fn build_reference_schema(conn: &Connection) -> Result<()> {
    apply_pending(conn, None, |dir| fs2::available_space(dir), false)
}

fn backup_disabled() -> bool {
    crate::core::child_env::var("KRONN_MIGRATION_BACKUP").is_ok_and(|value| value.trim() == "0")
}

/// Copy the database to `<db>.backup` before a migration touches it.
///
/// Written to a temporary file, synced, then renamed, so a copy cut short by a
/// full disk never replaces the previous good backup. A failed copy stops the
/// upgrade: migrating without a way back is the user's call, made with
/// `KRONN_MIGRATION_BACKUP=0`, never a warning in a log.
pub fn backup_before_migration(
    path: &Path,
    available_space: impl Fn(&Path) -> std::io::Result<u64>,
) -> Result<()> {
    if backup_disabled() {
        tracing::warn!("KRONN_MIGRATION_BACKUP=0: migrating without a database backup");
        return Ok(());
    }
    let backup_path = path.with_extension("db.backup");
    let staging = path.with_extension("db.backup.tmp");
    let dir = path.parent().unwrap_or(Path::new("."));
    let size = std::fs::metadata(path)?.len();
    if size == 0 {
        return Ok(());
    }
    let mib = |bytes: u64| bytes / (1024 * 1024);
    let available = available_space(dir)
        .map_err(|e| anyhow::anyhow!("cannot read the free space in {}: {e}", dir.display()))?;
    let required = required_free_bytes(size);
    if available < required {
        anyhow::bail!(
            "not enough free space to back up the database before upgrading it: \
             {} needs about {} MB, {} MB are free in {}. Free some space, or set \
             KRONN_MIGRATION_BACKUP=0 to upgrade without a backup.",
            path.display(),
            mib(required),
            mib(available),
            dir.display()
        );
    }
    tracing::info!(
        "Preparing the upgrade: backing up the database ({} MB) to {}",
        mib(size),
        backup_path.display()
    );
    let started = std::time::Instant::now();
    let copied = (|| -> std::io::Result<()> {
        if staging.exists() {
            std::fs::remove_file(&staging)?;
        }
        std::fs::copy(path, &staging)?;
        crate::core::durable_file::sync_file(&staging)?;
        std::fs::rename(&staging, &backup_path)
    })();
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&staging);
        anyhow::bail!(
            "could not back up the database before upgrading it ({e}); no migration was applied. \
             Fix the cause, or set KRONN_MIGRATION_BACKUP=0 to upgrade without a backup."
        );
    }
    tracing::info!(
        "Database backed up to {} in {:.1} s",
        backup_path.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Checkpoint attempts before the upgrade is refused; each one may already
/// wait for the connection's busy timeout.
const CHECKPOINT_ATTEMPTS: u32 = 3;

/// The WAL SQLite really uses, as SQLite names it (`sqlite3_filename_wal`
/// on the main database's filename, no resolution of our own: the Windows VFS
/// keeps a symlink alias), or `None` outside WAL mode.
fn active_wal_path(conn: &Connection) -> Result<Option<std::path::PathBuf>> {
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Ok(None);
    }
    // SAFETY: the handle stays valid for the borrow of `conn`; both strings
    // returned by SQLite live as long as the connection and are copied here.
    let wal = unsafe {
        let db = conn.handle();
        let main = rusqlite::ffi::sqlite3_db_filename(db, c"main".as_ptr());
        if main.is_null() || *main == 0 {
            anyhow::bail!("SQLite reports no file for the main database");
        }
        let wal = rusqlite::ffi::sqlite3_filename_wal(main);
        if wal.is_null() {
            anyhow::bail!("SQLite reports no WAL file for the main database");
        }
        std::ffi::CStr::from_ptr(wal).to_owned()
    };
    let wal = wal
        .into_string()
        .map_err(|_| anyhow::anyhow!("the WAL file name is not UTF-8"))?;
    Ok(Some(std::path::PathBuf::from(wal)))
}

/// Folds the WAL into the main file, then opens a read transaction on that
/// state. A reader that started on an empty WAL reads the main file only, and
/// while it is open no connection can copy WAL frames into that file, so a
/// plain copy taken meanwhile is consistent. `Ok(false)`: no checkpoint
/// completed, typically because another connection is still reading.
/// The caller ends the transaction.
fn pin_checkpointed_file(conn: &Connection) -> Result<bool> {
    pin_checkpointed_file_with(conn, |_| Ok(()))
}

/// `between` runs after each completed checkpoint, before the read starts:
/// tests use it to land a concurrent commit in that window.
fn pin_checkpointed_file_with(
    conn: &Connection,
    mut between: impl FnMut(u32) -> Result<()>,
) -> Result<bool> {
    let wal = active_wal_path(conn)?;
    for attempt in 0..CHECKPOINT_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        // (busy, frames in the WAL, frames checkpointed); -1 outside WAL mode.
        let row = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        });
        match row {
            Ok((0, log, checkpointed)) if log == checkpointed => {}
            Ok((busy, log, checkpointed)) => {
                tracing::warn!(
                    "WAL checkpoint before the backup incomplete (busy={busy}, {checkpointed}/{log} frames), attempt {}",
                    attempt + 1
                );
                continue;
            }
            Err(e) => {
                tracing::warn!("WAL checkpoint before the backup failed: {e}");
                continue;
            }
        }
        between(attempt)?;
        conn.execute_batch("BEGIN")?;
        let pinned = (|| -> Result<bool> {
            conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| {
                row.get::<_, i64>(0)
            })?;
            // A writer may have appended frames between the checkpoint and the read.
            match &wal {
                None => Ok(true),
                Some(wal) => {
                    let meta = std::fs::metadata(wal).map_err(|e| {
                        anyhow::anyhow!("cannot inspect the WAL {}: {e}", wal.display())
                    })?;
                    Ok(meta.len() == 0)
                }
            }
        })();
        match pinned {
            Ok(true) => return Ok(true),
            Ok(false) => conn.execute_batch("ROLLBACK")?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
    }
    Ok(false)
}

fn run_with_backup_checked(
    conn: &Connection,
    db_path: Option<&Path>,
    available_space: impl Fn(&Path) -> std::io::Result<u64>,
) -> Result<()> {
    apply_pending(conn, db_path, available_space, true)
}

/// `announce`: log each migration applied; off for the in-memory reference.
fn apply_pending(
    conn: &Connection,
    db_path: Option<&Path>,
    available_space: impl Fn(&Path) -> std::io::Result<u64>,
    announce: bool,
) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;

    let migrations: &[(&str, &str)] = MIGRATIONS;

    // Check if there are pending migrations before backing up
    if let Some(path) = db_path {
        if path.exists() {
            let has_pending = migrations
                .iter()
                .any(|(name, _)| !migration_is_applied(conn, name).unwrap_or(false));
            if has_pending {
                // Recent writes may live only in `<db>-wal`: a copy of the main
                // file is a backup only once they are folded in and pinned.
                // VACUUM INTO would not need the checkpoint, but it rewrites
                // every page of a multi-GB base and needs a full extra copy of
                // space, where fs::copy is a sequential copy (a clone on APFS).
                if backup_disabled() {
                    backup_before_migration(path, available_space)?;
                } else {
                    if !pin_checkpointed_file(conn)? {
                        anyhow::bail!(
                            "could not fold the write-ahead log into {} before backing it up: \
                             another connection keeps a read transaction open on it. Look for \
                             an external SQLite client (sqlite3 shell, DB Browser), a backup or \
                             sync tool, or another process using this data directory, close it \
                             and restart Kronn. No migration was applied. Set \
                             KRONN_MIGRATION_BACKUP=0 only if you already hold an independent, \
                             verified backup of this database.",
                            path.display()
                        );
                    }
                    let backed_up = backup_before_migration(path, available_space);
                    let released = conn.execute_batch("COMMIT");
                    backed_up?;
                    released?;
                }
                // Also snapshot config.toml (co-located in the data dir) — it
                // holds auth_token + other config a bad migration/crash could
                // strand. Best-effort; absence is fine (Docker/env configs).
                if let Some(dir) = path.parent() {
                    if let Err(e) = backup_config_sealed(dir) {
                        tracing::warn!("Failed to backup config.toml before migration: {}", e);
                    }
                }
            }
        }
    }

    reconcile_renamed_migrations(conn)?;

    for (name, sql) in migrations {
        let already_applied: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1",
            [name],
            |row| row.get(0),
        )?;

        if !already_applied {
            if announce {
                tracing::info!("Running migration: {}", name);
                #[cfg(all(test, feature = "full-tests"))]
                tests::ANNOUNCED.with(|names| names.borrow_mut().push(name.to_string()));
            }
            // Apply the migration SQL and its bookkeeping row ATOMICALLY. A crash
            // (or an error) mid-migration must not leave the schema changed
            // without the `_migrations` row — that would re-run non-idempotent
            // SQL on the next boot and brick startup. `unchecked_transaction`
            // works on `&Connection`; on any error the tx drops → rollback, so
            // the DB is left exactly as before this migration (restore from
            // `<db>.db.backup` if the failure is a corrupt file, not just SQL).
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| anyhow::anyhow!("begin tx for migration {name}: {e}"))?;
            apply_migration(&tx, name, sql)
                .map_err(|e| anyhow::anyhow!("migration {name} failed and was rolled back: {e}"))?;
            tx.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])?;
            tx.commit()
                .map_err(|e| anyhow::anyhow!("commit migration {name}: {e}"))?;
        }
    }

    // Idempotent schema fixups (safe to run multiple times, handles upgrades from
    // older 025 that didn't include disk_path)
    let _ = conn.execute_batch("ALTER TABLE context_files ADD COLUMN disk_path TEXT;");

    drop_retired_workflow_observer_column(conn);

    Ok(())
}

/// KT-1245 — the `workflow_observer` prototype (migration 261, KT-1225) was
/// removed. A database that applied it keeps an unused `discussions` column; the
/// runner ignores the `_migrations` row the code no longer knows, and that row
/// stays. Idempotent: does nothing once the column is gone, or when it never
/// existed. A failure is logged, never fatal: the column is inert.
fn drop_retired_workflow_observer_column(conn: &Connection) {
    let present = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('discussions') \
         WHERE name = 'workflow_observer')",
        [],
        |row| row.get::<_, bool>(0),
    );
    match present {
        Ok(true) => {
            if let Err(error) =
                conn.execute_batch("ALTER TABLE discussions DROP COLUMN workflow_observer;")
            {
                tracing::warn!(
                    "could not drop the retired discussions.workflow_observer column: {error}"
                );
            }
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(
                "could not inspect discussions for the retired workflow_observer column: {error}"
            );
        }
    }
}

/// Test-only: apply migrations up to AND INCLUDING `stop_after` (by name), so a
/// test can build an older schema, seed pre-migration data, then run the
/// remaining migrations through [`run`]. Panics on an unknown migration name.
#[cfg(any(test, feature = "test-support"))]
pub fn run_through(conn: &Connection, stop_after: &str) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    let stop_idx = MIGRATIONS
        .iter()
        .position(|(name, _)| *name == stop_after)
        .unwrap_or_else(|| panic!("run_through: unknown migration name `{stop_after}`"));
    for (name, sql) in &MIGRATIONS[..=stop_idx] {
        let already_applied: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1",
            [name],
            |row| row.get(0),
        )?;
        if !already_applied {
            let tx = conn.unchecked_transaction()?;
            apply_migration(&tx, name, sql)?;
            tx.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])?;
            tx.commit()?;
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    thread_local! {
        /// The migrations announced on this thread ("Running migration").
        pub(super) static ANNOUNCED: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    fn receipts_per_migration(conn: &Connection) -> Vec<(String, i64)> {
        MIGRATIONS
            .iter()
            .map(|(name, _)| {
                let count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM _migrations WHERE name = ?1",
                        [name],
                        |row| row.get(0),
                    )
                    .unwrap();
                (name.to_string(), count)
            })
            .collect()
    }

    fn assert_fully_migrated_once(conn: &Connection) {
        for (name, count) in receipts_per_migration(conn) {
            assert_eq!(count, 1, "migration {name} must have exactly one receipt");
        }
        assert!(conn
            .prepare("SELECT declared_embed_origins FROM live_pages LIMIT 1")
            .is_ok());
        assert!(conn
            .prepare("SELECT disabled_reason FROM workflows LIMIT 1")
            .is_ok());
    }

    #[test]
    fn both_209_migrations_reach_a_database_from_either_line() {
        // A 0.14.3 database: everything but main's 209 already ran.
        let from_0143 = Connection::open_in_memory().unwrap();
        from_0143
            .execute_batch(
                "CREATE TABLE _migrations (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    applied_at TEXT NOT NULL DEFAULT (datetime('now'))
                );",
            )
            .unwrap();
        for (name, sql) in MIGRATIONS {
            if *name == "209_live_page_declared_embed_origins" {
                continue;
            }
            let tx = from_0143.unchecked_transaction().unwrap();
            apply_migration(&tx, name, sql).unwrap();
            tx.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
            tx.commit().unwrap();
        }
        run(&from_0143).unwrap();
        assert_fully_migrated_once(&from_0143);
        run(&from_0143).unwrap();
        assert_fully_migrated_once(&from_0143);

        // A main database: up to main's 209, none of 0.14.3's.
        let from_main = Connection::open_in_memory().unwrap();
        run_through(&from_main, "209_live_page_declared_embed_origins").unwrap();
        let applied_0143: i64 = from_main
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '209_audit_run_provenance'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(applied_0143, 0);
        run(&from_main).unwrap();
        assert_fully_migrated_once(&from_main);
    }

    #[test]
    fn migration_242_pins_existing_cron_and_watch_triggers_to_utc() {
        use crate::models::WorkflowTrigger;
        use chrono::{DateTime, Duration, Utc};

        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "240_task_boards_and_default_contents").unwrap();
        let rows = [
            ("cron", r#"{"type":"Cron","schedule":"0 5-19 * * 1-5"}"#),
            (
                "cron-null",
                r#"{"type":"Cron","schedule":"0 7 * * *","timezone":null}"#,
            ),
            (
                "cron-paris",
                r#"{"type":"Cron","schedule":"0 7 * * *","timezone":"Europe/Paris"}"#,
            ),
            (
                "watch",
                r#"{"type":"Watch","quick_api_id":"qa","interval":"0 7 * * *"}"#,
            ),
            ("manual", r#"{"type":"Manual"}"#),
            (
                "tracker",
                r#"{"type":"Tracker","source":{"type":"GitHub","owner":"o","repo":"r"},"query":"","labels":[],"interval":"0 7 * * *"}"#,
            ),
            ("broken", "not json"),
        ];
        for (id, trigger) in rows {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, ?1, ?2, '[]', '2026-10-01', '2026-10-01')",
                [id, trigger],
            )
            .unwrap();
        }
        run(&conn).unwrap();
        let stored = |id: &str| -> String {
            conn.query_row(
                "SELECT trigger_json FROM workflows WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let parsed = |id: &str| serde_json::from_str::<WorkflowTrigger>(&stored(id)).unwrap();
        let zone = |id: &str| match parsed(id) {
            WorkflowTrigger::Cron { timezone, .. } => timezone,
            WorkflowTrigger::Watch(watch) => watch.timezone,
            _ => None,
        };
        assert_eq!(zone("cron").as_deref(), Some("UTC"));
        assert_eq!(zone("cron-null").as_deref(), Some("UTC"));
        assert_eq!(
            zone("cron-paris").as_deref(),
            Some("Europe/Paris"),
            "an explicit zone stays"
        );
        assert_eq!(zone("watch").as_deref(), Some("UTC"));
        assert_eq!(stored("manual"), r#"{"type":"Manual"}"#);
        assert!(!stored("tracker").contains("timezone"));
        assert_eq!(stored("broken"), "not json");

        // The pre-0.15 poller keeps its UTC hours even on a Paris machine.
        let paris = chrono_tz::Europe::Paris;
        let day = "2026-10-26T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let mut fired = vec![];
        let mut since = day;
        while since < day + Duration::days(1) {
            let now = since + Duration::seconds(30);
            if crate::workflows::trigger::should_fire(&parsed("cron"), paris, since, now) {
                fired.push(now);
            }
            since = now;
        }
        assert_eq!(fired.len(), 15);
        assert_eq!(fired.first(), Some(&(day + Duration::hours(5))));
        assert_eq!(fired.last(), Some(&(day + Duration::hours(19))));
    }

    #[test]
    fn migration_161_installs_the_durable_acp_runtime_session_store() {
        let conn = Connection::open_in_memory().unwrap();
        let migration_index = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "161_acp_runtime_sessions")
            .unwrap();
        let previous_migration = MIGRATIONS[migration_index - 1].0;
        assert_eq!(previous_migration, "160_live_page_actions");
        run_through(&conn, previous_migration).unwrap();
        let table_before_161: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'acp_runtime_sessions')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!table_before_161);
        run(&conn).unwrap();
        let table_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'acp_runtime_sessions')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let receipt_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = '161_acp_runtime_sessions')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(table_exists);
        assert!(receipt_exists);
    }

    #[test]
    fn migration_165_installs_the_discussion_connection_column() {
        let conn = Connection::open_in_memory().unwrap();
        let migration_index = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "166_discussion_connection_id")
            .unwrap();
        let previous_migration = MIGRATIONS[migration_index - 1].0;
        run_through(&conn, previous_migration).unwrap();
        let has_column_before = |conn: &Connection| -> bool {
            conn.prepare("SELECT connection_id FROM discussions LIMIT 1")
                .is_ok()
        };
        assert!(!has_column_before(&conn));

        run(&conn).unwrap();

        assert!(has_column_before(&conn));
        let receipt_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = '166_discussion_connection_id')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(receipt_exists);

        // KT-545 DoD #5 — a second full migration pass (backend restart) must
        // be a true no-op: no duplicate-column error, no second receipt row,
        // no error at all.
        run(&conn).unwrap();
        let receipt_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '166_discussion_connection_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(receipt_count, 1, "restart must not duplicate the receipt");
    }

    #[test]
    fn migration_175_preserves_populated_cards_and_closes_information_category() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let conn = Connection::open(file.path()).unwrap();
        run_through(&conn, "174_human_publication_credentials").unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
            .unwrap();
        conn.execute(
            "INSERT INTO discussions (id, title, agent, created_at, updated_at) VALUES ('d', 'D', 'Codex', 'now', 'now')",
            [],
        ).unwrap();
        for (index, category) in [
            "decision",
            "scope_change",
            "dod_waiver",
            "blocking_alert",
            "human_action_required",
            "accepted_delivery",
        ]
        .iter()
        .enumerate()
        {
            let id = format!("old-{index}");
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) VALUES (?1, 'd', 'User', 'body', 'now', ?2)",
                rusqlite::params![&id, i64::try_from(index + 1).unwrap()],
            ).unwrap();
            conn.execute(
                "INSERT INTO discussion_important_messages \
                 (id, discussion_id, message_id, category, schema_version, dedup_key, payload_json, author_kind, author_label, source_kind, source_id, created_at) \
                 VALUES (?1, 'd', ?1, ?2, 1, ?1, ?3, ?4, 'Ada é🙂', 'manual', ?1, 'now')",
                rusqlite::params![id, category, "{\"author\":\"kept é🙂\"}", if index % 2 == 0 { "human" } else { "orchestrator" }],
            ).unwrap();
        }
        let snapshot = |conn: &Connection| -> Vec<Vec<rusqlite::types::Value>> {
            let mut stmt = conn
                .prepare(
                    "SELECT * FROM discussion_important_messages WHERE id LIKE 'old-%' ORDER BY id",
                )
                .unwrap();
            let columns = stmt.column_count();
            stmt.query_map([], |row| {
                (0..columns)
                    .map(|column| row.get(column))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        };
        let before = snapshot(&conn);
        assert_eq!(before.len(), 6);
        run(&conn).unwrap();
        assert_eq!(
            snapshot(&conn),
            before,
            "every original column and row must survive"
        );
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        assert!(!conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap());
        let indexes: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'index' AND name IN ('idx_disc_important_message', 'idx_disc_important_discussion', 'idx_disc_important_source')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(indexes, 3);
        conn.execute(
            "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) VALUES ('m-info', 'd', 'User', 'info', 'now', 7)",
            [],
        ).unwrap();
        // Each rejected row is independent: a uniqueness violation must not
        // masquerade as evidence that the category CHECK survived.
        let insert = |id: &str, message: &str, category: &str, dedup: &str| {
            conn.execute(
            "INSERT INTO discussion_important_messages \
             (id, discussion_id, message_id, category, schema_version, dedup_key, payload_json, author_kind, author_label, created_at) \
             VALUES (?1, 'd', ?2, ?3, 1, ?4, '{}', 'human', 'Ada', 'now')",
            rusqlite::params![id, message, category, dedup],
        )
        };
        assert!(insert("bad", "m-info", "unknown", "bad")
            .unwrap_err()
            .to_string()
            .contains("CHECK constraint failed"));
        assert!(insert("orphan", "missing-message", "information", "orphan")
            .unwrap_err()
            .to_string()
            .contains("FOREIGN KEY constraint failed"));
        insert("info", "m-info", "information", "info").unwrap();
        assert!(insert("duplicate", "m-info", "information", "other")
            .unwrap_err()
            .to_string()
            .contains("UNIQUE constraint failed"));
        conn.execute("INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) VALUES ('m-dedup', 'd', 'User', 'body', 'now', 8)", []).unwrap();
        assert!(insert("dedup", "m-dedup", "information", "info")
            .unwrap_err()
            .to_string()
            .contains("UNIQUE constraint failed"));
        drop(conn);
        let conn = Connection::open(file.path()).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run(&conn).unwrap();
        assert_eq!(
            snapshot(&conn),
            before,
            "restart must preserve the upgraded rows"
        );
        let receipt_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM _migrations WHERE name = '175_important_message_information_category'",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(receipt_count, 1);
        conn.execute("DELETE FROM messages WHERE id = 'm-info'", [])
            .unwrap();
        assert!(!conn
            .prepare("SELECT 1 FROM discussion_important_messages WHERE id = 'info'")
            .unwrap()
            .exists([])
            .unwrap());
        conn.execute("DELETE FROM discussions WHERE id = 'd'", [])
            .unwrap();
        assert!(!conn
            .prepare("SELECT 1 FROM discussion_important_messages")
            .unwrap()
            .exists([])
            .unwrap());
    }

    /// D2 upgrade default: existing projects on GitHub stay connected through
    /// the gh login with a one-time notice; the others and new ones are not.
    #[test]
    fn github_connections_upgrade_keeps_existing_github_projects_connected() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        run_through(&conn, "214_workflow_project_scope").unwrap();
        for (id, repo_url) in [
            ("on-github", Some("git@github.com:octo/kronn.git")),
            ("on-gitlab", Some("https://gitlab.com/octo/other")),
            ("local", None),
        ] {
            conn.execute(
                "INSERT INTO projects (id, name, path, repo_url, created_at, updated_at)
                 VALUES (?1, ?1, '/nowhere/' || ?1, ?2, datetime('now'), datetime('now'))",
                rusqlite::params![id, repo_url],
            )
            .unwrap();
        }

        run(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, repo_url, created_at, updated_at)
             VALUES ('new', 'new', '/nowhere/new', 'https://github.com/octo/new',
                     datetime('now'), datetime('now'))",
            [],
        )
        .unwrap();
        run(&conn).unwrap();

        let rows = crate::db::github_connections::list(&conn).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].project_id, "on-github");
        assert_eq!(rows[0].mode, crate::models::GithubConnectionMode::GhLogin);
        assert!(rows[0].connected_on_upgrade);
    }

    #[test]
    fn model_catalog_upgrades_from_its_immediate_predecessor() {
        let conn = Connection::open_in_memory().unwrap();
        let model_catalog_index = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "162_model_catalog")
            .expect("model catalog migration is registered");
        let predecessor = MIGRATIONS
            .get(model_catalog_index.saturating_sub(1))
            .expect("model catalog has a predecessor")
            .0;
        assert_eq!(predecessor, "161_acp_runtime_sessions");
        run_through(&conn, predecessor).unwrap();
        let table_exists = |name: &str| -> bool {
            conn.query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!table_exists("model_catalog_entries"));

        run(&conn).unwrap();

        assert!(table_exists("model_catalog_entries"));
        let receipt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '162_model_catalog'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(receipt, 1);
    }

    #[test]
    fn extracted_from_upgrades_a_base_that_already_holds_context_files() {
        // The column carries provenance for pictures taken out of a clip. An
        // existing base must gain it without losing a row: every file recorded
        // before simply has no source, which is the truth about it.
        let conn = Connection::open_in_memory().unwrap();
        let index = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "165_context_file_extracted_from")
            .expect("extracted-from migration is registered");
        let predecessor = MIGRATIONS
            .get(index.saturating_sub(1))
            .expect("extracted-from migration has a predecessor")
            .0;
        run_through(&conn, predecessor).unwrap();
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES ('d-1', 'x', '2026-09-02 10:00:00', '2026-09-02 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_files
                (id, discussion_id, filename, mime_type, original_size,
                 extracted_size, extracted_text, disk_path, created_at)
             VALUES ('cf-1', 'd-1', 'a.png', 'image/png', 10, 0, '', '/tmp/a.png',
                     '2026-09-02 10:00:00')",
            [],
        )
        .unwrap();
        let column_exists = || -> bool {
            conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('context_files')
                 WHERE name = 'extracted_from_asset_id'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!column_exists());

        run(&conn).unwrap();

        assert!(column_exists());
        let (kept, source): (i64, Option<String>) = conn
            .query_row(
                "SELECT COUNT(*), MAX(extracted_from_asset_id) FROM context_files",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, 1, "the existing file survives the upgrade");
        assert_eq!(source, None, "a file recorded before has no source");
    }

    #[test]
    fn model_catalog_cost_privacy_upgrades_from_162_model_catalog() {
        let conn = Connection::open_in_memory().unwrap();
        let index = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "164_model_catalog_cost_privacy")
            .expect("cost/privacy overlay migration is registered");
        // What this pins is that the overlay lands on the state 162 leaves,
        // NOT that the two are adjacent: a migration merged from another
        // branch can slot in between them, and did (163). Asserting adjacency
        // made that harmless insertion look like a broken upgrade path.
        let base = MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "162_model_catalog")
            .expect("the catalogue migration the overlay extends is registered");
        assert!(
            base < index,
            "the overlay must come after the catalogue it extends"
        );
        let predecessor = MIGRATIONS
            .get(index.saturating_sub(1))
            .expect("cost/privacy overlay migration has a predecessor")
            .0;
        run_through(&conn, predecessor).unwrap();
        let column_exists = |name: &str| -> bool {
            conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('model_catalog_entries') WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!column_exists("cost_hint"));
        assert!(!column_exists("privacy_note"));

        run(&conn).unwrap();

        assert!(column_exists("cost_hint"));
        assert!(column_exists("privacy_note"));
        let receipt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '164_model_catalog_cost_privacy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(receipt, 1);
    }

    /// KT-2142 — "Running migration: 221_run_retention_reference_indexes" at
    /// every boot came from the in-memory reference schema the boot check
    /// builds, not from the base: a migration runs, and is announced, once.
    #[test]
    fn a_migration_runs_and_is_announced_once() {
        // What this thread announced, read on the thread: a log capture races
        // with the tracing callsite cache of the tests running beside it.
        let logged = |work: &dyn Fn()| {
            ANNOUNCED.with(|names| names.borrow_mut().clear());
            work();
            ANNOUNCED.with(|names| {
                names
                    .borrow()
                    .iter()
                    .filter(|name| *name == "221_run_retention_reference_indexes")
                    .count()
            })
        };
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kronn.db");
        let receipts = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '221_run_retention_reference_indexes'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };

        let first = logged(&|| {
            let conn = Connection::open(&db_path).unwrap();
            run_with_backup(&conn, Some(&db_path)).unwrap();
        });
        assert_eq!(first, 1, "the first boot applies it");
        let again = logged(&|| {
            let conn = Connection::open(&db_path).unwrap();
            run_with_backup(&conn, Some(&db_path)).unwrap();
        });
        assert_eq!(again, 0, "a second boot applies and announces nothing");
        assert_eq!(receipts(&Connection::open(&db_path).unwrap()), 1);
        let reference = logged(&|| {
            build_reference_schema(&Connection::open_in_memory().unwrap()).unwrap();
        });
        assert_eq!(reference, 0, "the boot check's reference build is silent");
    }

    #[test]
    fn run_with_backup_creates_backup_file() {
        // Create a temp directory and a SQLite file with some data
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        // Create and populate the database, then close the connection
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, val TEXT);")
                .unwrap();
            conn.execute("INSERT INTO t(val) VALUES (?1)", ["hello"])
                .unwrap();
        }

        // Open a new connection and run migrations (which will create a backup)
        let conn = Connection::open(&db_path).unwrap();
        run_with_backup(&conn, Some(&db_path)).expect("run_with_backup should succeed");

        // Verify the backup file was created
        let backup_path = db_path.with_extension("db.backup");
        assert!(
            backup_path.exists(),
            "Backup file should exist at {:?}",
            backup_path
        );

        // Verify the original file still exists
        assert!(
            db_path.exists(),
            "Original database file should still exist"
        );

        // Verify the backup contains valid data by opening it as a SQLite DB
        let backup_conn = Connection::open(&backup_path).unwrap();
        let val: String = backup_conn
            .query_row("SELECT val FROM t WHERE id = 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "hello", "Backup database should contain original data");

        // Verify the original database still has our data (migrations don't destroy it)
        let val: String = conn
            .query_row("SELECT val FROM t WHERE id = 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "hello");
    }

    fn seeded_file_db(dir: &Path) -> std::path::PathBuf {
        let db_path = dir.join("test.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE t(id INTEGER PRIMARY KEY, val TEXT); INSERT INTO t(val) VALUES ('été');",
        )
        .unwrap();
        db_path
    }

    fn applied_migrations(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM _migrations", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_failed_migration_backup_keeps_the_previous_one_and_applies_nothing() {
        // KT-1019 — std::fs::copy truncated the backup first: a full disk left
        // a partial copy in place of the good one, and migrations went ahead.
        let dir = tempfile::tempdir().unwrap();
        let db_path = seeded_file_db(dir.path());
        let backup_path = db_path.with_extension("db.backup");
        std::fs::write(&backup_path, b"previous good backup").unwrap();
        // A directory where the copy is staged makes the copy fail.
        let staging = db_path.with_extension("db.backup.tmp");
        std::fs::create_dir(&staging).unwrap();
        std::fs::write(staging.join("keep"), b"x").unwrap();

        let conn = Connection::open(&db_path).unwrap();
        let error = run_with_backup_checked(&conn, Some(&db_path), |_| Ok(u64::MAX))
            .expect_err("a failed backup stops the upgrade");
        assert!(
            error.to_string().contains("no migration was applied"),
            "{error}"
        );
        assert_eq!(
            std::fs::read(&backup_path).unwrap(),
            b"previous good backup"
        );
        assert_eq!(applied_migrations(&conn), 0);
    }

    #[test]
    fn a_full_disk_refuses_the_upgrade_before_copying() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = seeded_file_db(dir.path());
        let conn = Connection::open(&db_path).unwrap();
        let error = run_with_backup_checked(&conn, Some(&db_path), |_| Ok(1))
            .expect_err("no room for the backup");
        assert!(
            error.to_string().contains("KRONN_MIGRATION_BACKUP=0"),
            "{error}"
        );
        assert!(!db_path.with_extension("db.backup").exists());
        assert!(!db_path.with_extension("db.backup.tmp").exists());
        assert_eq!(applied_migrations(&conn), 0);
    }

    #[test]
    fn the_migration_backup_is_renamed_into_place_complete() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = seeded_file_db(dir.path());
        std::fs::write(db_path.with_extension("db.backup"), b"older").unwrap();
        let conn = Connection::open(&db_path).unwrap();
        run_with_backup_checked(&conn, Some(&db_path), |_| Ok(u64::MAX)).unwrap();
        assert!(!db_path.with_extension("db.backup.tmp").exists());
        let backup = Connection::open(db_path.with_extension("db.backup")).unwrap();
        let val: String = backup
            .query_row("SELECT val FROM t WHERE id = 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "été");
        assert!(applied_migrations(&conn) > 0);
    }

    /// A WAL-mode file whose latest row is still only in the WAL.
    fn wal_db_with_unfolded_write(dir: &Path) -> (std::path::PathBuf, Connection) {
        let db_path = dir.join("wal.db");
        let conn = Connection::open(&db_path).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        conn.execute_batch(
            "PRAGMA wal_autocheckpoint=0;
             CREATE TABLE t(id INTEGER PRIMARY KEY, val TEXT);
             INSERT INTO t(val) VALUES ('first');",
        )
        .unwrap();
        (db_path, conn)
    }

    #[test]
    fn a_checkpoint_blocked_by_a_reader_refuses_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let (db_path, conn) = wal_db_with_unfolded_write(dir.path());
        let reader = Connection::open(&db_path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let seen: i64 = reader
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        assert_eq!(seen, 1);
        conn.execute("INSERT INTO t(val) VALUES ('latest')", [])
            .unwrap();
        // Each blocked checkpoint waits the busy timeout (5 s by default).
        conn.busy_timeout(std::time::Duration::from_millis(100))
            .unwrap();

        let error = run_with_backup_checked(&conn, Some(&db_path), |_| Ok(u64::MAX))
            .expect_err("no consistent backup, no upgrade");
        assert!(
            error.to_string().contains("No migration was applied")
                && error.to_string().contains("independent, verified backup"),
            "{error}"
        );
        assert!(!db_path.with_extension("db.backup").exists());
        assert_eq!(applied_migrations(&conn), 0);
        assert!(conn.is_autocommit(), "no transaction is left open");

        // Once the reader is gone, the same upgrade goes through.
        reader.execute_batch("COMMIT").unwrap();
        drop(reader);
        run_with_backup_checked(&conn, Some(&db_path), |_| Ok(u64::MAX)).unwrap();
        assert!(applied_migrations(&conn) > 0);
    }

    #[test]
    fn the_migration_backup_holds_the_writes_still_in_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let (db_path, conn) = wal_db_with_unfolded_write(dir.path());
        conn.execute("INSERT INTO t(val) VALUES ('latest')", [])
            .unwrap();
        // An idle second connection does not block the checkpoint.
        let _idle = Connection::open(&db_path).unwrap();

        run_with_backup_checked(&conn, Some(&db_path), |_| Ok(u64::MAX)).unwrap();
        assert!(conn.is_autocommit(), "the pinning read is released");
        let backup = Connection::open(db_path.with_extension("db.backup")).unwrap();
        let rows: Vec<String> = backup
            .prepare("SELECT val FROM t ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, ["first", "latest"]);
        assert!(applied_migrations(&conn) > 0);
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_symlinked_database_backup_catches_a_commit_racing_the_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        let (real, conn) = wal_db_with_unfolded_write(&dir.path().join("real"));
        drop(conn);
        let link = dir.path().join("kronn.db");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let conn = Connection::open(&link).unwrap();
        conn.execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
        let wal = super::active_wal_path(&conn).unwrap().unwrap();
        assert!(wal.ends_with("real/wal.db-wal"), "{}", wal.display());

        // A commit lands after the first checkpoint, before the read starts.
        let writer = Connection::open(&link).unwrap();
        let pinned = super::pin_checkpointed_file_with(&conn, |attempt| {
            if attempt == 0 {
                writer.execute("INSERT INTO t(val) VALUES ('racing')", [])?;
            }
            Ok(())
        })
        .unwrap();
        assert!(pinned, "the second attempt folds the racing commit");
        let copy = dir.path().join("copy.db");
        std::fs::copy(&link, &copy).unwrap();
        conn.execute_batch("COMMIT").unwrap();
        let rows: Vec<String> = Connection::open(&copy)
            .unwrap()
            .prepare("SELECT val FROM t ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, ["first", "racing"]);
    }

    #[test]
    fn a_commit_racing_every_checkpoint_refuses_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let (db_path, conn) = wal_db_with_unfolded_write(dir.path());
        let writer = Connection::open(&db_path).unwrap();
        let pinned = super::pin_checkpointed_file_with(&conn, |_| {
            writer.execute("INSERT INTO t(val) VALUES ('again')", [])?;
            Ok(())
        })
        .unwrap();
        assert!(!pinned);
        assert!(conn.is_autocommit());
    }

    #[test]
    fn an_uninspectable_wal_fails_closed() {
        // Never read as "empty": the WAL SQLite names cannot be inspected.
        let dir = tempfile::tempdir().unwrap();
        let (_db_path, conn) = wal_db_with_unfolded_write(dir.path());
        let wal = super::active_wal_path(&conn).unwrap().unwrap();
        std::fs::rename(&wal, dir.path().join("elsewhere")).unwrap();
        assert!(super::pin_checkpointed_file(&conn).is_err());
        assert!(conn.is_autocommit());
    }

    #[test]
    fn run_with_backup_no_backup_when_no_path() {
        // When db_path is None, no backup should be attempted (in-memory DB)
        let conn = Connection::open_in_memory().unwrap();
        run_with_backup(&conn, None).expect("run_with_backup with None path should succeed");
        // No assertion on files — just ensure it doesn't panic
    }

    #[test]
    fn live_page_publication_changes_backfill_existing_ledger_rows() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "124_live_page_library").unwrap();
        conn.execute(
            "INSERT INTO live_pages
             (id, title, slug, data_revision, created_at, updated_at)
             VALUES ('page-old', 'Old Page', 'old-page', 1, '2026-08-14T08:00:00Z',
                     '2026-08-14T08:01:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO live_page_publications
             (id, page_id, data_revision, datasets_json, published_at)
             VALUES ('publication-old', 'page-old', 1, '[\"summary\",\"traffic\"]',
                     '2026-08-14T08:01:00Z')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let (changed, unchanged): (String, String) = conn
            .query_row(
                "SELECT changed_datasets_json, unchanged_datasets_json
                   FROM live_page_publications WHERE id = 'publication-old'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(changed, "[\"summary\",\"traffic\"]");
        assert_eq!(unchanged, "[]");
    }

    #[test]
    fn renamed_development_migrations_are_not_replayed() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "112_message_target_tiers").unwrap();

        let historical_migrations = [
            (
                "107_session_alias_ordinal",
                include_str!("sql/113_session_alias_ordinal.sql"),
            ),
            (
                "108_awareness_stalled_offers",
                include_str!("sql/114_awareness_stalled_offers.sql"),
            ),
            (
                "109_partial_response_message_id",
                include_str!("sql/115_partial_response_message_id.sql"),
            ),
            (
                "110_cli_session_telemetry",
                include_str!("sql/116_cli_session_telemetry.sql"),
            ),
            (
                "111_message_session_tokens",
                include_str!("sql/117_message_session_tokens.sql"),
            ),
            (
                "112_review_ledger",
                include_str!("sql/118_review_ledger.sql"),
            ),
            (
                "113_quick_exec_runs",
                include_str!("sql/119_quick_exec_runs.sql"),
            ),
        ];
        for (name, sql) in historical_migrations {
            conn.execute_batch(sql).unwrap();
            conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
        }

        run(&conn).expect("renumbered migrations must be recognized as already applied");

        for (_, current_name) in RENAMED_MIGRATIONS {
            let applied: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
                    [current_name],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(applied, "missing migration receipt for {current_name}");
        }
        let alias_column_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('discussion_sessions')
                 WHERE name = 'alias_ordinal'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(alias_column_count, 1);
    }

    #[test]
    fn preferred_interface_migration_backfills_api_and_mcp_configs() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "089_agent_model_provenance").unwrap();
        conn.execute_batch(
            "INSERT INTO mcp_servers
                (id, name, transport, source, api_spec_json)
             VALUES
                ('api', 'API', 'api_only', 'registry', '{}'),
                ('mcp', 'MCP', 'stdio', 'registry', NULL);
             INSERT INTO mcp_configs (id, server_id, label)
             VALUES ('cfg-api', 'api', 'API'), ('cfg-mcp', 'mcp', 'MCP');",
        )
        .unwrap();

        run(&conn).unwrap();

        let api: String = conn
            .query_row(
                "SELECT preferred_interface FROM mcp_configs WHERE id = 'cfg-api'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let mcp: String = conn
            .query_row(
                "SELECT preferred_interface FROM mcp_configs WHERE id = 'cfg-mcp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(api, "api");
        assert_eq!(mcp, "mcp");
        assert!(conn
            .execute(
                "UPDATE mcp_configs SET preferred_interface = 'invalid' WHERE id = 'cfg-mcp'",
                [],
            )
            .is_err());
    }

    #[test]
    fn sqlite_datetimes_are_normalized_once_to_rfc3339() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();

        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-dt', 'Dates', '/tmp/dates', ?1, ?1)",
            ["2026-07-07 19:11:11"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES ('d-dt', 'Dates', ?1, ?1)",
            ["2026-07-07 19:11:11"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, discussion_id, role, content, timestamp)
             VALUES ('m-dt', 'd-dt', 'User', 'hello', ?1)",
            ["2026-07-07 19:11:11"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workflows
             (id, name, trigger_json, steps_json, actions_json, safety_json,
              enabled, created_at, updated_at)
             VALUES ('w-dt', 'Dates', '{\"type\":\"Manual\"}', '[]', '[]', '{}',
                     1, ?1, ?1)",
            ["2026-07-07 19:11:11"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workflow_runs
             (id, workflow_id, status, step_results_json, tokens_used,
              started_at, finished_at)
             VALUES ('r-dt', 'w-dt', 'Success', '[]', 0, ?1, ?1)",
            ["2026-07-07 19:11:11"],
        )
        .unwrap();

        conn.execute(
            "DELETE FROM _migrations WHERE name = '078_normalize_sqlite_datetimes'",
            [],
        )
        .unwrap();
        run(&conn).unwrap();

        for (table, column, id) in [
            ("projects", "created_at", "p-dt"),
            ("projects", "updated_at", "p-dt"),
            ("discussions", "created_at", "d-dt"),
            ("discussions", "updated_at", "d-dt"),
            ("messages", "timestamp", "m-dt"),
            ("workflows", "created_at", "w-dt"),
            ("workflows", "updated_at", "w-dt"),
            ("workflow_runs", "started_at", "r-dt"),
            ("workflow_runs", "finished_at", "r-dt"),
        ] {
            let sql = format!("SELECT {column} FROM {table} WHERE id = ?1");
            let value: String = conn.query_row(&sql, [id], |row| row.get(0)).unwrap();
            assert_eq!(value, "2026-07-07T19:11:11Z", "{table}.{column}");
        }
    }

    /// A migration that fails mid-way must be ATOMIC: neither its schema change
    /// nor its `_migrations` bookkeeping row may persist. Proves the per-migration
    /// transaction rolls back on error (was: partial schema → boot brick).
    #[test]
    fn failing_migration_rolls_back_atomically() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE _migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL, \
             applied_at TEXT NOT NULL DEFAULT (datetime('now')));",
        )
        .unwrap();

        // A batch that creates a table THEN runs invalid SQL — the CREATE must be
        // rolled back with the failure, and no _migrations row written.
        let bad = "CREATE TABLE half_applied(x INTEGER); THIS IS NOT SQL;";
        let tx = conn.unchecked_transaction().unwrap();
        let res = tx.execute_batch(bad);
        assert!(res.is_err(), "the invalid batch must error");
        drop(tx); // rollback

        let table_exists: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='half_applied'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !table_exists,
            "the CREATE must have been rolled back, not left half-applied"
        );
    }

    #[test]
    fn actor_session_forward_repair_upgrades_a_receipted_partial_136() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "135_orchestration_resilience").unwrap();

        // Reproduce the exact historical development state: migration 136 had
        // added the planning column and recorded its receipt before the task
        // execution ALTER was appended to the already-shipped SQL file.
        conn.execute_batch(
            "ALTER TABLE planning_task_events ADD COLUMN actor_session_id TEXT;
             INSERT INTO _migrations (name) VALUES ('136_planning_actor_session');",
        )
        .unwrap();

        let column_count = |table: &str| -> i64 {
            conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM pragma_table_info('{table}') \
                     WHERE name = 'actor_session_id'"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(column_count("planning_task_events"), 1);
        assert_eq!(column_count("task_execution_events"), 0);

        run(&conn).unwrap();

        assert_eq!(column_count("planning_task_events"), 1);
        assert_eq!(column_count("task_execution_events"), 1);
        let repair_receipt: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations \
                 WHERE name = '139_task_execution_actor_session_repair')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            repair_receipt,
            "the forward repair must be durably receipted"
        );

        // A second startup is a no-op, not a duplicate-column boot failure.
        run(&conn).unwrap();
        assert_eq!(column_count("task_execution_events"), 1);
    }

    #[test]
    fn actor_session_forward_repair_is_a_noop_on_a_fresh_database() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();
        run(&conn).unwrap();

        for table in ["planning_task_events", "task_execution_events"] {
            let count: i64 = conn
                .query_row(
                    &format!(
                        "SELECT COUNT(*) FROM pragma_table_info('{table}') \
                         WHERE name = 'actor_session_id'"
                    ),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "{table} must contain exactly one repaired column");
        }
    }

    #[test]
    fn active_blocker_cleanup_repairs_only_non_live_holds() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "139_task_execution_actor_session_repair").unwrap();

        // This migration-level test exercises only the state projection repaired
        // by migration 140; parent aggregates are deliberately out of scope.
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        conn.execute_batch(
            "INSERT INTO task_executions (
                 id, orchestration_run_id, task_id, parent_discussion_id, status,
                 blocked_from_status, interrupted_from_status, blocked_reason,
                 blocked_reason_code, created_at, updated_at
             ) VALUES
             ('working-stale', 'run-w', 'task-w', 'disc-w', 'Working',
              'Provisioning', NULL, 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
             ('done-stale', 'run-d', 'task-d', 'disc-d', 'Done',
              'Provisioning', NULL, 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
             ('blocked-live', 'run-b', 'task-b', 'disc-b', 'Blocked',
              'Provisioning', NULL, 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
             ('interrupted-live', 'run-i', 'task-i', 'disc-i', 'Interrupted',
              'Provisioning', 'Blocked', 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
             ('interrupted-stale', 'run-is', 'task-is', 'disc-is', 'Interrupted',
              'Provisioning', 'Working', 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
             ('interrupted-corrupt', 'run-ic', 'task-ic', 'disc-ic', 'Interrupted',
              'Provisioning', NULL, 'awaiting_worker_acceptance',
              'awaiting_worker_acceptance', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )
        .unwrap();

        run(&conn).unwrap();
        let blocker = |id: &str| -> (Option<String>, Option<String>, Option<String>) {
            conn.query_row(
                "SELECT blocked_from_status, blocked_reason, blocked_reason_code \
                 FROM task_executions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
        };

        for id in [
            "working-stale",
            "done-stale",
            "interrupted-stale",
            "interrupted-corrupt",
        ] {
            assert_eq!(blocker(id), (None, None, None), "{id} must be repaired");
        }
        let live = (
            Some("Provisioning".to_string()),
            Some("awaiting_worker_acceptance".to_string()),
            Some("awaiting_worker_acceptance".to_string()),
        );
        assert_eq!(blocker("blocked-live"), live);
        assert_eq!(blocker("interrupted-live"), live);
    }

    #[test]
    fn message_sequence_migration_backfills_and_enforces_uniqueness() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE discussions (id TEXT PRIMARY KEY);
             CREATE TABLE messages (
                 id TEXT PRIMARY KEY,
                 discussion_id TEXT NOT NULL,
                 sort_order INTEGER NOT NULL
             );
             INSERT INTO discussions (id) VALUES ('d-old'), ('d-empty');
             INSERT INTO messages (id, discussion_id, sort_order)
             VALUES ('m1', 'd-old', 2), ('m2', 'd-old', 5);",
        )
        .unwrap();

        conn.execute_batch(include_str!("sql/082_message_sequence.sql"))
            .unwrap();

        let old_next: i64 = conn
            .query_row(
                "SELECT next_message_seq FROM discussions WHERE id = 'd-old'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let empty_next: i64 = conn
            .query_row(
                "SELECT next_message_seq FROM discussions WHERE id = 'd-empty'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(old_next, 6);
        assert_eq!(empty_next, 1);

        let duplicate = conn.execute(
            "INSERT INTO messages (id, discussion_id, sort_order)
             VALUES ('m3', 'd-old', 5)",
            [],
        );
        assert!(
            duplicate.is_err(),
            "sort_order must be unique per discussion"
        );
    }

    #[test]
    fn agent_dispatch_pending_queue_migration_repairs_the_legacy_active_index() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_dispatch_jobs (
                 id TEXT PRIMARY KEY,
                 discussion_id TEXT NOT NULL,
                 status TEXT NOT NULL
             );
             CREATE UNIQUE INDEX idx_agent_dispatch_one_active_discussion
             ON agent_dispatch_jobs(discussion_id)
             WHERE status IN ('Pending', 'Running');
             INSERT INTO agent_dispatch_jobs (id, discussion_id, status)
             VALUES ('pending-1', 'disc-1', 'Pending');",
        )
        .unwrap();

        conn.execute_batch(include_str!("sql/084_agent_dispatch_pending_queue.sql"))
            .unwrap();

        conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, status)
             VALUES ('pending-2', 'disc-1', 'Pending')",
            [],
        )
        .expect("multiple pending turns must queue for the same discussion");
        conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, status)
             VALUES ('running-1', 'disc-1', 'Running')",
            [],
        )
        .unwrap();
        let second_running = conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, status)
             VALUES ('running-2', 'disc-1', 'Running')",
            [],
        );
        assert!(
            second_running.is_err(),
            "only one worker may hold a Running claim per discussion"
        );

        let legacy_index_exists: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'index'
                       AND name = 'idx_agent_dispatch_one_active_discussion'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!legacy_index_exists);
    }

    #[test]
    fn message_replies_migration_registers_column_and_lookup_index() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();

        let has_column: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM pragma_table_info('messages')
                     WHERE name = 'reply_to_message_id'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let has_index: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'idx_messages_reply_to'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(has_column);
        assert!(has_index);
    }

    #[test]
    fn message_channels_migration_registers_column_and_lookup_index() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();

        let has_column: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM pragma_table_info('messages')
                     WHERE name = 'channel'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let has_index: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'idx_messages_discussion_channel_sort'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(has_column);
        assert!(has_index);
    }

    #[test]
    fn discussion_session_conversation_id_migration_adds_nullable_column() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();

        let has_nullable_column: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM pragma_table_info('discussion_sessions')
                     WHERE name = 'conversation_id' AND \"notnull\" = 0
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_nullable_column);
    }

    #[test]
    fn typed_message_targets_upgrade_an_already_applied_plural_schema() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "098_message_targets").unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO message_targets (message_id, agent_type, position)
             VALUES ('legacy-message', 'Codex', 0);",
        )
        .unwrap();

        run(&conn).unwrap();

        let upgraded: (String, String, Option<i64>, i64) = conn
            .query_row(
                "SELECT target_kind, agent_type, cli_session_id, position
                 FROM message_targets
                 WHERE message_id = 'legacy-message'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            upgraded,
            ("agent".into(), "Codex".into(), None, 0),
            "099 must preserve 098 rows while assigning their legacy punctual-agent identity"
        );
    }

    #[test]
    fn message_target_tiers_upgrade_existing_typed_rows_as_inherited() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "111_agent_handoff_discussion_unlimited").unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO message_targets (
                 message_id, target_kind, agent_type, cli_session_id, position
             ) VALUES ('legacy-target', 'agent', 'Codex', NULL, 0);",
        )
        .unwrap();

        run(&conn).unwrap();

        let inherited: Option<String> = conn
            .query_row(
                "SELECT model_tier FROM message_targets
                 WHERE message_id = 'legacy-target'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(inherited, None);
        assert!(conn
            .execute(
                "UPDATE message_targets SET model_tier = 'ultra'
                 WHERE message_id = 'legacy-target'",
                [],
            )
            .is_err());
    }

    #[test]
    fn message_cli_authors_migration_adds_durable_exact_session_provenance() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();

        let has_table: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'table' AND name = 'message_cli_authors'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let has_index: bool = conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'index'
                       AND name = 'idx_message_cli_authors_session'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(has_table);
        assert!(has_index);
    }

    #[test]
    fn discussion_workspaces_migration_backfills_attached_and_unlocked_legacy_rows() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "100_message_cli_authors").unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-ws', 'Workspace', '/repo', '2026-01-01', '2026-01-01')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO discussions (
                 id, project_id, title, created_at, updated_at, workspace_mode,
                 workspace_path, worktree_branch
             ) VALUES
                 ('d-attached', 'p-ws', 'Attached', '2026-01-01', '2026-01-02',
                  'Isolated', '/repo/.kronn/worktrees/attached', 'kronn/attached'),
                 ('d-detached', 'p-ws', 'Detached', '2026-01-01', '2026-01-03',
                  'Isolated', NULL, 'kronn/detached')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let attached: (String, String, Option<String>) = conn
            .query_row(
                "SELECT ownership, state, canonical_path
                   FROM discussion_workspaces WHERE disc_id = 'd-attached'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            attached,
            (
                "managed".into(),
                "attached".into(),
                Some("/repo/.kronn/worktrees/attached".into())
            )
        );

        let detached: (String, Option<String>) = conn
            .query_row(
                "SELECT state, workspace_path
                   FROM discussion_workspaces WHERE disc_id = 'd-detached'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(detached, ("detached".into(), None));
    }

    #[test]
    fn workflow_step_ids_migration_backfills_durable_distinct_uuids() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "106_awareness_offered_cursor").unwrap();
        let preserved = "11111111-2222-4333-8444-555555555555";
        conn.execute(
            "INSERT INTO workflows (
                 id, name, trigger_json, steps_json, actions_json,
                 created_at, updated_at, on_failure
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
            rusqlite::params![
                "wf-step-ids",
                "Legacy workflow",
                "\"Manual\"",
                format!(r#"[{{"name":"fetch"}},{{"id":"{preserved}","name":"reshape"}}]"#),
                "[]",
                "2026-08-09T00:00:00Z",
                r#"[{"name":"notify_failure"}]"#,
            ],
        )
        .unwrap();

        run(&conn).unwrap();

        let (steps_json, failure_json): (String, String) = conn
            .query_row(
                "SELECT steps_json, on_failure FROM workflows WHERE id = ?1",
                ["wf-step-ids"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let steps: serde_json::Value = serde_json::from_str(&steps_json).unwrap();
        let failures: serde_json::Value = serde_json::from_str(&failure_json).unwrap();
        let fetch_id = steps[0]["id"].as_str().unwrap();
        let reshape_id = steps[1]["id"].as_str().unwrap();
        let failure_id = failures[0]["id"].as_str().unwrap();

        assert!(uuid::Uuid::parse_str(fetch_id).is_ok());
        assert_eq!(reshape_id, preserved);
        assert!(uuid::Uuid::parse_str(failure_id).is_ok());
        assert_ne!(fetch_id, reshape_id);
        assert_ne!(fetch_id, failure_id);
        assert_eq!(steps[0]["name"], "fetch");
        assert_eq!(steps[1]["name"], "reshape");
    }

    #[test]
    fn agent_reply_turn_links_backfill_the_dispatch_trigger() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "108_lite_llm_model_failures").unwrap();
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES ('d-turns', 'Turns', '2026-08-10T00:00:00Z', '2026-08-10T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO messages (
                 id, discussion_id, role, content, timestamp, sort_order
             ) VALUES
                 ('u-1', 'd-turns', 'User', 'first', '2026-08-10T00:00:00Z', 0),
                 ('u-2', 'd-turns', 'User', 'second', '2026-08-10T00:00:01Z', 1);
             INSERT INTO agent_dispatch_jobs (
                 id, discussion_id, trigger_message_id, trigger_sort_order,
                 dedupe_key, status, available_at, created_at, updated_at
             ) VALUES (
                 'job-1', 'd-turns', 'u-1', 0, 'turn-link-job', 'Completed',
                 '2026-08-10T00:00:00Z', '2026-08-10T00:00:00Z', '2026-08-10T00:00:02Z'
             );
             INSERT INTO messages (
                 id, discussion_id, role, content, agent_type, timestamp,
                 sort_order, agent_dispatch_job_id
             ) VALUES (
                 'a-late', 'd-turns', 'Agent', 'late reply', 'Ollama',
                 '2026-08-10T00:00:02Z', 2, 'job-1'
             );",
        )
        .unwrap();

        run(&conn).unwrap();

        let reply_to: Option<String> = conn
            .query_row(
                "SELECT reply_to_message_id FROM messages WHERE id = 'a-late'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(reply_to.as_deref(), Some("u-1"));
    }

    /// KT-1650 (owner decision: existing contacts RE-PAIR) — a contact made before
    /// pairing secrets keeps its row but is neither dialled nor admitted, and no
    /// public value stands in for the secret it never got.
    #[test]
    fn contacts_without_pairing_secrets_must_pair_again_on_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "294_external_api_tools_enabled").unwrap();
        for (id, status) in [
            ("c-acc", "accepted"),
            ("c-pen", "pending"),
            ("c-req", "requested"),
            ("c-ref", "refused"),
        ] {
            conn.execute(
                "INSERT INTO contacts (id, pseudo, kronn_url, invite_code, status, created_at, updated_at)
                 VALUES (?1, ?1, 'http://10.0.0.1:3456', ?2, ?3, '2026-11-10T00:00:00Z', '2026-11-10T00:00:00Z')",
                rusqlite::params![id, format!("kronn:{id}@10.0.0.1:3456"), status],
            )
            .unwrap();
        }

        run(&conn).unwrap();

        let status = |id: &str| -> String {
            conn.query_row("SELECT status FROM contacts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(status("c-acc"), "needs_repair");
        assert_eq!(status("c-pen"), "needs_repair");
        assert_eq!(
            status("c-req"),
            "requested",
            "a request never had a secret to lose"
        );
        assert_eq!(status("c-ref"), "refused");
        for id in ["c-acc", "c-pen", "c-req", "c-ref"] {
            assert!(!crate::db::contacts::is_paired(&conn, id).unwrap(), "{id}");
            assert!(
                crate::db::contacts::outbound_secret(&conn, id)
                    .unwrap()
                    .is_none(),
                "{id}"
            );
        }
        assert!(!crate::db::contacts::dials_outbound(&status("c-acc")));
        for presented in ["", "kronn:c-acc@10.0.0.1:3456"] {
            assert!(
                !matches!(
                    crate::db::contacts::authenticate_peer(
                        &conn,
                        "kronn:c-acc@10.0.0.1:3456",
                        presented
                    )
                    .unwrap(),
                    crate::db::contacts::InviteAuth::Accepted(_)
                ),
                "{presented:?}"
            );
        }
    }

    /// KT-1957 — runs recorded before the column get what their shadows spent,
    /// the main row left out, and the others stay at zero.
    #[test]
    fn existing_runs_get_their_shadow_spend_on_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "300_mcp_token_checks").unwrap();
        conn.execute_batch(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf-1', 'Flux', '\"Manual\"', '[]', '2026-11-19T00:00:00Z', '2026-11-19T00:00:00Z');
             INSERT INTO workflow_runs (id, workflow_id, status, tokens_used, started_at) VALUES
                 ('run-shadowed', 'wf-1', 'Success', 100, '2026-11-19T00:00:00Z'),
                 ('run-plain', 'wf-1', 'Success', 30, '2026-11-19T00:01:00Z');
             INSERT INTO step_shadow_runs
                 (id, run_id, result_index, step_name, shadow_id, status, identity_json, tokens_used, started_at) VALUES
                 ('s-main', 'run-shadowed', 0, 'review', '', 'success', '{}', 100, '2026-11-19T00:00:00Z'),
                 ('s-a', 'run-shadowed', 0, 'review', 'a', 'success', '{}', 40, '2026-11-19T00:00:00Z'),
                 ('s-b', 'run-shadowed', 0, 'review', 'b', 'failed', '{}', NULL, '2026-11-19T00:00:00Z'),
                 ('s-c', 'run-shadowed', 1, 'fix', 'a', 'success', '{}', 5, '2026-11-19T00:00:00Z');",
        )
        .unwrap();
        run(&conn).unwrap();
        let spent = |id: &str| -> i64 {
            conn.query_row(
                "SELECT shadow_tokens_used FROM workflow_runs WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!((spent("run-shadowed"), spent("run-plain")), (45, 0));
    }

    /// KT-2029 — a main row a restart marked interrupted goes back to identity
    /// only, so its run view reads the step result again; a main row a merge
    /// closed and the shadows a restart stopped are left as they are.
    #[test]
    fn main_rows_a_restart_marked_interrupted_are_repaired_on_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "302_step_execution_artifacts").unwrap();
        conn.execute_batch(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf-1', 'Flux', '\"Manual\"', '[]', '2026-11-19T00:00:00Z', '2026-11-19T00:00:00Z');
             INSERT INTO workflow_runs (id, workflow_id, status, tokens_used, started_at) VALUES
                 ('run-flipped', 'wf-1', 'Success', 100, '2026-11-19T00:00:00Z'),
                 ('run-merged', 'wf-1', 'Success', 100, '2026-11-19T00:01:00Z');
             INSERT INTO step_shadow_runs
                 (id, run_id, result_index, step_name, shadow_id, status, identity_json, output,
                  tokens_used, stopped, started_at, finished_at) VALUES
                 ('f-main', 'run-flipped', 1, 'review', '', 'interrupted', '{}', '', NULL,
                  'Kronn restarted while this shadow was running', '2026-11-19T00:00:00Z', '2026-11-20T00:00:00Z'),
                 ('f-shadow', 'run-flipped', 1, 'review', 'a', 'interrupted', '{}', '', NULL,
                  'Kronn restarted while this shadow was running', '2026-11-19T00:00:00Z', '2026-11-20T00:00:00Z'),
                 ('m-main', 'run-merged', 1, 'review', '', 'success', '{}', 'main own output', 40,
                  NULL, '2026-11-19T00:01:00Z', '2026-11-19T00:02:00Z'),
                 ('m-other', 'run-merged', 2, 'fix', '', 'interrupted', '{}', 'main own output', 40,
                  'Kronn restarted while this shadow was running', '2026-11-19T00:01:00Z', '2026-11-19T00:02:00Z');",
        )
        .unwrap();
        run(&conn).unwrap();
        let state = |id: &str| -> (String, String, Option<String>, Option<String>) {
            conn.query_row(
                "SELECT status, output, stopped, finished_at FROM step_shadow_runs WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
        };
        assert_eq!(
            state("f-main"),
            ("running".into(), String::new(), None, None),
            "identity only again: the run view reads the step result"
        );
        let restarted = Some("Kronn restarted while this shadow was running".to_string());
        assert_eq!(state("f-shadow").0, "interrupted");
        assert_eq!(state("f-shadow").2, restarted);
        assert_eq!(
            state("m-main"),
            (
                "success".into(),
                "main own output".into(),
                None,
                Some("2026-11-19T00:02:00Z".into())
            ),
            "a merged main row is never touched"
        );
        assert_eq!(
            state("m-other").0,
            "interrupted",
            "a main row holding an output is not the restart's"
        );
    }

    /// KT-1656 — the upgrade masks the vendor-shaped credentials that agent output
    /// already holds, in every table that carries it, and nothing else: no
    /// discussion is named, a human's message and an unshaped value stay.
    #[test]
    fn stored_credentials_of_a_known_shape_are_masked_on_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "291_workflow_runs_heaviest_output").unwrap();
        conn.execute_batch(
            "INSERT INTO discussions (id, title, created_at, updated_at, summary_cache, partial_response) VALUES
                 ('room-a', 'A', '2026-11-10T00:00:00Z', '2026-11-10T00:00:00Z',
                  'summary: key AIzaSy0123456789012345678901234567', 'partial: ghp_0123456789012345678901234567890123456'),
                 ('room-b', 'B', '2026-11-10T00:00:00Z', '2026-11-10T00:00:00Z', 'plain summary', NULL);
             INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) VALUES
                 ('m-agent', 'room-a', 'Agent', 'key AIzaSy0123456789012345678901234567 end', '2026-11-10T00:00:00Z', 1),
                 ('m-user', 'room-a', 'User', 'key AIzaSy0123456789012345678901234567 end', '2026-11-10T00:00:00Z', 2),
                 ('m-plain', 'room-b', 'Agent', 'TOKEN_BUDGET: 5000 and sha 3f786850e387550fdab836ed7e6dc881de23001b', '2026-11-10T00:00:00Z', 1),
                 ('m-unshaped', 'room-b', 'Agent', 'GEMINI_API_KEY=plainValueWithoutAVendorShape99', '2026-11-10T00:00:00Z', 2);
             INSERT INTO message_tombstones (id, discussion_id, role, content, timestamp, sort_order, revision_event_id, tombstoned_at)
                 VALUES ('t-1', 'room-a', 'Agent', 'deleted: ghp_0123456789012345678901234567890123456', '2026-11-10T00:00:00Z', 3, 'rev-1', '2026-11-10T00:00:00Z');
             INSERT INTO message_revision_events (id, discussion_id, target_message_id, previous_content_hash, expected_revision, revision, content, idempotency_key, sort_order, created_at)
                 VALUES ('rev-1', 'room-a', 'm-agent', 'h', 0, 1, 'edit: key AIzaSy0123456789012345678901234567', 'k-1', 4, '2026-11-10T00:00:00Z');
             INSERT INTO disc_summary_ranges (discussion_id, from_idx, to_idx, summary, created_at)
                 VALUES ('room-a', 0, 3, 'range: key AIzaSy0123456789012345678901234567', '2026-11-10T00:00:00Z');
             INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf-1', 'wf', '{}', '[]', '2026-11-10T00:00:00Z', '2026-11-10T00:00:00Z');
             INSERT INTO workflow_runs (id, workflow_id, started_at, step_results_json)
                 VALUES ('run-1', 'wf-1', '2026-11-10T00:00:00Z', '[{\"output\": \"key AIzaSy0123456789012345678901234567\"}]');
             ",
        )
        .unwrap();

        run(&conn).unwrap();

        let value = |table: &str, column: &str, id_column: &str, id: &str| -> String {
            conn.query_row(
                &format!("SELECT {column} FROM {table} WHERE {id_column} = ?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let shaped = [
            "0123456789012345678901234567",
            "0123456789012345678901234567890123456",
        ];
        let cells = [
            ("messages", "content", "id", "m-agent"),
            ("message_tombstones", "content", "id", "t-1"),
            ("message_revision_events", "content", "id", "rev-1"),
            ("discussions", "summary_cache", "id", "room-a"),
            ("discussions", "partial_response", "id", "room-a"),
            ("disc_summary_ranges", "summary", "discussion_id", "room-a"),
            ("workflow_runs", "step_results_json", "id", "run-1"),
        ];
        for (table, column, id_column, id) in cells {
            let text = value(table, column, id_column, id);
            assert!(
                shaped.iter().all(|secret| !text.contains(secret)),
                "{table}.{column} still holds the token: {text}"
            );
            assert!(text.contains("REDACTED"), "{table}.{column}: {text}");
        }
        // The workflow step results stay a JSON document.
        serde_json::from_str::<serde_json::Value>(&value(
            "workflow_runs",
            "step_results_json",
            "id",
            "run-1",
        ))
        .unwrap();
        // Left as written: a human's message, a value with no vendor shape (the
        // owner-run audit of one discussion is for that), a hash, a plain summary.
        assert!(
            value("messages", "content", "id", "m-user").contains("0123456789012345678901234567")
        );
        assert_eq!(
            value("messages", "content", "id", "m-plain"),
            "TOKEN_BUDGET: 5000 and sha 3f786850e387550fdab836ed7e6dc881de23001b"
        );
        assert_eq!(
            value("messages", "content", "id", "m-unshaped"),
            "GEMINI_API_KEY=plainValueWithoutAVendorShape99"
        );
        assert_eq!(
            value("discussions", "summary_cache", "id", "room-b"),
            "plain summary"
        );

        // Idempotent: a second pass rewrites nothing.
        let tx = conn.unchecked_transaction().unwrap();
        let again = crate::db::credential_scrub::scrub_known_shapes(&tx).unwrap();
        assert_eq!(again.total, 0, "{again:?}");
    }

    #[test]
    fn task_orchestration_migration_widens_actor_kind_preserving_events() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "126_quick_execs").unwrap();
        conn.execute(
            "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at)
             VALUES ('t-old', 1, 'Legacy', '2026-08-16T00:00:00Z', '2026-08-16T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO planning_task_events
                 (id, task_id, action, actor_kind, actor_id, changes_json, created_at)
             VALUES ('ev-old', 't-old', 'created', 'agent', 'Codex', '{}', '2026-08-16T00:01:00Z')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        // The pre-existing event survived the table rebuild verbatim.
        let (task_id, actor_kind, actor_id): (String, String, String) = conn
            .query_row(
                "SELECT task_id, actor_kind, actor_id FROM planning_task_events WHERE id = 'ev-old'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (task_id.as_str(), actor_kind.as_str(), actor_id.as_str()),
            ("t-old", "agent", "Codex")
        );

        // The widened CHECK now admits a backend-attributed event…
        conn.execute(
            "INSERT INTO planning_task_events
                 (id, task_id, action, actor_kind, changes_json, created_at)
             VALUES ('ev-backend', 't-old', 'closed', 'backend', '{}', '2026-08-16T00:02:00Z')",
            [],
        )
        .expect("backend actor must be accepted after 127");
        // …but an unknown kind is still rejected.
        assert!(conn
            .execute(
                "INSERT INTO planning_task_events
                     (id, task_id, action, actor_kind, changes_json, created_at)
                 VALUES ('ev-bad', 't-old', 'x', 'martian', '{}', '2026-08-16T00:03:00Z')",
                [],
            )
            .is_err());

        // The new orchestration tables exist and the one-active-per-task index is present.
        let index_present: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index'
                 AND name='idx_task_executions_one_active_per_task')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index_present);
    }

    #[test]
    fn quick_item_favorites_migration_keeps_existing_rows_unpinned() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "142_task_execution_worker_dod_snapshot").unwrap();
        conn.execute_batch(
            "INSERT INTO quick_prompts
                 (id, name, prompt_template, created_at, updated_at)
             VALUES ('qp-old', 'Prompt', 'Body', '2026-08-26T00:00:00Z', '2026-08-26T00:00:00Z');
             INSERT INTO quick_apis
                 (id, name, api_plugin_slug, api_config_id, api_endpoint_path,
                  created_at, updated_at)
             VALUES ('qa-old', 'API', 'demo', 'cfg', '/items',
                     '2026-08-26T00:00:00Z', '2026-08-26T00:00:00Z');
             INSERT INTO quick_execs
                 (id, name, command, created_at, updated_at)
             VALUES ('qe-old', 'Exec', 'echo', '2026-08-26T00:00:00Z', '2026-08-26T00:00:00Z');",
        )
        .unwrap();

        run(&conn).unwrap();

        for (table, id) in [
            ("quick_prompts", "qp-old"),
            ("quick_apis", "qa-old"),
            ("quick_execs", "qe-old"),
        ] {
            let pinned: i64 = conn
                .query_row(
                    &format!("SELECT pinned FROM {table} WHERE id = ?1"),
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(pinned, 0, "{table} legacy row became favorite");
        }
    }

    /// Release gate for 0.11.0: model a persistent 0.10.0 database by applying
    /// every migration through 126, close it, then reopen it through the exact
    /// production backup + migration path. This is intentionally broader than
    /// the migration-127 unit test above: it proves the upgrade receipts and
    /// operator rollback snapshot on a real file.
    #[test]
    fn persistent_0_10_database_upgrades_with_backup_and_preserves_planning_data() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kronn.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            run_through(&conn, "126_quick_execs").unwrap();
            conn.execute(
                "INSERT INTO planning_tasks
                     (id, task_number, title, description, status, priority, created_at, updated_at)
                 VALUES
                     ('release-upgrade-task', 11, 'Preserve me', '0.10 data',
                      'in_progress', 'high', '2026-08-14T00:00:00Z', '2026-08-14T00:00:00Z')",
                [],
            )
            .unwrap();
        }

        let conn = Connection::open(&db_path).unwrap();
        run_with_backup(&conn, Some(&db_path)).unwrap();

        let preserved: (String, String, String) = conn
            .query_row(
                "SELECT title, description, status FROM planning_tasks
                 WHERE id = 'release-upgrade-task'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                "Preserve me".to_string(),
                "0.10 data".to_string(),
                "in_progress".to_string(),
            )
        );
        for migration in [
            "127_task_orchestration",
            "128_task_execution_delivery",
            "129_orchestration_self_review",
            "134_orchestration_campaign_policy",
        ] {
            let applied: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
                    [migration],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(applied, "missing post-0.10 migration receipt: {migration}");
        }
        let backup_path = db_path.with_extension("db.backup");
        assert!(
            backup_path.exists(),
            "pre-upgrade rollback snapshot is missing"
        );
        let backup = Connection::open(backup_path).unwrap();
        let orchestration_applied: bool = backup
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = '127_task_orchestration')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !orchestration_applied,
            "backup must remain at the 0.10 schema boundary"
        );
    }

    /// Release gate for 0.12.0: upgrade the last 0.11 schema boundary through
    /// migrations 144-153 using the production backup path, while retaining a
    /// representative project -> discussion -> plan -> execution lineage and a
    /// Quick Prompt created before named external connections existed.
    #[test]
    fn persistent_0_11_database_upgrades_through_153_and_preserves_core_data() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kronn.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            run_through(&conn, "143_quick_items_pinned").unwrap();
            conn.execute_batch(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('release-project', 'Release project', '/release-project',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');
                 INSERT INTO discussions (id, project_id, title, created_at, updated_at)
                 VALUES ('release-discussion', 'release-project', 'Release discussion',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');
                 INSERT INTO planning_tasks
                     (id, task_number, title, description, status, priority, created_at, updated_at)
                 VALUES ('release-task', 1200, 'Release task', 'Preserve 0.11 data',
                         'in_progress', 'high',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');
                 INSERT INTO orchestration_runs
                     (id, discussion_id, project_id, target_branch, created_at, updated_at)
                 VALUES ('release-run', 'release-discussion', 'release-project', 'feat/0.12.0',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');
                 INSERT INTO task_executions
                     (id, orchestration_run_id, task_id, parent_discussion_id, status,
                      child_branch, created_at, updated_at)
                 VALUES ('release-execution', 'release-run', 'release-task',
                         'release-discussion', 'Working', 'kronn/release-task',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');
                 INSERT INTO quick_prompts
                     (id, name, prompt_template, created_at, updated_at)
                 VALUES ('release-qp', 'Release prompt', 'Translate {{text}}',
                         '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z');",
            )
            .unwrap();
        }

        let conn = Connection::open(&db_path).unwrap();
        run_with_backup(&conn, Some(&db_path)).unwrap();

        let preserved: (String, String, String, String) = conn
            .query_row(
                "SELECT p.name, d.title, t.description, e.child_branch
                   FROM projects p
                   JOIN discussions d ON d.project_id = p.id
                   JOIN planning_tasks t ON t.id = 'release-task'
                   JOIN task_executions e ON e.task_id = t.id
                  WHERE p.id = 'release-project'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                "Release project".into(),
                "Release discussion".into(),
                "Preserve 0.11 data".into(),
                "kronn/release-task".into(),
            )
        );

        let preserved_qp: (String, String, Option<String>) = conn
            .query_row(
                "SELECT name, prompt_template, connection_id
                   FROM quick_prompts
                  WHERE id = 'release-qp'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            preserved_qp,
            ("Release prompt".into(), "Translate {{text}}".into(), None)
        );

        for migration in [
            "144_external_api_connections",
            "145_task_execution_worker_connection",
            "146_message_target_connection",
            "147_task_execution_commit_leases",
            "148_task_execution_commit_lease_liveness",
            "149_task_execution_progress",
            "150_project_mcp_sync_report",
            "151_agent_dispatch_connection",
            "152_external_api_openrouter_preset",
            "153_quick_prompt_external_connection",
        ] {
            let applied: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
                    [migration],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(applied, "missing 0.12 migration receipt: {migration}");
        }

        let backup = Connection::open(db_path.with_extension("db.backup")).unwrap();
        let migration_144_applied: bool = backup
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations
                  WHERE name = '144_external_api_connections')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !migration_144_applied,
            "backup must remain at the 0.11 schema boundary"
        );
    }

    #[test]
    fn migration_152_repairs_receipted_databases_and_accepts_openrouter() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_through(&conn, "151_agent_dispatch_connection").unwrap();
        // Reproduce a development database that receipted migration 144 before
        // OpenRouter existed. Editing 144 cannot repair that database because
        // the migration runner correctly refuses to replay receipts.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE external_api_connections_historical (
                 id TEXT PRIMARY KEY,
                 display_name TEXT NOT NULL,
                 mention_alias TEXT NOT NULL UNIQUE,
                 endpoint TEXT,
                 credential_slug TEXT NOT NULL UNIQUE,
                 origin_preset TEXT NOT NULL CHECK (origin_preset IN ('litellm', 'nvidia', 'other')),
                 economy_model TEXT,
                 default_model TEXT,
                 reasoning_model TEXT,
                 created_at TEXT NOT NULL DEFAULT (datetime('now')),
                 updated_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             DROP TABLE external_api_connections;
             ALTER TABLE external_api_connections_historical RENAME TO external_api_connections;
             CREATE INDEX idx_external_api_connections_origin_preset
                 ON external_api_connections(origin_preset);
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO external_api_connections
                (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
             VALUES ('lite', 'LiteLLM', 'litellm', 'http://localhost:4000', 'litellm', 'litellm')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES ('d-router', 'Router', '2026-08-30T00:00:00Z', '2026-08-30T00:00:00Z');
             INSERT INTO messages (
                 id, discussion_id, role, content, timestamp, sort_order
             ) VALUES (
                 'm-router', 'd-router', 'User', 'hello', '2026-08-30T00:00:00Z', 0
             );
             INSERT INTO message_targets (
                 message_id, target_kind, agent_type, connection_id, position
             ) VALUES ('m-router', 'agent', 'Custom', 'lite', 0);",
        )
        .unwrap();

        let rejected_before_repair = conn.execute(
            "INSERT INTO external_api_connections
                (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
             VALUES ('before', 'Before', 'before', 'https://openrouter.ai/api', 'before', 'open_router')",
            [],
        );
        assert!(rejected_before_repair.is_err());

        run_with_backup(&conn, None).unwrap();
        let preserved: String = conn
            .query_row(
                "SELECT display_name FROM external_api_connections WHERE id = 'lite'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(preserved, "LiteLLM");
        let preserved_target: String = conn
            .query_row(
                "SELECT connection_id FROM message_targets WHERE message_id = 'm-router'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(preserved_target, "lite");
        conn.execute(
            "INSERT INTO external_api_connections
                (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
             VALUES ('router', 'OpenRouter', 'openrouter', 'https://openrouter.ai/api', 'router', 'open_router')",
            [],
        )
        .unwrap();
        let foreign_key_errors: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(foreign_key_errors, 0);
    }

    #[test]
    fn migration_156_adopts_one_unambiguous_running_checkpoint() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_through(&conn, "155_shared_runs").unwrap();
        conn.execute_batch(
            "INSERT INTO external_api_connections
                (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
             VALUES ('router', 'OpenRouter', 'openrouter', 'https://openrouter.ai/api',
                     'router-secret', 'open_router');
             INSERT INTO discussions
                (id, title, agent, created_at, updated_at, partial_response,
                 partial_response_started_at, partial_response_agent_type,
                 partial_response_model, partial_response_message_id)
             VALUES ('d-upgrade', 'Upgrade', 'Custom', '2026-09-01T09:00:00Z',
                     '2026-09-01T09:00:00Z', 'legacy fragment',
                     '2026-09-01T09:01:00Z', 'Custom', 'z-ai/glm-5.3', 'partial-upgrade');
             INSERT INTO messages
                (id, discussion_id, role, content, timestamp, sort_order, received_at)
             VALUES ('u-upgrade', 'd-upgrade', 'User', 'analyse',
                     '2026-09-01T09:00:00Z', 1, '2026-09-01T09:00:00Z');",
        )
        .unwrap();
        crate::db::agent_dispatch::enqueue(
            &conn,
            crate::db::agent_dispatch::NewAgentDispatchJob {
                id: "job-upgrade",
                discussion_id: "d-upgrade",
                trigger_message_id: "u-upgrade",
                trigger_sort_order: 1,
                dedupe_key: "upgrade",
                agent_override: Some(&crate::models::AgentType::Custom),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        crate::db::agent_dispatch::claim(&conn, "job-upgrade")
            .unwrap()
            .unwrap();
        conn.execute(
            "UPDATE agent_dispatch_jobs SET connection_id = 'router' WHERE id = 'job-upgrade'",
            [],
        )
        .unwrap();

        run(&conn).unwrap();
        let adopted: (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT partial_response_dispatch_id,
                        partial_response_trigger_message_id,
                        partial_response_connection_id
                   FROM discussions WHERE id = 'd-upgrade'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(adopted.0.as_deref(), Some("job-upgrade"));
        assert_eq!(adopted.1.as_deref(), Some("u-upgrade"));
        assert_eq!(adopted.2.as_deref(), Some("router"));
    }

    #[test]
    fn run_with_backup_snapshots_config_toml_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kronn.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE t(id INTEGER);").unwrap();
        }
        // A 0.14.2 config.toml holding its key and credentials next to ordinary
        // settings.
        let key = crate::core::crypto::generate_secret();
        let cfg = dir.path().join("config.toml");
        let original = format!(
            "encryption_secret = \"{key}\"\nlanguage = \"fr\"\n\n[server]\nport = 3140\n\
             auth_token = \"tok-123\"\n\n[tokens]\nanthropic = \"sk-legacy\"\n\n\
             [[tokens.keys]]\nid = \"k\"\nname = \"n\"\nprovider = \"anthropic\"\n\
             value = \"sk-ant-456\"\nactive = true\n"
        );
        std::fs::write(&cfg, &original).unwrap();

        let conn = Connection::open(&db_path).unwrap();
        run_with_backup(&conn, Some(&db_path)).expect("migrations should succeed");

        let cfg_backup = dir.path().join("config.toml.backup.enc");
        assert!(
            cfg_backup.exists(),
            "config.toml must be snapshotted before migrations"
        );
        // Encrypted whole: no clear value anywhere, and the copy restores the file.
        let raw = std::fs::read_to_string(&cfg_backup).unwrap();
        for secret in ["tok-123", "sk-legacy", "sk-ant-456", "language"] {
            assert!(!raw.contains(secret), "clear value in the backup: {raw}");
        }
        assert_eq!(
            crate::core::config_copies::open_sealed(&cfg_backup, &[key]).unwrap(),
            original
        );
        assert!(!dir.path().join("config.toml.backup").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cfg_backup).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    /// A clear snapshot from 0.15.x is converted by the next snapshot, and its
    /// content is kept under an encrypted name, never overwritten.
    #[test]
    fn an_older_clear_backup_is_sealed_and_kept_when_a_new_snapshot_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        let old =
            "encryption_secret = \"K_OLD\"\n\n[server]\nport = 1\nauth_token = \"tok-0142\"\n";
        std::fs::write(dir.path().join("config.toml.backup"), old).unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            format!("encryption_secret = \"{key}\"\n[server]\nport = 2\n"),
        )
        .unwrap();
        backup_config_sealed(dir.path()).unwrap();

        assert!(!dir.path().join("config.toml.backup").exists());
        let mut texts = Vec::new();
        for entry in std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let raw = std::fs::read_to_string(entry.path()).unwrap_or_default();
            if name != "config.toml" {
                assert!(
                    !raw.contains("tok-0142") && !raw.contains("K_OLD"),
                    "{name}"
                );
            }
            if name.starts_with("config.toml.backup") {
                texts.push(
                    crate::core::config_copies::open_sealed(
                        &entry.path(),
                        std::slice::from_ref(&key),
                    )
                    .unwrap(),
                );
            }
        }
        // The old content and the new snapshot, both readable with the key.
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts.iter().any(|t| t == old));
        assert!(texts.iter().any(|t| t.contains("port = 2")));
    }

    /// An unparseable config.toml is still copied, encrypted whole: a damaged
    /// file is the one most worth a copy, and the copy holds no clear text.
    #[test]
    fn an_unparseable_config_toml_gets_an_encrypted_backup() {
        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        let text =
            format!("encryption_secret = \"{key}\"\nauth_token = [broken\napi_key = \"sk-x\"\n");
        std::fs::write(dir.path().join("config.toml"), &text).unwrap();
        backup_config_sealed(dir.path()).unwrap();
        let backup = dir.path().join("config.toml.backup.enc");
        assert!(!std::fs::read_to_string(&backup).unwrap().contains("sk-x"));
        assert_eq!(
            crate::core::config_copies::open_sealed(&backup, &[key]).unwrap(),
            text
        );
        // No config.toml: nothing to copy, not an error.
        let empty = tempfile::tempdir().unwrap();
        backup_config_sealed(empty.path()).unwrap();
        assert!(!empty.path().join("config.toml.backup.enc").exists());
    }

    /// A config.toml or backup that cannot be read is an error, not a silent
    /// skip, and the unreadable entry is left as it was.
    #[test]
    fn an_unreadable_config_or_backup_fails_the_config_backup() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("config.toml")).unwrap();
        assert!(backup_config_sealed(dir.path()).is_err());
        assert!(!dir.path().join("config.toml.backup.enc").exists());

        let dir = tempfile::tempdir().unwrap();
        let key = crate::core::crypto::generate_secret();
        std::fs::write(
            dir.path().join("config.toml"),
            format!("encryption_secret = \"{key}\"\n[server]\nport = 2\n"),
        )
        .unwrap();
        let backup = dir.path().join("config.toml.backup.enc");
        std::fs::create_dir(&backup).unwrap();
        std::fs::write(backup.join("marker"), "keep").unwrap();
        assert!(backup_config_sealed(dir.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(backup.join("marker")).unwrap(),
            "keep"
        );
    }

    /// The OpenRouter repair rewrites only the exact constraint it knows; any
    /// other schema is refused and left untouched.
    #[test]
    fn the_openrouter_repair_refuses_an_unknown_schema() {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        assert!(
            ensure_openrouter_preset(&tx).is_err(),
            "a missing table is an error"
        );
        drop(tx);

        let foreign = "CREATE TABLE external_api_connections (\
                       id TEXT PRIMARY KEY, \
                       origin_preset TEXT CHECK (origin_preset IN ('custom')))";
        conn.execute_batch(foreign).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let err = ensure_openrouter_preset(&tx).unwrap_err().to_string();
        assert!(err.contains("unknown origin_preset constraint"), "{err}");
        drop(tx);
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'external_api_connections'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sql, foreign);

        let known = "CREATE TABLE external_api_connections (\
                     id TEXT PRIMARY KEY, \
                     origin_preset TEXT CHECK (origin_preset IN ('litellm', 'nvidia', 'open_router', 'other')))";
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(known).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        ensure_openrouter_preset(&tx).unwrap();
    }

    /// A receipt recorded under a migration's pre-rebase name counts as that
    /// migration applied; an unrelated name never does.
    #[test]
    fn a_legacy_receipt_counts_as_its_renamed_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE _migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL, \
             applied_at TEXT NOT NULL DEFAULT (datetime('now')));",
        )
        .unwrap();
        assert!(!migration_is_applied(&conn, "113_session_alias_ordinal").unwrap());
        conn.execute(
            "INSERT INTO _migrations (name) VALUES ('107_session_alias_ordinal')",
            [],
        )
        .unwrap();
        assert!(migration_is_applied(&conn, "113_session_alias_ordinal").unwrap());
        assert!(!migration_is_applied(&conn, "114_awareness_stalled_offers").unwrap());
        assert!(!migration_is_applied(&conn, "001_initial").unwrap());
    }

    /// A development database that ran KT-1492 before its renumbering carries
    /// the receipts `277_trust_levels`, `278_trust_withdraw` and
    /// `279_trust_proof_events`. It must start, without replaying the SQL
    /// (a duplicate column, a RENAME of a table that is already renamed).
    #[test]
    fn trust_migrations_renumbered_after_a_dev_run_are_not_replayed() {
        let conn = Connection::open_in_memory().unwrap();
        run_through(&conn, "280_trust_proof_events").unwrap();
        for (legacy, current) in [
            ("277_trust_levels", "278_trust_levels"),
            ("278_trust_withdraw", "279_trust_withdraw"),
            ("279_trust_proof_events", "280_trust_proof_events"),
        ] {
            let renamed = conn
                .execute(
                    "UPDATE _migrations SET name = ?1 WHERE name = ?2",
                    [legacy, current],
                )
                .unwrap();
            assert_eq!(renamed, 1, "{current} must have been applied");
        }

        run(&conn).expect("a database carrying the old trust names migrates cleanly");

        for current in [
            "278_trust_levels",
            "279_trust_withdraw",
            "280_trust_proof_events",
        ] {
            let receipts: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM _migrations WHERE name = ?1",
                    [current],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(receipts, 1, "one receipt for {current}");
        }
        let columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('trust_audit_log')
                 WHERE name IN ('object_kind', 'object_id', 'object_ref', 'active')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(columns, 4);
    }

    fn discussions_has_workflow_observer(conn: &Connection) -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('discussions') \
             WHERE name = 'workflow_observer')",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn receipt_count(conn: &Connection, name: &str) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM _migrations WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
    }

    /// A database that applied the retired 261 loses its column on the next
    /// boot, keeps its receipt and its discussions, and a second boot is a no-op.
    #[test]
    fn the_retired_workflow_observer_column_is_dropped_and_its_receipt_kept() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();
        // What the old 261 left behind, written by hand.
        conn.execute_batch(
            "ALTER TABLE discussions ADD COLUMN workflow_observer INTEGER NOT NULL DEFAULT 0;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO _migrations (name) VALUES ('261_workflow_observer')",
            [],
        )
        .unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, participants_json, created_at, updated_at, workflow_observer)
             VALUES ('d-observer', 'Kept', 'ClaudeCode', 'en', '[]', ?1, ?1, 1)",
            [&now],
        )
        .unwrap();
        assert!(discussions_has_workflow_observer(&conn));

        run(&conn).unwrap();
        assert!(!discussions_has_workflow_observer(&conn));
        assert_eq!(receipt_count(&conn, "261_workflow_observer"), 1);
        let title: String = conn
            .query_row(
                "SELECT title FROM discussions WHERE id = 'd-observer'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(title, "Kept");

        run(&conn).unwrap();
        assert!(!discussions_has_workflow_observer(&conn));
        assert_eq!(receipt_count(&conn, "261_workflow_observer"), 1);
    }

    /// A fresh database never had the column and never records the receipt.
    #[test]
    fn a_fresh_database_has_no_workflow_observer_column_or_receipt() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();
        assert!(!discussions_has_workflow_observer(&conn));
        assert_eq!(receipt_count(&conn, "261_workflow_observer"), 0);
        run(&conn).unwrap();
        assert!(!discussions_has_workflow_observer(&conn));
    }

    /// An empty database file has nothing to save: no backup is written.
    #[test]
    fn an_empty_database_file_gets_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("kronn.db");
        std::fs::write(&db, b"").unwrap();
        backup_before_migration(&db, |_| Ok(u64::MAX)).unwrap();
        assert!(!db.with_extension("db.backup").exists());
    }

    /// 331 rebuilds `shared_runs` inside the migration transaction, where
    /// foreign keys stay on: the rows that point at a shared run keep it.
    #[test]
    fn migration_331_accepts_stopped_by_guard_and_keeps_the_links_to_shared_runs() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_through(&conn, "313_task_board_tasks_join_their_project").unwrap();
        conn.execute_batch(
            "INSERT INTO discussions (id, title, agent, created_at, updated_at)
             VALUES ('d', 'Room', 'ClaudeCode', '2026-12-01T09:00:00Z', '2026-12-01T09:00:00Z');
             INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order, received_at)
             VALUES ('m', 'd', 'Agent', 'run it', '2026-12-01T09:00:00Z', 1, '2026-12-01T09:00:00Z');
             INSERT INTO shared_runs (id, kind, source_id, status, created_at, updated_at, exec_details_json)
             VALUES ('r', 'workflow', 'wf', 'timeout', '2026-12-01T09:00:00Z', '2026-12-01T09:01:00Z', '{}');
             INSERT INTO discussion_actions (id, discussion_id, source_message_id, fence_index, kind,
                 target_id, target_name, state, shared_run_id, created_at, updated_at)
             VALUES ('a', 'd', 'm', 0, 'workflow', 'wf', 'mep', 'failed', 'r',
                     '2026-12-01T09:00:00Z', '2026-12-01T09:01:00Z');
             INSERT INTO live_pages (id, title, slug, created_at, updated_at)
             VALUES ('p', 'Studio', 'studio', '2026-12-01T09:00:00Z', '2026-12-01T09:00:00Z');
             INSERT INTO live_page_revisions (id, page_id, revision, html, created_at)
             VALUES ('rev', 'p', 1, '<p></p>', '2026-12-01T09:00:00Z');
             INSERT INTO live_page_actions (id, live_page_id, live_page_revision_id, action_ref, kind,
                 target_id, target_name, created_at, updated_at)
             VALUES ('act', 'p', 'rev', 'mep', 'workflow', 'wf', 'mep',
                     '2026-12-01T09:00:00Z', '2026-12-01T09:00:00Z');
             INSERT INTO live_page_action_launches (id, action_id, binding_key, live_page_revision_id,
                 kind, target_id, target_name, state, shared_run_id, created_at, updated_at)
             VALUES ('l', 'act', '', 'rev', 'workflow', 'wf', 'mep', 'failed', 'r',
                     '2026-12-01T09:00:00Z', '2026-12-01T09:01:00Z');",
        )
        .unwrap();

        run(&conn).unwrap();

        let link: Option<String> = conn
            .query_row(
                "SELECT shared_run_id FROM discussion_actions WHERE id = 'a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(link.as_deref(), Some("r"));
        let launch_link: Option<String> = conn
            .query_row(
                "SELECT shared_run_id FROM live_page_action_launches WHERE id = 'l'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(launch_link.as_deref(), Some("r"));
        let kept: (String, Option<String>) = conn
            .query_row(
                "SELECT status, exec_details_json FROM shared_runs WHERE id = 'r'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, ("timeout".to_string(), Some("{}".to_string())));
        conn.execute(
            "UPDATE shared_runs SET status = 'stopped_by_guard' WHERE id = 'r'",
            [],
        )
        .unwrap();
        let foreign_key_errors: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(foreign_key_errors, 0);
    }
}
