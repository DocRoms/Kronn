//! Hydratation d'un `WorkflowStep` Agent depuis un `QuickPrompt` référencé via
//! `step.quick_prompt_id`. Mirror de `quick_api_hydrate.rs` mais pour les
//! steps Agent qui réutilisent un Quick Prompt sauvegardé.
//!
//! Sémantique : per-field override. Le step gagne quand il a une valeur
//! explicite, sinon on utilise la valeur du QuickPrompt. Permet de définir
//! un prompt canonique côté QP et de l'override ponctuellement (ex: même
//! template, agent différent pour un workflow spécifique).
//!
//! Champs hydratés depuis le QP :
//! - `prompt_template` (si vide / whitespace côté step)
//! - `agent` (toujours overridable — le step déclare un agent par défaut)
//! - `tier` via `agent_settings.tier`
//! - `skill_ids` (si vide côté step)
//!
//! Par défaut, les `{{var}}` du QP sont résolus avec le `TemplateContext` du
//! workflow (launch_variables / state / steps.X). Un step peut aussi déclarer
//! `quick_prompt_variables` pour relier un nom portable du QP à une expression
//! dynamique du workflow, par exemple `production_errors` vers
//! `{{steps.shape.data.toppages}}`.

use crate::db::Database;
use crate::models::WorkflowStep;

