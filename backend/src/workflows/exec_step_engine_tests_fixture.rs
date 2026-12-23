//! Fixtures of the tests of `workflows::exec_step`, on either side of the crate limit.
#![allow(unused_imports)]
use crate::core::background_priority::{self, Priority};
use crate::core::cmd::async_cmd_planned;
use crate::models::*;
use crate::workflows::exec_step::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A run directory laid out like a real one (`<base>/<own>/<key>/<run>`),
/// which Kronn opens from its root fd (KT-1585).
pub(crate) fn run_dir() -> (tempfile::TempDir, PathBuf) {
    let base = tempfile::tempdir().unwrap();
    let run = base.path().join("kronn-run-artifacts/key/run");
    std::fs::create_dir_all(&run).unwrap();
    (base, run)
}

pub(crate) fn exec_step(
    name: &str,
    command: Option<&str>,
    args: Vec<&str>,
    timeout_secs: Option<u32>,
) -> WorkflowStep {
    WorkflowStep {
        exec_approved_by_trust: None,
        id: None,
        name: name.into(),
        step_type: StepType::Exec,
        description: None,
        agent: AgentType::ClaudeCode,
        prompt_template: String::new(),
        mode: StepMode::Normal,
        output_format: StepOutputFormat::Structured,
        on_result: vec![],
        on_timeout: None,
        agent_settings: None,
        stall_timeout_secs: None,
        max_duration_secs: None,
        retry: None,
        delay_after_secs: None,
        mcp_config_ids: vec![],
        skill_ids: vec![],
        external_effect: false,
        shadows: Vec::new(),
        shadow_merge: None,
        profile_ids: vec![],
        directive_ids: vec![],
        batch_quick_prompt_id: None,
        batch_items_from: None,
        batch_wait_for_completion: None,
        batch_max_items: None,
        batch_workspace_mode: None,
        batch_chain_prompt_ids: vec![],
        batch_concurrent_limit: None,
        quick_api_id: None,
        notify_config: None,
        api_plugin_slug: None,
        api_config_id: None,
        api_endpoint_path: None,
        api_method: None,
        api_query: None,
        api_path_params: None,
        api_headers: None,
        api_body: None,
        api_extract: None,
        api_pagination: None,
        api_timeout_ms: None,
        api_max_retries: None,
        api_output_var: None,
        api_response: None,
        gate_message: None,
        gate_request_changes_target: None,
        gate_request_changes_targets: Vec::new(),
        gate_notify_url: None,
        gate_checkpoint_before: None,
        gate_auto_approve_after_secs: None,
        exec_command: command.map(String::from),
        exec_args: args.into_iter().map(String::from).collect(),
        exec_timeout_secs: timeout_secs,
        exec_setup_command: None,
        exec_setup_args: vec![],
        exec_stdin: None,
        quick_prompt_id: None,
        quick_prompt_version: None,
        quick_prompt_variables: std::collections::HashMap::new(),
        json_data_payload: None,
        collect_api_data: None,
        transform_data: None,
        page_publish: None,
        task_board: None,
        decide: None,
        sub_workflow_id: None,
        sub_workflow_foreach_file: None,
        multi_agent_review: None,
        room_id: None,
        read_only_repos: vec![],
        delegate_subtasks: None,
        exec_script_files: vec![],
        exec_unmodelled_args_approved: None,
        exec_agent_written: None,
        exec_agent_lines: vec![],
        sub_workflow_variables: std::collections::HashMap::new(),
    }
}