/// Si `step.quick_prompt_id` est set, charge le QuickPrompt correspondant et
/// applique l'override per-field. Mutate `step` in place.
///
/// Retourne `Err(message)` si :
///   - Le QuickPrompt référencé est introuvable
///   - L'accès DB échoue
///
/// No-op si `quick_prompt_id` est `None`.
/// `run_id` is the workflow run loading it: a pinned run gets its pinned
/// revision (KT-1096).
pub async fn hydrate_step_from_quick_prompt(
    step: &mut WorkflowStep,
    db: &Database,
    run_id: Option<&str>,
) -> Result<(), String> {
    let qp_id = match step.quick_prompt_id.clone() {
        Some(id) => id,
        None => return Ok(()),
    };

    let qp_lookup = qp_id.clone();
    let pinned_run = run_id.map(str::to_string);
    let qp = match db
        .with_read_conn(move |conn| {
            let prompt = match crate::workflows::run_pins::quick_prompt_for(
                conn,
                pinned_run.as_deref(),
                &qp_lookup,
            )? {
                Ok(prompt) => prompt,
                Err(reason) => return Ok(Err(reason)),
            };
            if let Some(prompt) = &prompt {
                crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                    conn, prompt,
                )
                .map_err(anyhow::Error::msg)?;
            }
            Ok(Ok(prompt))
        })
        .await
    {
        Ok(Err(reason)) => return Err(reason),
        Ok(Ok(Some(q))) => q,
        Ok(Ok(None)) => {
            return Err(format!(
                "Agent step references QuickPrompt `{}` which does not exist.",
                qp_id
            ));
        }
        Err(e) => return Err(format!("QuickPrompt preflight failed: {}", e)),
    };
    // A pinned step loads that saved version's content; the QP's identity,
    // approval and connection stay the current ones.
    let mut qp = qp;
    if let Some(index) = step.quick_prompt_version {
        let lookup = qp_id.clone();
        let version = db
            .with_read_conn(move |conn| {
                crate::db::quick_prompts::get_quick_prompt_version(conn, &lookup, index)
            })
            .await
            .map_err(|e| format!("QuickPrompt preflight failed: {e}"))?
            .ok_or_else(|| {
                format!("Agent step references version {index} of QuickPrompt `{qp_id}`, which does not exist.")
            })?;
        apply_version(&mut qp, version);
        // The approval of a repository Quick Prompt covers a content: the
        // pinned one is checked too.
        let checked = qp.clone();
        db.with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn, &checked,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
        .map_err(|e| format!("QuickPrompt preflight failed: {e}"))?;
    }

    // `prompt_template` : un step a TOUJOURS un prompt_template (String,
    // pas Option). On considère qu'un prompt_template vide ou whitespace
    // signale "hérite du QP" — l'utilisateur qui veut override met du
    // texte non-vide.
    if step.prompt_template.trim().is_empty() {
        step.prompt_template = qp.prompt_template;
        for (variable, source) in &step.quick_prompt_variables {
            if variable.trim().is_empty() {
                continue;
            }
            step.prompt_template = step
                .prompt_template
                .replace(&format!("{{{{{variable}}}}}"), source);
        }
    }

    // `agent` : c'est aussi un champ obligatoire (pas Option). On laisse
    // toujours le step gagner, sauf si le step ne contient pas d'agent_settings
    // ET que le QP a un tier différent. Pour rester simple, on respecte le
    // step.agent toujours et on pousse seulement le tier du QP dans les
    // agent_settings si le step n'en a pas. Ça permet à l'utilisateur de
    // surcharger l'agent au niveau step (ex: le QP est calé sur Claude mais
    // ce workflow tourne avec Codex).
    //
    // Note d'override "subtile" : on pourrait imaginer écraser step.agent
    // par qp.agent quand le step est `ClaudeCode` (= default). Mais ça
    // créerait du magic invisible qu'on regretterait. Régle simple :
    // step.agent = source-of-truth, point.

    // `agent_settings` : si le step n'en a pas, on injecte un settings
    // minimal avec le `tier` du QP. Si le step en a un mais pas de tier,
    // on remplit. Sinon on respecte.
    // 0.8.10 — the QP may pin an explicit model (agent_settings.model). Copy it
    // onto the step when the step doesn't already set one, so a QP-driven step
    // runs on the QP's model (consumed via runner::effective_model_flag).
    // KT-2057 — the QP's model, reasoning effort and connection belong to the
    // QP's agent: a step that runs another agent (the step's agent wins, see
    // above) takes none of them, as a batch item does (`connection_for_batch_item`).
    let same_agent = step.agent == qp.agent;
    let qp_model = qp
        .agent_settings
        .as_ref()
        .and_then(|s| s.model.clone())
        .filter(|_| same_agent);
    // KT-646 — same rule as `qp_model`: copy the QP's explicit reasoning
    // effort onto the step when the step doesn't already set one, so a
    // QP-driven step actually carries the effort the QP author picked
    // (consumed via `runner::effective_reasoning_effort`).
    let qp_effort = qp
        .agent_settings
        .as_ref()
        .and_then(|s| s.reasoning_effort.clone())
        .filter(|_| same_agent);
    let qp_connection = qp.connection_id.clone().filter(|_| same_agent);
    match step.agent_settings.as_mut() {
        Some(settings) => {
            if settings.tier.is_none() {
                settings.tier = Some(qp.tier);
            }
            if settings.model.is_none() {
                settings.model = qp_model;
            }
            if settings.reasoning_effort.is_none() {
                settings.reasoning_effort = qp_effort;
            }
            // Same merge rule as the rest: an explicit step choice wins, and a
            // step that named no connection inherits the QP's. A blank id is
            // no connection (KT-2055).
            if settings
                .connection_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
            {
                settings.connection_id = qp_connection;
            }
        }
        None => {
            step.agent_settings = Some(crate::models::AgentSettings {
                fallback: None,
                tools: None,
                model: qp_model,
                tier: Some(qp.tier),
                reasoning_effort: qp_effort,
                max_tokens: None,
                connection_id: qp_connection,
                owner_browser: None,
            });
        }
    }

    // `skill_ids` : merge logique = step gagne si non-vide.
    if step.skill_ids.is_empty() {
        step.skill_ids = qp.skill_ids;
    }
    // 0.8.5 — same merge logic for the new QP-level bindings. Step-level
    // explicit choice always wins; otherwise inherit from the QP.
    if step.profile_ids.is_empty() {
        step.profile_ids = qp.profile_ids;
    }
    if step.directive_ids.is_empty() {
        step.directive_ids = qp.directive_ids;
    }

    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::{
        AgentType, ModelTier, PromptVariable, QuickPrompt, StepMode, StepOutputFormat, StepType,
    };
    use chrono::Utc;

    async fn seed_qp(db: &Database, qp: QuickPrompt) -> String {
        let qp_clone = qp.clone();
        db.with_conn(move |conn| crate::db::quick_prompts::insert_quick_prompt(conn, &qp_clone))
            .await
            .expect("insert QP");
        qp.id
    }

    fn make_qp(id: &str, prompt: &str) -> QuickPrompt {
        QuickPrompt {
            id: id.to_string(),
            pinned: false,
            name: "Test QP".to_string(),
            icon: "P".to_string(),
            prompt_template: prompt.to_string(),
            variables: vec![PromptVariable {
                name: "host".to_string(),
                label: "Host".to_string(),
                placeholder: "fr.example.com".to_string(),
                description: None,
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            }],
            agent: AgentType::ClaudeCode,
            connection_id: None,
            project_id: None,
            skill_ids: vec!["skill-a".to_string(), "skill-b".to_string()],
            profile_ids: vec!["coder".to_string()],
            directive_ids: vec!["concise".to_string()],
            tier: ModelTier::Reasoning,
            agent_settings: None,
            description: String::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    /// KT-2594 — the prompt that reads the output may live in the Quick Prompt.
    #[tokio::test]
    async fn an_exec_output_read_by_a_quick_prompt_gets_the_agent_limit() {
        use crate::workflows::exec_step::{output_limit_in_run, MAX_AGENT_INPUT_BYTES};
        let db = Database::open_in_memory().unwrap();
        seed_qp(
            &db,
            make_qp("reads", "Review {{steps.write_ctx.data.stdout}}"),
        )
        .await;
        seed_qp(
            &db,
            make_qp("other", "Review {{steps.write_ctx.data.stdout_file}}"),
        )
        .await;
        let exec = WorkflowStep {
            name: "write_ctx".into(),
            step_type: StepType::Exec,
            ..WorkflowStep::default()
        };
        for (prompt, raised) in [("reads", true), ("other", false), ("missing", false)] {
            let steps = [exec.clone(), blank_step(Some(prompt.into()))];
            let limit = output_limit_in_run(&exec, &steps, &[], &db, None).await;
            assert_eq!(limit == MAX_AGENT_INPUT_BYTES, raised, "{prompt}");
        }
    }

    fn blank_step(quick_prompt_id: Option<String>) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            name: "agent_step".to_string(),
            step_type: StepType::Agent,
            description: None,
            agent: AgentType::ClaudeCode,
            prompt_template: String::new(),
            mode: StepMode::Normal,
            output_format: StepOutputFormat::FreeText,
            mcp_config_ids: vec![],
            agent_settings: None,
            on_result: vec![],
            on_timeout: None,
            stall_timeout_secs: None,
            max_duration_secs: None,
            retry: None,
            delay_after_secs: None,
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
            quick_prompt_id,
            quick_prompt_variables: std::collections::HashMap::new(),
            notify_config: None,
            api_plugin_slug: None,
            api_config_id: None,
            api_endpoint_path: None,
            api_method: None,
            api_path_params: None,
            api_query: None,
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
            exec_command: None,
            exec_args: vec![],
            exec_timeout_secs: None,
            exec_setup_command: None,
            exec_setup_args: vec![],
            exec_stdin: None,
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
            quick_prompt_version: None,
        }
    }

    #[tokio::test]
    async fn no_quick_prompt_id_is_noop() {
        let db = Database::open_in_memory().unwrap();
        let mut step = blank_step(None);
        let before = step.clone();
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.prompt_template, before.prompt_template);
        assert_eq!(step.skill_ids, before.skill_ids);
    }

    #[tokio::test]
    async fn missing_quick_prompt_returns_clear_error() {
        let db = Database::open_in_memory().unwrap();
        let mut step = blank_step(Some("nonexistent".to_string()));
        let err = hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap_err();
        assert!(err.contains("QuickPrompt"), "error mentions QP: {}", err);
        assert!(err.contains("nonexistent"), "error mentions id: {}", err);
    }

    #[tokio::test]
    async fn hydrates_empty_prompt_template_from_qp() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-1", "Audit le host {{host}}")).await;
        let mut step = blank_step(Some(qp_id));
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.prompt_template, "Audit le host {{host}}");
        assert_eq!(step.skill_ids, vec!["skill-a", "skill-b"]);
        // tier injecté dans agent_settings (créé par le helper)
        assert!(step.agent_settings.is_some());
        assert_eq!(
            step.agent_settings.as_ref().unwrap().tier,
            Some(ModelTier::Reasoning)
        );
    }

    #[tokio::test]
    async fn a_pinned_step_loads_its_version_and_an_unknown_one_is_refused() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-pinned", "First wording")).await;
        let mut edited = make_qp("qp-pinned", "Second wording");
        edited.skill_ids = vec!["skill-c".into()];
        db.with_conn(move |conn| crate::db::quick_prompts::update_quick_prompt(conn, &edited))
            .await
            .unwrap();

        let mut pinned = blank_step(Some(qp_id.clone()));
        pinned.quick_prompt_version = Some(1);
        hydrate_step_from_quick_prompt(&mut pinned, &db, None)
            .await
            .unwrap();
        assert_eq!(pinned.prompt_template, "First wording");
        assert_eq!(pinned.skill_ids, vec!["skill-a", "skill-b"]);

        let mut latest = blank_step(Some(qp_id.clone()));
        hydrate_step_from_quick_prompt(&mut latest, &db, None)
            .await
            .unwrap();
        assert_eq!(latest.prompt_template, "Second wording");

        let mut unknown = blank_step(Some(qp_id));
        unknown.quick_prompt_version = Some(9);
        let err = hydrate_step_from_quick_prompt(&mut unknown, &db, None)
            .await
            .unwrap_err();
        assert!(err.contains("version 9"), "{err}");
    }

    #[tokio::test]
    async fn maps_portable_qp_variable_to_workflow_expression() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(
            &db,
            make_qp(
                "qp-workflow-binding",
                "Analyse ces erreurs : {{production_errors}}",
            ),
        )
        .await;
        let mut step = blank_step(Some(qp_id));
        step.quick_prompt_variables.insert(
            "production_errors".to_string(),
            "{{steps.shape.data.toppages}}".to_string(),
        );

        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();

        assert_eq!(
            step.prompt_template,
            "Analyse ces erreurs : {{steps.shape.data.toppages}}"
        );
    }

    #[tokio::test]
    async fn inline_prompt_override_ignores_qp_variable_bindings() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(
            &db,
            make_qp("qp-workflow-binding-override", "QP {{production_errors}}"),
        )
        .await;
        let mut step = blank_step(Some(qp_id));
        step.prompt_template = "Inline {{production_errors}}".to_string();
        step.quick_prompt_variables.insert(
            "production_errors".to_string(),
            "{{steps.shape.data.toppages}}".to_string(),
        );

        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();

        assert_eq!(step.prompt_template, "Inline {{production_errors}}");
    }

    #[tokio::test]
    async fn hydrates_qp_model_into_step() {
        // Also exercises the QP DB round-trip: seed_qp inserts with
        // agent_settings, hydrate reads it back via get_quick_prompt.
        let db = Database::open_in_memory().unwrap();
        let mut qp = make_qp("qp-model", "Résumez {{host}}");
        qp.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: Some("qwen3:8b".to_string()),
            tier: None,
            reasoning_effort: None,
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(
            step.agent_settings.as_ref().and_then(|s| s.model.clone()),
            Some("qwen3:8b".to_string()),
            "QP's explicit model must reach the step (and survive the DB round-trip)"
        );
    }

    /// A real connection row, because `quick_prompts.connection_id` is a
    /// foreign key — the identity has to exist for the QP to persist at all.
    async fn seed_connection(db: &Database, id: &str) {
        let owned = id.to_string();
        db.with_conn(move |conn| {
            let now = chrono::Utc::now();
            crate::db::external_api_connections::insert(
                conn,
                &crate::models::ExternalApiConnection {
                    id: owned.clone(),
                    display_name: owned.clone(),
                    mention_alias: owned.clone(),
                    endpoint: Some("https://api.example.test".into()),
                    credential_slug: format!("credential-{owned}"),
                    origin_preset: crate::models::ExternalApiConnectionPreset::Other,
                    economy_model: None,
                    default_model: Some("model".into()),
                    reasoning_model: None,
                    created_at: now,
                    updated_at: now,
                    image_model: None,
                    video_model: None,
                    decision_model: None,
                    tools_enabled: None,
                    media_endpoint: None,
                },
            )
        })
        .await
        .expect("seed connection");
    }

    #[tokio::test]
    async fn hydrates_the_qp_connection_so_a_custom_step_knows_which_one() {
        // `AgentType::Custom` is shared by every named HTTP connection, so a
        // step that inherits a QP without its connection id has no way to say
        // which provider it meant — and the runner refuses the spawn.
        let db = Database::open_in_memory().unwrap();
        seed_connection(&db, "conn-openrouter").await;
        let mut qp = make_qp("qp-conn", "Ask {{host}}");
        qp.connection_id = Some("conn-openrouter".to_string());
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));

        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();

        assert_eq!(
            step.agent_settings
                .as_ref()
                .and_then(|s| s.connection_id.clone()),
            Some("conn-openrouter".to_string()),
            "the QP's connection must reach the step"
        );
    }

    #[tokio::test]
    async fn an_explicit_step_connection_wins_over_the_qp_one() {
        let db = Database::open_in_memory().unwrap();
        seed_connection(&db, "conn-from-qp").await;
        seed_connection(&db, "conn-on-step").await;
        let mut qp = make_qp("qp-conn2", "x");
        qp.connection_id = Some("conn-from-qp".to_string());
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));
        step.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: None,
            tier: None,
            reasoning_effort: None,
            max_tokens: None,
            connection_id: Some("conn-on-step".to_string()),
            owner_browser: None,
        });

        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();

        assert_eq!(
            step.agent_settings
                .as_ref()
                .and_then(|s| s.connection_id.clone()),
            Some("conn-on-step".to_string()),
            "an explicit step connection must win, like model and tier already do"
        );
    }

    #[tokio::test]
    async fn a_step_running_another_agent_takes_neither_the_qp_connection_nor_its_model() {
        // KT-2057 — the step's agent wins; the QP's connection and model are
        // that other agent's, so carrying them over would run the step against
        // a connection (and its key) it never named.
        let db = Database::open_in_memory().unwrap();
        seed_connection(&db, "conn-of-the-qp").await;
        let mut qp = make_qp("qp-other-agent", "x");
        qp.agent = AgentType::Custom;
        qp.connection_id = Some("conn-of-the-qp".to_string());
        qp.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: Some("model-of-the-qp".to_string()),
            tier: None,
            reasoning_effort: Some("xhigh".to_string()),
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));

        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();

        assert_eq!(step.agent, AgentType::ClaudeCode);
        let settings = step.agent_settings.as_ref().expect("tier still hydrated");
        assert_eq!(settings.connection_id, None);
        assert_eq!(settings.model, None);
        assert_eq!(settings.reasoning_effort, None);
        assert_eq!(settings.tier, Some(ModelTier::Reasoning));
    }

    #[tokio::test]
    async fn step_model_wins_over_qp_model() {
        let db = Database::open_in_memory().unwrap();
        let mut qp = make_qp("qp-model2", "x");
        qp.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: Some("qwen3:8b".to_string()),
            tier: None,
            reasoning_effort: None,
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));
        step.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: Some("llama3.3:70b".to_string()),
            tier: None,
            reasoning_effort: None,
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(
            step.agent_settings.as_ref().and_then(|s| s.model.clone()),
            Some("llama3.3:70b".to_string()),
            "an explicit step model must win over the QP's"
        );
    }

    #[tokio::test]
    async fn hydrates_qp_reasoning_effort_into_step() {
        // KT-646 — mirrors `hydrates_qp_model_into_step`: the QP's explicit
        // reasoning effort must reach the step the same way its model does.
        let db = Database::open_in_memory().unwrap();
        let mut qp = make_qp("qp-effort", "Résumez {{host}}");
        qp.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: None,
            tier: None,
            reasoning_effort: Some("high".to_string()),
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(
            step.agent_settings
                .as_ref()
                .and_then(|s| s.reasoning_effort.clone()),
            Some("high".to_string()),
            "QP's explicit reasoning effort must reach the step (and survive the DB round-trip)"
        );
    }

    #[tokio::test]
    async fn step_reasoning_effort_wins_over_qp_reasoning_effort() {
        let db = Database::open_in_memory().unwrap();
        let mut qp = make_qp("qp-effort2", "x");
        qp.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: None,
            tier: None,
            reasoning_effort: Some("high".to_string()),
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        let qp_id = seed_qp(&db, qp).await;
        let mut step = blank_step(Some(qp_id));
        step.agent_settings = Some(crate::models::AgentSettings {
            fallback: None,
            tools: None,
            model: None,
            tier: None,
            reasoning_effort: Some("low".to_string()),
            max_tokens: None,
            connection_id: None,
            owner_browser: None,
        });
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(
            step.agent_settings
                .as_ref()
                .and_then(|s| s.reasoning_effort.clone()),
            Some("low".to_string()),
            "an explicit step reasoning effort must win over the QP's"
        );
    }

    #[tokio::test]
    async fn step_prompt_template_wins_when_set() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-2", "QP version")).await;
        let mut step = blank_step(Some(qp_id));
        // L'utilisateur a écrit son propre prompt — il doit gagner.
        step.prompt_template = "Step override version".to_string();
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.prompt_template, "Step override version");
    }

    #[tokio::test]
    async fn step_skill_ids_win_when_non_empty() {
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-3", "...")).await;
        let mut step = blank_step(Some(qp_id));
        step.skill_ids = vec!["step-skill".to_string()];
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.skill_ids, vec!["step-skill"]);
    }

    #[tokio::test]
    async fn step_profile_and_directive_ids_inherited_from_qp_when_empty() {
        // 0.8.5 — hydrate also flows profile_ids + directive_ids from the
        // QP into the step when the step itself has none set.
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-bind", "...")).await;
        let mut step = blank_step(Some(qp_id));
        // step has empty profile_ids/directive_ids; hydrate should inherit.
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.profile_ids, vec!["coder"]);
        assert_eq!(step.directive_ids, vec!["concise"]);
    }

    #[tokio::test]
    async fn step_profile_and_directive_ids_win_when_explicit() {
        // 0.8.5 — when the step has its own explicit bindings, hydrate
        // must NOT overwrite them (same merge logic as skill_ids).
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-bind-2", "...")).await;
        let mut step = blank_step(Some(qp_id));
        step.profile_ids = vec!["step-profile".to_string()];
        step.directive_ids = vec!["step-directive".to_string()];
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.profile_ids, vec!["step-profile"]);
        assert_eq!(step.directive_ids, vec!["step-directive"]);
    }

    #[tokio::test]
    async fn whitespace_only_prompt_treated_as_empty() {
        // Cohérent avec l'interprétation "vide" — un user qui colle des
        // espaces n'a pas écrit de vrai override.
        let db = Database::open_in_memory().unwrap();
        let qp_id = seed_qp(&db, make_qp("qp-ws", "Real QP prompt")).await;
        let mut step = blank_step(Some(qp_id));
        step.prompt_template = "   \n  ".to_string();
        hydrate_step_from_quick_prompt(&mut step, &db, None)
            .await
            .unwrap();
        assert_eq!(step.prompt_template, "Real QP prompt");
    }
}

/// The content a Quick Prompt version saved, over the current Quick Prompt.
pub fn apply_version(
    qp: &mut crate::models::QuickPrompt,
    version: crate::models::QuickPromptVersion,
) {
    qp.prompt_template = version.prompt_template;
    qp.variables = version.variables;
    qp.skill_ids = version.skill_ids;
    qp.profile_ids = version.profile_ids;
    qp.directive_ids = version.directive_ids;
    qp.agent = version.agent;
    qp.tier = version.tier;
}
