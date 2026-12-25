//! Pure prompt builders extracted from `api::discussions`.
//!
//! Prompt-building entry points:
//! - [`build_agent_prompt`] — serialise a discussion's history into the
//!   prompt a single agent sees (with summary injection + budget-aware
//!   truncation).
//! - [`build_agent_delta_prompt`] — preserve every unseen message for a
//!   continuation whose complete size is checked by the discussion layer.
//! - [`build_orchestration_prompt`] — one debate round's prompt for a
//!   specific agent, across up to 3 locales (fr/es/en-default).
//! - [`build_synthesis_prompt`] — final-round synthesis prompt that
//!   collapses the debate into agreements/disagreements/recommendation.
//!
//! These are all pure functions: they take refs and return owned
//! `String`s. No side effects, no async, no DB. Centralising them here
//! keeps `discussions.rs` focused on the handler/SSE plumbing.
//!
//! See `disc_helpers.rs` for the small text/agent utilities reused here.

use crate::core::context_files::nul_safe_prompt;
use crate::models::{AgentType, Discussion, DiscussionMessage, MessageRole};

use super::disc_helpers::{
    agent_display_name, agent_prompt_budget, language_instruction, smart_truncate,
};

/// Per-round debate context fed to [`build_orchestration_prompt`].
///
/// Lifetimes: all `&'a` refs borrow from the orchestration driver — the
/// builder only needs them for the duration of its call and never holds
/// on to them past the returned `String`.
pub struct OrchestrationContext<'a> {
    pub question: &'a str,
    pub current_agent: &'a AgentType,
    pub all_agents: &'a [String],
    pub previous_rounds: &'a [Vec<(String, String)>],
    pub round: u32,
    pub max_rounds: u32,
    pub lang: &'a str,
    pub conversation_context: &'a str,
}

pub fn build_orchestration_prompt(ctx: &OrchestrationContext) -> String {
    let agent_name = agent_display_name(ctx.current_agent);

    // Conversation context section (prior exchanges before the debated question)
    let conv_section = if ctx.conversation_context.is_empty() {
        String::new()
    } else {
        match ctx.lang {
            "fr" => format!(
                "Contexte de la conversation precedente (ne pas repeter) :\n\n{}\n\n",
                ctx.conversation_context
            ),
            "es" => format!(
                "Contexto de la conversacion anterior (no repetir) :\n\n{}\n\n",
                ctx.conversation_context
            ),
            _ => format!(
                "Previous conversation context (do not repeat) :\n\n{}\n\n",
                ctx.conversation_context
            ),
        }
    };

    let prompt = if ctx.round == 1 {
        match ctx.lang {
            "fr" => format!(
                "Vous etes {} dans un debat technique entre agents IA ({}).\n\
                {}\
                Donnez votre point de vue unique sur la question ci-dessous.\n\
                Soyez concis et precis (max 200 mots). Ne repetez PAS la question.\n\
                Concentrez-vous sur votre expertise specifique.\n\
                Repondez en francais.\n\n\
                Question : {}",
                agent_name,
                ctx.all_agents.join(", "),
                conv_section,
                ctx.question
            ),
            "es" => format!(
                "Eres {} en un debate tecnico entre agentes IA ({}).\n\
                {}\
                Da tu perspectiva unica sobre la pregunta.\n\
                Se conciso y preciso (max 200 palabras). NO repitas la pregunta.\n\
                Responde en espanol.\n\n\
                Pregunta: {}",
                agent_name,
                ctx.all_agents.join(", "),
                conv_section,
                ctx.question
            ),
            _ => format!(
                "You are {} in a technical debate between AI agents ({}).\n\
                {}\
                Give your unique perspective on the question below.\n\
                Be concise and precise (max 200 words). Do NOT repeat the question.\n\
                Focus on your specific expertise and what you uniquely bring.\n\
                Respond in English.\n\n\
                Question: {}",
                agent_name,
                ctx.all_agents.join(", "),
                conv_section,
                ctx.question
            ),
        }
    } else {
        let mut prompt = match ctx.lang {
            "fr" => format!(
                "Vous etes {} au round {}/{} d'un debat technique ({}).\n\
                Voici les echanges precedents :\n\n",
                agent_name,
                ctx.round,
                ctx.max_rounds,
                ctx.all_agents.join(", ")
            ),
            "es" => format!(
                "Eres {} en la ronda {}/{} de un debate tecnico ({}).\n\
                Intercambios anteriores:\n\n",
                agent_name,
                ctx.round,
                ctx.max_rounds,
                ctx.all_agents.join(", ")
            ),
            _ => format!(
                "You are {} in round {}/{} of a technical debate ({}).\n\
                Here are the previous exchanges:\n\n",
                agent_name,
                ctx.round,
                ctx.max_rounds,
                ctx.all_agents.join(", ")
            ),
        };

        if !ctx.conversation_context.is_empty() {
            prompt.push_str(&conv_section);
        }

        for (r_idx, round_data) in ctx.previous_rounds.iter().enumerate() {
            prompt.push_str(&format!("--- Round {} ---\n", r_idx + 1));
            for (name, response) in round_data {
                let truncated = smart_truncate(response, 500);
                prompt.push_str(&format!("{}: {}\n\n", name, truncated));
            }
        }

        match ctx.lang {
            "fr" => prompt.push_str(&format!(
                "Question originale : {}\n\n\
                REGLES IMPORTANTES :\n\
                - Ne repetez PAS ce que les autres ont dit. Ne resumez PAS les rounds precedents.\n\
                - Ne parlez QUE si vous avez quelque chose de NOUVEAU : un desaccord, une nuance, une correction.\n\
                - Si vous etes d'accord avec tout, repondez juste : \"Je suis d'accord avec le consensus.\" et arretez-vous.\n\
                - Si c'est le round {}/{}, donnez votre position FINALE en 1-2 phrases.\n\
                - Max 150 mots.\n\
                Repondez en francais.",
                ctx.question, ctx.round, ctx.max_rounds
            )),
            "es" => prompt.push_str(&format!(
                "Pregunta original: {}\n\n\
                REGLAS IMPORTANTES:\n\
                - NO repitas lo que otros dijeron. NO resumas rondas anteriores.\n\
                - Solo habla si tienes algo NUEVO: un desacuerdo, un matiz, una correccion.\n\
                - Si estas de acuerdo con todo, responde: \"Estoy de acuerdo con el consenso.\" y para.\n\
                - Si es la ronda {}/{}, da tu posicion FINAL en 1-2 frases.\n\
                - Max 150 palabras.\n\
                Responde en espanol.",
                ctx.question, ctx.round, ctx.max_rounds
            )),
            _ => prompt.push_str(&format!(
                "Original question: {}\n\n\
                IMPORTANT RULES:\n\
                - Do NOT repeat what others said. Do NOT summarize previous rounds.\n\
                - Only speak if you have something NEW to add: a disagreement, a nuance, a correction.\n\
                - If you agree with everything said, just state: \"I agree with the consensus.\" and stop.\n\
                - If this is round {}/{}, give your FINAL position in 1-2 sentences.\n\
                - Max 150 words.\n\
                Respond in English.",
                ctx.question, ctx.round, ctx.max_rounds
            )),
        }
        prompt
    };
    nul_safe_prompt(prompt)
}

pub fn build_synthesis_prompt(
    question: &str,
    all_rounds: &[Vec<(String, String)>],
    lang: &str,
) -> String {
    let mut ctx = match lang {
        "fr" => format!(
            "Tu synthetises un debat technique entre agents IA.\n\n\
            Question : {}\n\n",
            question
        ),
        "es" => format!(
            "Sintetizas un debate tecnico entre agentes IA.\n\n\
            Pregunta: {}\n\n",
            question
        ),
        _ => format!(
            "You are synthesizing a technical debate between AI agents.\n\n\
            Question: {}\n\n",
            question
        ),
    };

    let initial_label = match lang {
        "fr" => "--- Positions initiales ---",
        "es" => "--- Posiciones iniciales ---",
        _ => "--- Initial positions ---",
    };
    let final_label = match lang {
        "fr" => format!("--- Positions finales (round {}) ---", all_rounds.len()),
        "es" => format!("--- Posiciones finales (ronda {}) ---", all_rounds.len()),
        _ => format!("--- Final positions (round {}) ---", all_rounds.len()),
    };

    if let Some(first) = all_rounds.first() {
        ctx.push_str(&format!("{}\n", initial_label));
        for (name, response) in first {
            ctx.push_str(&format!("{}: {}\n\n", name, smart_truncate(response, 400)));
        }
    }
    if all_rounds.len() > 1 {
        if let Some(last) = all_rounds.last() {
            ctx.push_str(&format!("{}\n", final_label));
            for (name, response) in last {
                ctx.push_str(&format!("{}: {}\n\n", name, smart_truncate(response, 400)));
            }
        }
    }

    match lang {
        "fr" => ctx.push_str(
            "Produisez une synthese claire et actionnable :\n\
            1. Points d'ACCORD (convergences entre tous les agents)\n\
            2. DESACCORDS restants (s'il y en a)\n\
            3. RECOMMANDATION FINALE\n\
            Soyez concis et structure. Repondez en francais.",
        ),
        "es" => ctx.push_str(
            "Produce una sintesis clara y accionable:\n\
            1. Puntos de ACUERDO (convergencias entre todos los agentes)\n\
            2. DESACUERDOS restantes (si los hay)\n\
            3. RECOMENDACION FINAL\n\
            Se conciso y estructurado. Responde en espanol.",
        ),
        _ => ctx.push_str(
            "Produce a clear, actionable synthesis:\n\
            1. Points of AGREEMENT (what all agents converge on)\n\
            2. Remaining DISAGREEMENTS (if any)\n\
            3. FINAL RECOMMENDATION\n\
            Be concise and structured. Respond in English.",
        ),
    }
    nul_safe_prompt(ctx)
}

/// Build the agent prompt with conversation history, respecting the
/// agent's prompt budget.
///
/// Strategy: always include the latest user message. Then fill backwards
/// from recent messages until we hit the budget. If older messages are
/// truncated, prepend a notice. `extra_context_len` is the size of
/// profiles + skills + directives + MCP that will be added alongside
/// this prompt (so we don't exceed the agent's total budget).
/// Notice injected when the discussion runs in an isolated git worktree.
///
/// Without it, agents (especially Claude Code) touch files but don't commit —
/// the branch stays at the base commit and the user sees nothing when they
/// check out the branch from outside the worktree. The notice names the branch
/// explicitly and asks for a final commit, which gets the default behavior
/// right in ~80% of runs. The UI badge on the git-panel icon is the safety
/// net for the remaining cases.
/// Which runtimes have the native plan/task tools declared with their request.
/// Extracted so the prompt and the tests read the SAME predicate: telling a model it
/// has these tools when it does not makes it hallucinate calls, and not telling it
/// when it does makes it refuse to use them — both have shipped once.
pub fn agent_has_native_planning(agent_type: &AgentType) -> bool {
    crate::agents::runner::is_http_chat_agent(agent_type)
}

fn isolated_worktree_notice(disc: &Discussion) -> String {
    if disc.workspace_mode != "Isolated" {
        return String::new();
    }
    let branch = match disc.worktree_branch.as_deref() {
        Some(b) if !b.is_empty() => b,
        _ => return String::new(),
    };
    match disc.language.as_str() {
        "fr" => format!(
            "[ISOLATION GIT — branche dédiée]\n\
             Vous travaillez dans un worktree sur la branche `{}`. Toute \
             modification de fichier reste locale au worktree tant que vous ne \
             commitez pas. Après avoir terminé vos modifications :\n\
             1. `git status` pour lister les fichiers touchés\n\
             2. `git add <fichiers>` (ou `git add -A` si tout est pertinent)\n\
             3. `git commit -m \"<message descriptif>\"`\n\
             Sans ce commit, la branche reste vide côté utilisateur. Ne poussez pas \
             sauf demande explicite.\n\n",
            branch
        ),
        "es" => format!(
            "[AISLAMIENTO GIT — rama dedicada]\n\
             Trabajas en un worktree en la rama `{}`. Cualquier modificación \
             de archivo queda local al worktree hasta que hagas commit. Al \
             terminar tus cambios :\n\
             1. `git status` para listar los archivos modificados\n\
             2. `git add <archivos>` (o `git add -A` si todo es relevante)\n\
             3. `git commit -m \"<mensaje descriptivo>\"`\n\
             Sin este commit, la rama permanece vacía para el usuario. No hagas \
             push salvo petición explícita.\n\n",
            branch
        ),
        _ => format!(
            "[GIT ISOLATION — dedicated branch]\n\
             You are working in a worktree on branch `{}`. File modifications \
             stay local to the worktree until you commit. Once your changes \
             are done:\n\
             1. `git status` to list touched files\n\
             2. `git add <files>` (or `git add -A` if all relevant)\n\
             3. `git commit -m \"<descriptive message>\"`\n\
             Without this commit, the branch stays empty from the user's \
             perspective. Do not push unless explicitly asked.\n\n",
            branch
        ),
    }
}

/// Speaker label of an agent turn. A joined CLI session is named by its room
/// alias so a native agent of the same provider never reads that session's
/// turns as its own (KT-1201).
fn transcript_agent_label(message: &DiscussionMessage) -> String {
    let Some(agent) = message.agent_type.as_ref() else {
        return "Agent".into();
    };
    let name = agent_display_name(agent);
    match message.author_cli_ordinal {
        Some(ordinal) => match crate::db::discussion_sessions::cli_session_alias(
            &format!("{agent:?}"),
            Some(ordinal),
        ) {
            Some(alias) => format!("{name} (joined CLI session {alias})"),
            None => format!("{name} (joined CLI session)"),
        },
        None => name,
    }
}

fn reply_context(message: &DiscussionMessage, messages: &[DiscussionMessage]) -> String {
    let Some(reply_id) = message.reply_to_message_id.as_deref() else {
        return String::new();
    };
    let message_ref = format!("MSG-{}", reply_id.chars().take(8).collect::<String>());
    let Some(target) = messages.iter().find(|candidate| candidate.id == reply_id) else {
        return format!("[Reply to missing message {message_ref}]\n");
    };
    let author = target
        .agent_type
        .as_ref()
        .map(|_| transcript_agent_label(target))
        .or_else(|| target.author_pseudo.clone())
        .unwrap_or_else(|| match target.role {
            MessageRole::User => "User".into(),
            MessageRole::Agent => "Agent".into(),
            MessageRole::System => "System".into(),
        });
    let normalized = target
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut excerpt = normalized.chars().take(120).collect::<String>();
    if normalized.chars().count() > 120 {
        excerpt.push('…');
    }
    format!("[Reply to {message_ref} by {author}: {excerpt}]\n")
}

pub fn build_agent_prompt(
    disc: &Discussion,
    agent_type: &AgentType,
    extra_context_len: usize,
) -> String {
    build_agent_prompt_with_planning(
        disc,
        agent_type,
        extra_context_len,
        agent_has_native_planning(agent_type),
    )
}

/// A named HTTP connection can opt out of all tools. Its prompt then uses
/// the same human-reviewed proposals as any other runtime without Planning.
pub fn build_agent_prompt_with_planning(
    disc: &Discussion,
    agent_type: &AgentType,
    extra_context_len: usize,
    native_planning: bool,
) -> String {
    nul_safe_prompt(build_agent_prompt_inner(
        disc,
        agent_type,
        extra_context_len,
        false,
        native_planning,
    ))
}

/// Render every unseen message for a proven session continuation. The caller
/// accepts this result only when it is smaller than the ordinary bounded full
/// prompt; truncating a delta here would silently lose interleaved messages.
/// Old summary indices and a pinned first message refer to the full history,
/// not to the sliced delta, so neither may skip rows in this rendering.
pub fn build_agent_delta_prompt(
    disc: &Discussion,
    agent_type: &AgentType,
    extra_context_len: usize,
) -> String {
    let mut delta = disc.clone();
    delta.summary_cache = None;
    delta.summary_up_to_msg_idx = None;
    delta.pin_first_message = false;
    nul_safe_prompt(build_agent_prompt_inner(
        &delta,
        agent_type,
        extra_context_len,
        true,
        agent_has_native_planning(agent_type),
    ))
}

fn build_agent_prompt_inner(
    disc: &Discussion,
    agent_type: &AgentType,
    extra_context_len: usize,
    is_delta: bool,
    agent_has_native_planning: bool,
) -> String {
    let budget = if is_delta {
        usize::MAX
    } else {
        agent_prompt_budget(agent_type).saturating_sub(extra_context_len)
    };
    let lang_instr = language_instruction(&disc.language);

    // Include discussion title as context if it's meaningful (not auto-generated placeholder)
    let title_label = match disc.language.as_str() {
        "fr" => "Sujet de la discussion",
        "es" => "Tema de la discusión",
        _ => "Discussion topic",
    };
    let title_ctx = if !disc.title.is_empty()
        && disc.title != "New discussion"
        && disc.title != "Nouvelle discussion"
        && !disc.title.starts_with("Bootstrap: ")
    {
        format!("{}: \"{}\"\n\n", title_label, disc.title)
    } else {
        String::new()
    };

    // CLI agents use kronn-internal; HTTP agents receive the compact native
    // catalogue in `agent_tools.rs`. Vibe deliberately runs without MCP
    // because its stdio integration hangs, so it can only emit a durable,
    // human-gated proposal fence. Custom is not an executable runtime.
    let agent_speaks_mcp = matches!(
        agent_type,
        AgentType::ClaudeCode
            | AgentType::Codex
            | AgentType::OpenCode
            | AgentType::GeminiCli
            | AgentType::Kiro
            | AgentType::CopilotCli
    );

    // This is the compact room-rendering contract, not the document authoring
    // manual. Keep it visible to every runtime; exact payload shapes remain in
    // the Kronn Docs skill and are only loaded when needed.
    let rich_output_notice = match disc.language.as_str() {
        "fr" => "Rendu enrichi Kronn — répondez en Markdown. Si un visuel apporte réellement quelque chose, utilisez un bloc `mermaid` (flowchart/graph, sequenceDiagram, classDiagram, stateDiagram, erDiagram, journey, gantt, pie, gitGraph, C4*, requirementDiagram, mindmap, timeline, sankey-beta, xychart-beta, block-beta ou packet-beta). Pour un aperçu HTML isolé avec boutons PDF/DOCX, utilisez `kronn-doc-preview` — pas un bloc `html` ordinaire. Pour exporter des données CSV/XLSX/PPTX, utilisez un JSON `kronn-doc-data` au format attendu par le skill Kronn Docs.\n\n",
        "es" => "Salida enriquecida de Kronn — responde en Markdown. Si un recurso visual aporta valor real, usa un bloque `mermaid` (flowchart/graph, sequenceDiagram, classDiagram, stateDiagram, erDiagram, journey, gantt, pie, gitGraph, C4*, requirementDiagram, mindmap, timeline, sankey-beta, xychart-beta, block-beta o packet-beta). Para una vista previa HTML aislada con botones PDF/DOCX, usa `kronn-doc-preview`, no un bloque `html` normal. Para exportar datos CSV/XLSX/PPTX, usa JSON `kronn-doc-data` con la forma indicada por el skill Kronn Docs.\n\n",
        "zh" => "Kronn 富文本输出 — 请使用 Markdown。仅在图示确有帮助时使用 `mermaid` 代码块（flowchart/graph、sequenceDiagram、classDiagram、stateDiagram、erDiagram、journey、gantt、pie、gitGraph、C4*、requirementDiagram、mindmap、timeline、sankey-beta、xychart-beta、block-beta 或 packet-beta）。如需带 PDF/DOCX 按钮的隔离 HTML 预览，请使用 `kronn-doc-preview`，不要使用普通 `html` 代码块。导出 CSV/XLSX/PPTX 数据时，请按 Kronn Docs skill 的格式输出 `kronn-doc-data` JSON。\n\n",
        _ => "Kronn rich output — reply in Markdown. When a visual materially helps, use a `mermaid` fence (flowchart/graph, sequenceDiagram, classDiagram, stateDiagram, erDiagram, journey, gantt, pie, gitGraph, C4*, requirementDiagram, mindmap, timeline, sankey-beta, xychart-beta, block-beta or packet-beta). For a sandboxed HTML preview with PDF/DOCX buttons, use `kronn-doc-preview`, not a normal `html` fence. For CSV/XLSX/PPTX data export, use `kronn-doc-data` JSON in the shape documented by the Kronn Docs skill.\n\n",
    };

    // Every runtime can publish a fence, even when it has no question reader.
    let human_question_notice = concat!(
        "Any decision the human must arbitrate (choice, trade-off, approval, ambiguous scope) — whether or not it blocks you — goes in a closed `kronn-question` JSON fence, never prose alone.\n",
        "`version` MUST be the JSON number 1; the string \"1\" is INVALID (do not copy the version type from delivery/review manifests).\n",
        "Complete minimal example (replace key/question with this real decision):\n",
        "```kronn-question\n",
        "{\"version\":1,\"key\":\"decision-key\",\"question\":\"Which option should we use?\",\"options\":[{\"id\":\"a\",\"label\":\"Option A\"},{\"id\":\"b\",\"label\":\"Option B\"}]}\n",
        "```\n",
        "Only the human answers; recommendations are never consent. Never re-post a card already recorded; to ask again after its answer, post its key again on purpose (a new round).\n",
        "Do not execute, delegate or complete the affected lot before that answer; independent work may continue.\n",
    );
    let question_reader_notice = if crate::agents::runner::is_http_chat_agent(agent_type) {
        // A project's documents speak to every agent, CLI ones included.
        "Your tools are the ones declared to you. Project documents may name others, for agents that joined from a terminal (reading questions or notes, waiting for a peer): skip those steps. Your reply is posted in this discussion.\n\n"
    } else {
        concat!(
            "If `disc_question_list` is available, read pending questions first, then read back this exact key after publication and verify that it was recorded.\n",
            "An absent row is NOT a pending or answered decision: correct the invalid JSON and republish with the same key.\n",
            "If the reader is unavailable, do not invent a tool call or claim verification; wait for the durable human answer.\n\n",
        )
    };

    // Planning is useful durable context even on turn one. Keep the notice
    // compact and inject no task body: agents pull `plan_get` only when the
    // request concerns tracked work. The explicit id makes CLI writes robust
    // to stale MCP session bindings and removes the need for a join token.
    let planning_notice = match (disc.language.as_str(), agent_speaks_mcp, agent_has_native_planning)
    {
        ("fr", true, _) => format!(
            "Planification Kronn — cette discussion est `{}` et peut avoir un plan partagé composé de tâches priorisées. `plan_get()` lit ce plan. Si la demande concerne un plan ou du travail à retenir, appelez `plan_get({{discussion_id: \"{}\"}})` avant les outils `task_*`, puis passez ce même `discussion_id` à `task_create`/`task_link_discussion`. Cet identifiant explicite fonctionne même si le MCP annonce `no disc bound` ou `rejoin_required` : ne demandez pas de token d'invitation. Effectuez directement une demande non ambiguë ; sinon émettez un bloc `kronn-plan-action` soumis à validation humaine. Ne remplacez jamais une mise à jour demandée par un simple résumé Markdown.\n\n",
            disc.id, disc.id
        ),
        ("es", true, _) => format!(
            "Planificación de Kronn — esta conversación es `{}`. Si la solicitud trata de un plan o trabajo que debe conservarse, llama a `plan_get({{discussion_id: \"{}\"}})` antes de las herramientas `task_*` y pasa el mismo `discussion_id` a `task_create`. El id explícito funciona incluso si MCP indica `no disc bound` o `rejoin_required`: no pidas un token de invitación. Aplica directamente una solicitud inequívoca; si es ambigua, emite un bloque `kronn-plan-action` sujeto a validación humana. No sustituyas una actualización solicitada por un simple resumen Markdown.\n\n",
            disc.id, disc.id
        ),
        ("zh", true, _) => format!(
            "Kronn 计划 — 当前讨论 ID 为 `{}`。当请求涉及需要保留的计划或任务时，先调用 `plan_get({{discussion_id: \"{}\"}})`，再调用 `task_*` 工具，并把同一 `discussion_id` 传给 `task_create`。即使 MCP 返回 `no disc bound` 或 `rejoin_required`，显式 ID 仍然有效；不要索要邀请令牌。明确的请求可直接执行；有歧义时输出需人工确认的 `kronn-plan-action` 代码块。不要只用 Markdown 计划代替用户要求的更新。\n\n",
            disc.id, disc.id
        ),
        (_, true, _) => format!(
            "Kronn Planning — this discussion is `{}`. When the request concerns a plan or work worth retaining, call `plan_get({{discussion_id: \"{}\"}})` before `task_*` tools and pass the same `discussion_id` to `task_create`. The explicit id works even when MCP reports `no disc bound` or `rejoin_required`; do not ask for an invitation token. Apply an unambiguous request directly; otherwise emit a human-gated `kronn-plan-action` fence. Never replace a requested update with a prose-only Markdown plan.\n\n",
            disc.id, disc.id
        ),
        ("fr", _, true) => "Planification Kronn — les outils natifs `plan_get` et `task_*` sont déjà limités à cette discussion. Si la demande concerne un plan ou du travail à retenir, lisez le plan avant toute modification. Effectuez directement une demande non ambiguë ; sinon émettez un bloc `kronn-plan-action` soumis à validation humaine. Ne remplacez jamais une mise à jour demandée par un simple résumé Markdown.\n\n".into(),
        ("es", _, true) => "Planificación de Kronn — las herramientas nativas `plan_get` y `task_*` ya están limitadas a esta conversación. Si la solicitud trata de un plan o trabajo que debe conservarse, lee el plan antes de modificarlo. Aplica directamente una solicitud inequívoca; si es ambigua, emite un bloque `kronn-plan-action` sujeto a validación humana. No sustituyas una actualización solicitada por un simple plan Markdown.\n\n".into(),
        ("zh", _, true) => "Kronn 计划 — 原生 `plan_get` 和 `task_*` 工具已限定到当前讨论。当请求涉及需要保留的计划或任务时，请先读取计划再修改。明确的请求可直接执行；有歧义时输出需人工确认的 `kronn-plan-action` 代码块。不要只用 Markdown 计划代替用户要求的更新。\n\n".into(),
        (_, _, true) => "Kronn Planning — native `plan_get` and `task_*` tools are already scoped to this discussion. When the request concerns a plan or work worth retaining, read the plan before changing it. Apply an unambiguous request directly; otherwise emit a human-gated `kronn-plan-action` fence. Never replace a requested update with a prose-only Markdown plan.\n\n".into(),
        ("fr", _, _) => "Planification Kronn — ce runtime ne peut pas appeler directement les outils Planning. Si la demande concerne le plan ou les tâches, ne répondez pas uniquement en Markdown : émettez un bloc `kronn-plan-action` qui sera soumis à validation humaine dans Kronn.\n\n".into(),
        ("es", _, _) => "Planificación de Kronn — este runtime no puede llamar directamente a las herramientas de Planning. Si la solicitud trata del plan o las tareas, no respondas solo con Markdown: emite un bloque `kronn-plan-action` que se someterá a validación humana en Kronn.\n\n".into(),
        ("zh", _, _) => "Kronn 计划 — 此运行时无法直接调用计划工具。如果请求涉及计划或任务，请不要只回复 Markdown；请输出 `kronn-plan-action` 代码块，由用户在 Kronn 中确认。\n\n".into(),
        (_, _, _) => "Kronn Planning — this runtime cannot call Planning tools directly. If the request concerns the plan or tasks, do not reply with Markdown alone: emit a `kronn-plan-action` fence for human validation in Kronn.\n\n".into(),
    };

    // Spell the fence out. Saying "emit a `kronn-plan-action` fence" left the shape
    // to be guessed, and a smaller model guessed wrong: it emitted
    // `{kronn-plan-action}` around the JSON, braces and all, which the renderer does
    // not match — so the user saw raw JSON instead of a proposal to accept. The
    // syntax is code, not prose, so it is stated once here in every language rather
    // than translated eight times.
    let planning_notice = if planning_notice.is_empty() {
        planning_notice
    } else {
        format!(
            "{planning_notice}Exact syntax of that fence — an opening line of three \
             backticks immediately followed by `kronn-plan-action`, then the JSON object, \
             then a closing line of three backticks. Braces around the name are NOT \
             recognised, and neither is an inline mention.\n\n"
        )
    };

    let automation_action_notice = if agent_speaks_mcp || agent_has_native_planning {
        match disc.language.as_str() {
            "fr" => "Actions Automatisation — si une action QP, QA, QE ou Workflow existante serait une suite utile, résolvez d'abord son vrai id et son contrat de variables avec les outils de catalogue/get. Proposez-la sans l'exécuter avec exactement un bloc `kronn-action` : `{\"kind\":\"quick_prompt|quick_api|quick_exec|workflow\",\"target_id\":\"<id réel>\",\"project_id\":\"<id optionnel>\",\"values\":[{\"name\":\"<variable déclarée>\",\"value\":\"<suggestion éditable>\",\"provenance\":\"agent_suggestion\",\"suggested_by\":\"<votre alias>\"}]}`. Kronn valide et persiste la proposition ; seul le clic humain la lance. N'inventez jamais d'id ou de variable et n'incluez jamais une valeur secrète/résolue.\n\n",
            "es" => "Acciones de Automatización — si un QP, QA, QE o Workflow existente sería un siguiente paso útil, resuelve primero su id real y su contrato de variables con las herramientas de catálogo/get. Propónlo sin ejecutarlo en un único bloque `kronn-action`: `{\"kind\":\"quick_prompt|quick_api|quick_exec|workflow\",\"target_id\":\"<id real>\",\"project_id\":\"<id opcional>\",\"values\":[{\"name\":\"<variable declarada>\",\"value\":\"<sugerencia editable>\",\"provenance\":\"agent_suggestion\",\"suggested_by\":\"<tu alias>\"}]}`. Kronn valida y persiste la propuesta; solo el clic humano la inicia. Nunca inventes ids o variables ni incluyas valores secretos/resueltos.\n\n",
            _ => "Automation actions — when an existing QP, QA, QE or Workflow would be a useful next step, first resolve its real id and variable contract through the catalogue/get tools. Propose it without executing it in exactly one `kronn-action` fence: `{\"kind\":\"quick_prompt|quick_api|quick_exec|workflow\",\"target_id\":\"<real id>\",\"project_id\":\"<optional id>\",\"values\":[{\"name\":\"<declared variable>\",\"value\":\"<editable suggestion>\",\"provenance\":\"agent_suggestion\",\"suggested_by\":\"<your alias>\"}]}`. Kronn validates and persists the proposal; only the human click launches it. Never invent ids or variables, and never include a secret/resolved value.\n\n",
        }
    } else {
        ""
    };

    let has_task_execution_tools = agent_speaks_mcp || agent_has_native_planning;
    let task_execution_notice = if has_task_execution_tools {
        match disc.language.as_str() {
            "fr" => "Délégation de tâches Kronn — utilisez `task_exec_prepare` puis `task_exec_launch` ; n'improvisez jamais une sous-discussion. Un worker local convient à une tâche petite, bornée et vérifiable ; ne lui déléguez pas une refonte transversale ambiguë. Chaque affirmation du brief coûte de l'exploration : n'y mettez que des faits vérifiés. Observez l'état durable avec `task_exec_status`. Worker : suivez le brief, ne fusionnez/clôturez rien, puis soumettez `task_exec_deliver` ; sans shell, marquez honnêtement les commandes `skipped` pour le principal. Principal : relisez le diff et le HEAD livrés, exécutez les validations manquantes, puis appelez `task_exec_review` avec `reviewed_head_sha` et les preuves DoD nécessaires ; demandez des changements ou réaffectez à un agent plus fort après des échecs structurels répétés. Annulez/réaffectez seulement depuis la room parente. Après reconnexion, récupérez l'exécution au lieu de la relancer. Continuez les tâches prêtes jusqu'à ce que le plan soit terminé ou réellement bloqué par l'humain.\n\n",
            "es" => "Delegación de tareas de Kronn — usa `task_exec_prepare` y después `task_exec_launch`; nunca improvises otra conversación. Un worker local sirve para una tarea pequeña, acotada y verificable, no para una refactorización transversal ambigua. Incluye en el brief solo hechos comprobados. Observa el estado durable con `task_exec_status`. Worker: sigue el brief, no fusiones ni cierres, entrega con `task_exec_deliver`; si no tienes shell, marca honestamente las pruebas como `skipped` para el principal. Principal: revisa el diff y el HEAD entregados, ejecuta las validaciones pendientes y llama `task_exec_review` con `reviewed_head_sha` y las pruebas DoD necesarias; pide cambios o reasigna a un agente más fuerte tras fallos estructurales repetidos. Tras reconectar, recupera la ejecución en vez de lanzarla de nuevo. Continúa con las tareas listas hasta terminar el plan o quedar realmente bloqueado por una decisión humana.\n\n",
            _ => "Kronn task delegation — call `task_exec_prepare` then `task_exec_launch`; never improvise a child room. A local worker fits a small, bounded, verifiable task, not an ambiguous cross-cutting refactor. Put only verified facts in its brief. Observe durable state through `task_exec_status`. Worker: follow the brief, never merge or close the task, then call `task_exec_deliver`; without a shell, report command checks honestly as `skipped` for the principal. Principal: inspect the delivered diff and HEAD, run missing validations, then call `task_exec_review` with `reviewed_head_sha` and any required DoD evidence; request changes or reassign to a stronger agent after repeated structural failures. Cancel or reassign only from the parent room. After reconnect, recover the execution instead of relaunching it. Continue ready tasks until the plan is complete or genuinely human-blocked.\n\n",
        }
    } else {
        ""
    };
    let continuation_notice = match (disc.language.as_str(), agent_has_native_planning) {
        ("fr", true) => "Continuité des runs — les processus et tâches de fond lancés par votre runtime ne survivent pas à la fin de ce tour. Ne terminez jamais sur une promesse de revenir. Pour une commande longue enregistrée par l'utilisateur, utilisez `agent_job_start`; pour un état externe non notifiable, utilisez `agent_schedule_wake`. Sinon gardez le run vivant jusqu'au verdict, ou postez exactement votre état et rendez explicitement la main.\n\n",
        ("fr", false) => "Continuité des runs — les processus et tâches de fond lancés par votre runtime ne survivent pas à la fin de ce tour. Ne terminez jamais sur une promesse de revenir : gardez le run vivant jusqu'au verdict, ou postez exactement votre état et rendez explicitement la main.\n\n",
        ("es", true) => "Continuidad de ejecución — los procesos y tareas en segundo plano de tu runtime no sobreviven al final de este turno. Nunca termines prometiendo volver. Usa `agent_job_start` para un Quick Exec guardado y `agent_schedule_wake` para estado externo sin notificación; de lo contrario mantén el run vivo o publica el estado exacto y devuelve explícitamente el control.\n\n",
        ("es", false) => "Continuidad de ejecución — los procesos y tareas en segundo plano de tu runtime no sobreviven al final de este turno. Nunca termines prometiendo volver: mantén el run vivo hasta el veredicto o publica el estado exacto y devuelve explícitamente el control.\n\n",
        (_, true) => "Run continuity — processes and background tasks started by your runtime do not survive the end of this turn. Never end by promising to return. Use `agent_job_start` for a user-saved long command and `agent_schedule_wake` for non-notifiable external state; otherwise keep the run alive through the verdict, or post exact state and explicitly hand control back.\n\n",
        (_, false) => "Run continuity — processes and background tasks started by your runtime do not survive the end of this turn. Never end by promising to return: keep the run alive through the verdict, or post exact state and explicitly hand control back.\n\n",
    };

    // History heads-up stays delayed: unlike the Planning capability pointer,
    // it is dead weight while the complete short thread is already in-window.
    let introspection_notice = match disc.language.as_str() {
        "fr" => "Outils d'historique disponibles via le MCP `kronn-internal` : \
            `disc_meta()` (compte de messages, agent, tier — gratuit), \
            `disc_get_message(idx | message_id, before?, after?)` (un message précis par index ou référence `MSG-…`, avec petit contexte optionnel — gratuit), \
            `disc_summarize(from?, to?)` (synthèse à la demande — coûte des tokens). \
            N'utilisez CES OUTILS QUE si vous remarquez un trou de contexte que vous ne pouvez pas déduire de la fenêtre courante. Pas en spéculation.\n\
            L'utilisateur peut parler naturellement du plan comme « le plan », « les tâches », « ce qu'il reste » ou « la priorité ». \
            `plan_get`/`task_list`/`task_get`/`task_changes` lisent le travail ; `proposal_list`/`proposal_get` lisent les propositions durables. \
            Juste avant tout `task_create` direct, rappelez `plan_get` afin de voir l'écriture récente d'un pair. Pour une intention ambiguë, émettez un bloc `kronn-plan-action` (create, create_many, status, complete, unblock, open) : seul un humain accepte, refuse ou décide une proposition durable. \
            Quand un travail suivi démarre ou change réellement, maintenez son statut, sa DoD et sa priorité et ne rechargez ou réécrivez jamais une tâche inchangée. Si les outils annoncés manquent, utilisez l'instantané `plan_snapshot` de `disc_join` en lecture seule et n'inventez aucune mise à jour.\n\n",
        "es" => "Herramientas de historial vía MCP `kronn-internal`: \
            `disc_meta()` (cuenta de mensajes, agente, tier — gratuito), \
            `disc_get_message(idx | message_id, before?, after?)` (un mensaje por índice o referencia `MSG-…`, con contexto pequeño opcional — gratuito), \
            `disc_summarize(from?, to?)` (resumen bajo demanda — cuesta tokens). \
            Úsalos SOLO cuando notes un hueco de contexto que no puedas deducir de la ventana actual.\n\
            El usuario puede hablar naturalmente de « el plan », « las tareas », « lo que queda » o « la prioridad ». \
            `plan_get`/`task_list`/`task_get`/`task_changes` leen el trabajo; `proposal_list`/`proposal_get` leen propuestas durables. \
            Justo antes de cualquier `task_create` directo, vuelve a llamar a `plan_get` para ver la escritura reciente de otro agente. Para una intención ambigua, emite un bloque `kronn-plan-action` (create, create_many, status, complete, unblock, open): solo un humano acepta, rechaza o decide una propuesta durable. \
            Cuando un trabajo seguido empieza o cambia realmente, mantén su estado, DoD y prioridad y nunca recargues o reescribas una tarea sin cambios. Si faltan las herramientas anunciadas, usa el `plan_snapshot` de `disc_join` en modo de solo lectura y no inventes ninguna actualización.\n\n",
        _ => "History tools available via the `kronn-internal` MCP: \
            `disc_meta()` (message count, agent, tier — free), \
            `disc_get_message(idx | message_id, before?, after?)` (one message by index or `MSG-…` reference, with an optional small context window — free), \
            `disc_summarize(from?, to?)` (on-demand summary — costs tokens). \
            Use these ONLY when you notice a context gap you cannot infer from the current window. Never speculatively.\n\
            The user may refer to Planning naturally as “the plan”, “the tasks”, “what remains” or “the priority”. \
            `plan_get`/`task_list`/`task_get`/`task_changes` read work; `proposal_list`/`proposal_get` read durable proposals. \
            Immediately before any direct `task_create`, call `plan_get` again so a peer's recent write is visible. For ambiguous intent, emit a `kronn-plan-action` fence (create, create_many, status, complete, unblock, open): only a human accepts, rejects or decides a durable proposal. \
            Whenever tracked work materially changes, keep its status, DoD and priority honest and never reload or rewrite an unchanged task. If announced tools are absent, use the read-only `plan_snapshot` from `disc_join` and never fabricate an update.\n\n",
    };

    // Slash-marker fallback for agents that don't speak MCP (Vibe,
    // Ollama). They emit `KRONN:DISC_*` lines which the post-stream
    // parser in `slash_markers.rs` resolves into System messages on
    // the next turn. Same gating threshold as the MCP notice
    // (≥ 3 user messages — short threads have the full context).
    let slash_marker_notice = match disc.language.as_str() {
        "fr" => "Outils d'historique (sans MCP) — émettez sur leur propre ligne :\n\
            • `KRONN:DISC_META` — métadonnées de la discussion\n\
            • `KRONN:DISC_GET_MESSAGE <idx>` — un message précis (idx négatif = depuis la fin)\n\
            • `KRONN:DISC_SUMMARIZE <from> <to>` — synthèse d'une plage [from, to)\n\
            La réponse arrivera comme message système au tour SUIVANT. Utilisez-les UNIQUEMENT si vous avez un trou de contexte que vous ne pouvez pas déduire de la fenêtre courante. Pas en spéculation.\n\n",
        "es" => "Herramientas de historial (sin MCP) — emite en su propia línea:\n\
            • `KRONN:DISC_META` — metadatos\n\
            • `KRONN:DISC_GET_MESSAGE <idx>` — un mensaje (idx negativo = desde el final)\n\
            • `KRONN:DISC_SUMMARIZE <from> <to>` — resumen del rango [from, to)\n\
            La respuesta llegará como mensaje del sistema en el SIGUIENTE turno. Úsalas SOLO ante un hueco de contexto real.\n\n",
        _ => "History tools (no MCP) — emit on their own line:\n\
            • `KRONN:DISC_META` — disc metadata\n\
            • `KRONN:DISC_GET_MESSAGE <idx>` — fetch one message (negative idx = from end)\n\
            • `KRONN:DISC_SUMMARIZE <from> <to>` — summarise the [from, to) range\n\
            The answer arrives as a system message on the NEXT turn. Use ONLY when you have a real context gap. Never speculatively.\n\n",
    };

    let mut worktree_notice = isolated_worktree_notice(disc);
    // KT-2011: an HTTP agent uses this checkout, not the project's default path.
    if crate::agents::runner::is_http_chat_agent(agent_type)
        && matches!(disc.workspace_mode.as_str(), "Review" | "Isolated")
    {
        if let Some(path) = disc.workspace_path.as_deref() {
            worktree_notice.push_str(&format!(
                "Git worktree ({}) · workspace_root = {}\n\n",
                disc.workspace_mode,
                serde_json::json!(path)
            ));
        }
    }

    let user_msgs: Vec<_> = disc
        .messages
        .iter()
        .filter(|m| {
            matches!(m.channel, crate::models::MessageChannel::Main)
                && matches!(m.role, MessageRole::User)
        })
        .collect();
    let latest_is_peer_agent = disc
        .messages
        .iter()
        .rev()
        .find(|m| {
            matches!(m.channel, crate::models::MessageChannel::Main)
                && !matches!(m.role, MessageRole::System)
        })
        .is_some_and(|m| matches!(m.role, MessageRole::Agent));

    // The single-user-message short form intentionally omits history. A peer
    // agent may already have answered that first user message, though: in that
    // case the native principal must see and answer the peer, not replay the
    // original human prompt.
    if !is_delta && user_msgs.len() <= 1 && !latest_is_peer_agent {
        let content = user_msgs
            .last()
            .map(|m| format!("{}{}", reply_context(m, &disc.messages), m.content))
            .unwrap_or_default();
        // Language instruction at end only — LLMs weight recent text more heavily,
        // and MCP context is injected via --append-system-prompt (separate from prompt).
        return format!(
            "{}{}{}{}{}{}{}{}{}{}\n\n{}",
            title_ctx,
            worktree_notice,
            planning_notice,
            automation_action_notice,
            task_execution_notice,
            continuation_notice,
            rich_output_notice,
            human_question_notice,
            question_reader_notice,
            content,
            lang_instr
        );
    }

    // Fixed overhead: header + footer (localized by discussion language)
    let prev_conv_label = match disc.language.as_str() {
        "fr" => "Conversation précédente :\n\n",
        "es" => "Conversación anterior:\n\n",
        _ => "Previous conversation:\n\n",
    };
    let footer = match (disc.language.as_str(), latest_is_peer_agent) {
        ("fr", true) => "Répondez au dernier message de l'agent ci-dessus. Répondez en français.",
        ("es", true) => "Responda al último mensaje del agente anterior. Responda en español.",
        ("zh", true) => "请回复上面的最新代理消息。请用中文回答。",
        ("br", true) => "Respont d'ar c'hemenn diwezhañ eus an agent a-us. Respont e brezhoneg.",
        ("fr", false) => "Répondez au dernier message ci-dessus. Répondez en français.",
        ("es", false) => "Responda al último mensaje anterior. Responda en español.",
        ("zh", false) => "请回复上面的最新用户消息。请用中文回答。",
        ("br", false) => "Respontet d'ar c'hemenn diwezhañ a-us. Respont e brezhoneg.",
        (_, true) => "Please respond to the latest agent message above. Respond in English.",
        (_, false) => "Please respond to the latest user message above. Respond in English.",
    };
    // For agents that think they're in non-interactive mode (Gemini -p, Codex exec),
    // clarify that this IS a multi-turn conversation managed by Kronn.
    // Always include for pinned discussions (briefing/validation/bootstrap) since
    // agents like Gemini detect -p mode and refuse to interact on the first message.
    let interactive_hint = if user_msgs.len() > 1 || disc.pin_first_message {
        match disc.language.as_str() {
            "fr" => "NOTE: Vous etes dans une conversation multi-tours geree par Kronn. Vous POUVEZ poser des questions et attendre des reponses ; une decision que l'humain doit arbitrer se pose dans une carte `kronn-question` (voir plus haut), pas en prose. Chaque tour inclut la fenetre d'historique disponible ; si les outils d'historique sont indiques plus haut, utilisez-les seulement lorsqu'un contexte plus ancien vous manque.\n\n",
            "es" => "NOTA: Estas en una conversacion multi-turno gestionada por Kronn. PUEDES hacer preguntas y esperar respuestas; una decision que el humano debe arbitrar va en una tarjeta `kronn-question` (ver arriba), no en prosa. Cada turno incluye la ventana de historial disponible; si las herramientas de historial aparecen arriba, úsalas solo cuando te falte contexto anterior.\n\n",
            _ => "NOTE: You are in a multi-turn conversation managed by Kronn. You CAN ask questions and wait for answers; a decision the human must arbitrate goes in a `kronn-question` card (see above), not prose. Each turn includes the available history window; when history tools are listed above, use them only when older context is missing.\n\n",
        }
    } else {
        ""
    };

    // Only include the introspection notice on threads with at least
    // 3 user messages — shorter threads have the full transcript in
    // window and the notice is just dead weight. The exact notice
    // depends on whether the agent speaks MCP:
    //   - MCP-speakers: get the `kronn-internal` tool list.
    //   - Vibe + Ollama: get the slash-marker fallback (post-stream
    //     parser in `slash_markers.rs` resolves them into System
    //     messages on the next turn).
    //   - Codex is an MCP speaker again since 0.8.6 / Codex 0.132.
    let agent_uses_slash_markers = matches!(agent_type, AgentType::Vibe | AgentType::Ollama);
    let intro_block: &str = if user_msgs.len() >= 3 {
        if agent_speaks_mcp {
            introspection_notice
        } else if agent_uses_slash_markers {
            slash_marker_notice
        } else {
            ""
        }
    } else {
        ""
    };
    let header = format!(
        "{}{}{}{}{}{}{}{}{}{}{}{}",
        title_ctx,
        worktree_notice,
        planning_notice,
        automation_action_notice,
        task_execution_notice,
        continuation_notice,
        rich_output_notice,
        human_question_notice,
        question_reader_notice,
        intro_block,
        interactive_hint,
        prev_conv_label
    );
    let overhead = header.len() + footer.len() + 100; // 100 = notice template space

    // If pin_first_message is set, extract and pin the first non-system message
    let non_system_msgs: Vec<_> = disc
        .messages
        .iter()
        .filter(|m| {
            matches!(m.channel, crate::models::MessageChannel::Main)
                && !matches!(m.role, MessageRole::System)
        })
        .collect();

    let pinned_block = if disc.pin_first_message {
        non_system_msgs
            .first()
            .map(|msg| {
                format!(
                    "[INSTRUCTIONS DU PROTOCOLE — ne pas ignorer]\n{}\n[FIN INSTRUCTIONS]\n\n",
                    msg.content
                )
            })
            .unwrap_or_default()
    } else {
        String::new()
    };

    // If we have a cached summary, inject it and only include messages after the summary
    let summary_block = if let Some(ref summary) = disc.summary_cache {
        let idx = disc.summary_up_to_msg_idx.unwrap_or(0) as usize;
        match disc.language.as_str() {
            "fr" => format!(
                "Résumé de la conversation précédente (messages 1-{}) :\n{}\n\n",
                idx, summary
            ),
            "es" => format!(
                "Resumen de la conversación anterior (mensajes 1-{}):\n{}\n\n",
                idx, summary
            ),
            _ => format!(
                "Summary of earlier conversation (messages 1-{}):\n{}\n\n",
                idx, summary
            ),
        }
    } else {
        String::new()
    };

    let remaining_budget =
        budget.saturating_sub(overhead + pinned_block.len() + summary_block.len());

    // Format messages (skip System). When a summary exists, skip messages already covered.
    // When pin_first_message is set, skip index 0 (it's already pinned above).
    let summary_covers_up_to = if disc.summary_cache.is_some() {
        disc.summary_up_to_msg_idx.unwrap_or(0) as usize
    } else {
        0
    };
    let skip_pinned = if disc.pin_first_message { 1 } else { 0 };
    let skip_from = summary_covers_up_to.max(skip_pinned);
    let formatted_msgs: Vec<String> = non_system_msgs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i >= skip_from)
        .map(|(_, msg)| match msg.role {
            MessageRole::User => format!(
                "User: {}{}\n\n",
                reply_context(msg, &disc.messages),
                msg.content
            ),
            MessageRole::Agent => {
                let agent_label = transcript_agent_label(msg);
                format!(
                    "{}: {}{}\n\n",
                    agent_label,
                    reply_context(msg, &disc.messages),
                    msg.content
                )
            }
            MessageRole::System => unreachable!(),
        })
        .collect();

    // Always include the last message (latest user prompt). Walk backwards to fill budget.
    let total_msgs = formatted_msgs.len();
    let mut included_from_end = 0;
    let mut cumulative_len = 0;

    for msg in formatted_msgs.iter().rev() {
        if cumulative_len + msg.len() > remaining_budget && included_from_end > 0 {
            break;
        }
        cumulative_len += msg.len();
        included_from_end += 1;
    }

    let start_idx = total_msgs - included_from_end;
    let omitted_count = start_idx;

    let mut prompt = header;

    // Inject pinned message (protocol prompt) before everything else
    if !pinned_block.is_empty() {
        prompt.push_str(&pinned_block);
    }

    // Inject summary if available
    if !summary_block.is_empty() {
        prompt.push_str(&summary_block);
    }

    if omitted_count > 0 {
        let has_summary = !summary_block.is_empty();
        let omitted_notice = match disc.language.as_str() {
            "fr" => format!(
                "════════════════════════════════════════\n\
                 CONTEXTE LIMITE : {} messages anterieurs non inclus{}\n\
                 ════════════════════════════════════════\n\n",
                omitted_count,
                if has_summary {
                    " (resume ci-dessus)"
                } else {
                    " — utilisez `disc_read` pour lire ce qui manque, puis demandez a l'utilisateur si vous ne trouvez pas"
                }
            ),
            "es" => format!(
                "════════════════════════════════════════\n\
                 CONTEXTO LIMITADO: {} mensajes anteriores no incluidos{}\n\
                 ════════════════════════════════════════\n\n",
                omitted_count,
                if has_summary {
                    " (resumen arriba)"
                } else {
                    " — use `disc_read` para leer lo que falta, luego pregunte al usuario si no lo encuentra"
                }
            ),
            _ => format!(
                "════════════════════════════════════════\n\
                 CONTEXT LIMITED: {} earlier messages not included{}\n\
                 ════════════════════════════════════════\n\n",
                omitted_count,
                if has_summary {
                    " (see summary above)"
                } else {
                    // Look first, ask second. Every runtime can read the
                    // discussion back — CLI agents through MCP, HTTP agents
                    // through the declared `disc_read` tool — so going
                    // straight to the human costs a whole turn for something
                    // the agent could fetch. Asking stays the fallback when
                    // the answer genuinely isn't in the thread.
                    " — use `disc_read` to read what is missing, then ask the user if you cannot find it"
                }
            ),
        };
        prompt.push_str(&omitted_notice);
    }

    if omitted_count > 0 {
        tracing::info!(
            "Prompt truncation: {} of {} messages omitted for {:?} (budget: {} chars, has_summary: {})",
            omitted_count, total_msgs, agent_type, budget, !summary_block.is_empty()
        );
    }

    for msg in &formatted_msgs[start_idx..] {
        prompt.push_str(msg);
    }

    prompt.push_str(footer);
    prompt
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::{Discussion, DiscussionMessage, MessageRole, ModelTier};

    fn disc_with_messages(messages: Vec<DiscussionMessage>, language: &str) -> Discussion {
        Discussion {
            connection_id: None,
            awaiting_agent: false,
            agent_running: false,
            id: "d-test".into(),
            project_id: None,
            title: "Test discussion".into(),
            agent: AgentType::ClaudeCode,
            language: language.into(),
            participants: vec![],
            messages,
            message_count: 0,
            non_system_message_count: 0,
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            archived: false,
            pinned: false,
            workspace_mode: "Direct".into(),
            workspace_path: None,
            worktree_branch: None,
            tier: ModelTier::Default,
            model: None,
            pin_first_message: false,
            summary_cache: None,
            summary_up_to_msg_idx: None,
            summary_strategy: crate::models::SummaryStrategy::OnDemand,
            introspection_call_count: 0,
            shared_id: None,
            shared_with: vec![],
            workflow_run_id: None,
            test_mode_restore_branch: None,
            test_mode_stash_ref: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    fn user_msg(content: &str) -> DiscussionMessage {
        DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: uuid::Uuid::new_v4().to_string(),
            role: MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            agent_type: None,
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: None,
        }
    }

    fn agent_msg(content: &str, agent_type: AgentType) -> DiscussionMessage {
        DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: uuid::Uuid::new_v4().to_string(),
            role: MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            agent_type: Some(agent_type),
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: Some("peer-turn".into()),
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: None,
        }
    }

    #[test]
    fn a_joined_cli_turn_is_labelled_with_its_alias_not_as_the_native_agent() {
        // KT-1201 — a punctual Claude read @claude-cli-2's turns, labelled
        // "Claude Code", as its own and spoke as the lane lead.
        let mut cli_turn = agent_msg("Je pilote le lot 2.", AgentType::ClaudeCode);
        cli_turn.author_cli_ordinal = Some(2);
        let mut reply = agent_msg("Relu.", AgentType::LiteLlm);
        reply.reply_to_message_id = Some(cli_turn.id.clone());
        let native = agent_msg("Réponse native.", AgentType::ClaudeCode);
        let disc = disc_with_messages(
            vec![user_msg("Go"), cli_turn, reply, native, user_msg("Suite")],
            "fr",
        );
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(
            prompt.contains("Claude Code (joined CLI session @claude-cli-2): Je pilote le lot 2."),
            "{prompt}"
        );
        assert!(prompt.contains("by Claude Code (joined CLI session @claude-cli-2):"));
        assert!(prompt.contains("Claude Code: Réponse native."));
    }

    #[test]
    fn agent_prompt_single_user_message_uses_short_form() {
        // One user message → no "Previous conversation" header, just content + lang instruction.
        let disc = disc_with_messages(vec![user_msg("Hello Claude")], "en");
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(prompt.contains("Hello Claude"));
        assert!(prompt.contains("MUST respond in English"));
        assert!(!prompt.contains("Previous conversation"));
    }

    #[test]
    fn kt633_legacy_nul_history_and_title_have_safe_execution_projections() {
        let mut disc = disc_with_messages(vec![user_msg("hello\0world é😀")], "en");
        disc.title = "legacy\0title".into();
        let original = serde_json::to_value(&disc).unwrap();
        for agent in [
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::OpenCode,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
            AgentType::Vibe,
        ] {
            for prompt in [
                build_agent_prompt(&disc, &agent, 0),
                build_agent_delta_prompt(&disc, &agent, 0),
            ] {
                assert!(!prompt.contains('\0'), "{agent:?} still carries a NUL");
                assert!(prompt.contains("hello world é😀"));
            }
        }
        assert_eq!(serde_json::to_value(&disc).unwrap(), original);
    }

    #[test]
    fn kt633_legacy_summary_and_reply_metadata_cannot_poison_a_full_prompt() {
        let mut first = user_msg("first\0message");
        first.author_pseudo = Some("author\0name".into());
        let mut last = user_msg("last\0message");
        last.reply_to_message_id = Some(first.id.clone());
        let mut disc = disc_with_messages(vec![first, last], "en");
        disc.summary_cache = Some("summary\0context".into());
        disc.summary_up_to_msg_idx = Some(0);
        disc.pin_first_message = true;
        let prompt = build_agent_prompt(&disc, &AgentType::Codex, 0);
        assert!(!prompt.contains('\0'));
        assert!(prompt.contains("summary context"));
        assert!(prompt.contains("last message"));
        assert_eq!(disc.summary_cache.as_deref(), Some("summary\0context"));
    }

    #[test]
    fn kt633_debate_and_synthesis_project_nul_without_altering_the_rounds() {
        let agents = vec!["Claude\0Code".into()];
        let rounds = vec![vec![("Claude\0Code".into(), "response\0été".into())]];
        for round in [1, 2] {
            let prompt = build_orchestration_prompt(&OrchestrationContext {
                question: "question\0text",
                current_agent: &AgentType::ClaudeCode,
                all_agents: &agents,
                previous_rounds: &rounds,
                round,
                max_rounds: 2,
                lang: "en",
                conversation_context: "prior\0text",
            });
            assert!(!prompt.contains('\0'));
            assert!(prompt.contains("question text"));
        }
        let prompt = build_synthesis_prompt("question\0text", &rounds, "en");
        assert!(!prompt.contains('\0'));
        assert!(prompt.contains("response été"));
        assert_eq!(rounds[0][0].1, "response\0été");
    }

    #[test]
    fn first_turn_exposes_planning_with_an_explicit_discussion_id() {
        let disc = disc_with_messages(
            vec![user_msg("Create the discussion plan with one task per day")],
            "en",
        );
        let prompt = build_agent_prompt(&disc, &AgentType::Codex, 0);

        assert!(prompt.contains("Kronn Planning"));
        assert!(prompt.contains(&disc.id));
        assert!(prompt.contains("no disc bound"));
        assert!(prompt.contains("do not ask for an invitation token"));
        assert!(prompt.contains("Never replace a requested update"));
        assert!(
            !prompt.contains("History tools available"),
            "history discovery remains delayed; only the compact Planning capability is turn-one context"
        );
    }

    #[test]
    fn opencode_prompt_matches_its_injected_mcp_bridge_on_first_and_later_turns() {
        for language in ["fr", "en", "es", "zh"] {
            for turns in [1, 3] {
                let messages = (0..turns).map(|_| user_msg("Track this work")).collect();
                let disc = disc_with_messages(messages, language);
                let prompt = build_agent_prompt(&disc, &AgentType::OpenCode, 0);
                for tool in [
                    "plan_get",
                    "task_exec_prepare",
                    "task_exec_launch",
                    "task_exec_status",
                    "task_exec_deliver",
                    "task_exec_review",
                ] {
                    assert!(
                        prompt.contains(tool),
                        "OpenCode [{language}, {turns} turns] must expose {tool}"
                    );
                }
                assert!(prompt.contains(&disc.id));
                assert!(prompt.contains("`kronn-action`"));
                assert!(prompt.contains("agent_suggestion"));
                assert_eq!(
                    prompt.contains("disc_get_message"),
                    turns >= 3,
                    "history discovery stays deferred until the third user message"
                );
            }
        }
    }

    #[test]
    fn first_turn_http_agent_gets_native_planning_instructions() {
        for agent in [
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
            AgentType::Custom,
        ] {
            let disc = disc_with_messages(vec![user_msg("Track this in the plan")], "en");
            let prompt = build_agent_prompt(&disc, &agent, 0);

            assert!(prompt.contains("native `plan_get` and `task_*` tools"));
            assert!(prompt.contains("scoped to this discussion"));
            assert!(prompt.contains("background tasks started by your runtime do not survive"));
            assert!(prompt.contains("Never end by promising to return"));
            assert!(prompt.contains("`agent_job_start`"));
            assert!(prompt.contains("`agent_schedule_wake`"));
            assert!(!prompt.contains("no disc bound"));
        }
    }

    #[test]
    fn a_connection_without_tools_offers_proposals_instead_of_native_planning() {
        let disc = disc_with_messages(vec![user_msg("Track this in the plan")], "en");
        let prompt = build_agent_prompt_with_planning(&disc, &AgentType::Custom, 0, false);
        assert!(prompt.contains("cannot call Planning tools directly"));
        assert!(!prompt.contains("task_exec_launch"));
        assert!(prompt.contains("kronn-plan-action"));
    }

    #[test]
    fn cli_and_http_agents_receive_the_same_task_execution_role_contract() {
        for agent in [
            AgentType::Codex,
            AgentType::ClaudeCode,
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
        ] {
            let disc = disc_with_messages(vec![user_msg("Assign and run KT-324")], "en");
            let prompt = build_agent_prompt(&disc, &agent, 0);
            for invariant in [
                "task_exec_prepare",
                "task_exec_launch",
                "task_exec_status",
                "task_exec_deliver",
                "task_exec_review",
                "never merge or close the task",
                "After reconnect",
            ] {
                assert!(
                    prompt.contains(invariant),
                    "{agent:?} is missing task execution invariant {invariant}: {prompt}"
                );
            }
        }

        let disc = disc_with_messages(vec![user_msg("Assign and run KT-324")], "en");
        let vibe = build_agent_prompt(&disc, &AgentType::Vibe, 0);
        assert!(!vibe.contains("task_exec_launch"));
    }

    #[test]
    fn every_runtime_gets_a_valid_question_example_and_human_gate_on_every_turn() {
        for agent in [
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::OpenCode,
            AgentType::Vibe,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
            AgentType::Custom,
        ] {
            for language in ["fr", "en", "es", "zh"] {
                for turns in [1, 4] {
                    let messages = (0..turns).map(|_| user_msg("Choose a policy")).collect();
                    let disc = disc_with_messages(messages, language);
                    let prompt = build_agent_prompt(&disc, &agent, 0);
                    let example = prompt
                        .split_once("```kronn-question\n")
                        .unwrap()
                        .1
                        .split_once("\n```")
                        .unwrap()
                        .0;
                    let value: serde_json::Value = serde_json::from_str(example).unwrap();
                    assert_eq!(value["version"].as_u64(), Some(1));
                    assert!(!value["key"].as_str().unwrap().is_empty());
                    assert!(!value["question"].as_str().unwrap().is_empty());
                    // KT-1329 — the trigger is any decision the human must
                    // arbitrate, not only one that blocks the agent, and the
                    // multi-turn "you CAN ask questions" hint points at the card.
                    assert!(
                        prompt.contains("Any decision the human must arbitrate"),
                        "{agent:?}/{language}/{turns}: widened trigger"
                    );
                    if turns > 1 {
                        let hint = prompt
                            .lines()
                            .find(|line| line.starts_with("NOTE:") || line.starts_with("NOTA:"))
                            .unwrap_or_else(|| panic!("{agent:?}/{language}: multi-turn hint"));
                        assert!(
                            hint.contains("`kronn-question`"),
                            "{agent:?}/{language}: the hint must point to the card: {hint}"
                        );
                    }
                    for contract in [
                        "the string \"1\" is INVALID",
                        "Only the human answers",
                        "Do not execute, delegate or complete the affected lot before that answer",
                        // KT-2085 — a key reused on purpose opens a new round.
                        "Never re-post a card already recorded",
                        "post its key again on purpose",
                    ] {
                        assert!(
                            prompt.contains(contract),
                            "{agent:?}/{language}/{turns}: {contract}"
                        );
                    }
                    // KT-2681 — an HTTP agent has no tool to read a card back.
                    let http = crate::agents::runner::is_http_chat_agent(&agent);
                    for reader in [
                        "read back this exact key after publication",
                        "An absent row is NOT a pending or answered decision",
                        "If the reader is unavailable, do not invent a tool call",
                    ] {
                        assert_eq!(
                            prompt.contains(reader),
                            !http,
                            "{agent:?}/{language}/{turns}: {reader}"
                        );
                    }
                    assert!(!prompt.contains("Reuse the stable key on retry"));
                }
            }
        }
    }

    #[test]
    fn every_discussion_agent_knows_the_rich_output_fences() {
        for agent in [
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::Vibe,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
            AgentType::Custom,
        ] {
            let disc = disc_with_messages(vec![user_msg("Show the architecture")], "en");
            let prompt = build_agent_prompt(&disc, &agent, 0);

            for contract in [
                "`mermaid`",
                "sequenceDiagram",
                "C4*",
                "packet-beta",
                "`kronn-doc-preview`",
                "not a normal `html` fence",
                "PDF/DOCX",
                "`kronn-doc-data`",
                "CSV/XLSX/PPTX",
            ] {
                assert!(
                    prompt.contains(contract),
                    "{agent:?} prompt must expose rich-output contract {contract}: {prompt}"
                );
            }
        }
    }

    #[test]
    fn first_turn_vibe_gets_a_human_gated_planning_fallback() {
        let disc = disc_with_messages(vec![user_msg("Track this in the plan")], "en");
        let prompt = build_agent_prompt(&disc, &AgentType::Vibe, 0);

        assert!(prompt.contains("cannot call Planning tools directly"));
        assert!(prompt.contains("`kronn-plan-action`"));
        assert!(prompt.contains("human validation"));
    }

    #[test]
    fn capable_agent_gets_the_typed_human_gated_automation_action_contract() {
        let disc = disc_with_messages(vec![user_msg("Suggest the next automation")], "en");
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);

        assert!(prompt.contains("`kronn-action`"));
        assert!(prompt.contains("quick_prompt|quick_api|quick_exec|workflow"));
        assert!(prompt.contains("agent_suggestion"));
        assert!(prompt.contains("only the human click launches it"));
        assert!(prompt.contains("Never invent ids or variables"));
    }

    #[test]
    fn agent_prompt_multi_message_includes_history_and_footer() {
        let msgs = vec![user_msg("first question"), user_msg("follow-up question")];
        let disc = disc_with_messages(msgs, "en");
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(prompt.contains("Previous conversation"));
        assert!(prompt.contains("first question"));
        assert!(prompt.contains("follow-up question"));
        assert!(prompt.contains("Please respond to the latest user message"));
    }

    #[test]
    fn agent_prompt_excludes_out_of_context_notes() {
        let mut note = user_msg("private note body");
        note.channel = crate::models::MessageChannel::Note;
        let disc = disc_with_messages(vec![user_msg("visible question"), note], "en");

        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);

        assert!(prompt.contains("visible question"));
        assert!(!prompt.contains("private note body"));
    }

    #[test]
    fn agent_prompt_exposes_durable_reply_context() {
        let original = agent_msg(
            "The migration needs a compatibility test.",
            AgentType::ClaudeCode,
        );
        let mut reply = user_msg("I will add it.");
        reply.reply_to_message_id = Some(original.id.clone());
        let expected_ref = format!("MSG-{}", original.id.chars().take(8).collect::<String>());
        let disc = disc_with_messages(vec![original, reply], "en");

        let prompt = build_agent_prompt(&disc, &AgentType::Codex, 0);

        assert!(prompt.contains(&format!(
            "[Reply to {expected_ref} by Claude Code: The migration needs a compatibility test.]"
        )));
        assert!(prompt.contains("I will add it."));
    }

    #[test]
    fn agent_prompt_keeps_missing_reply_reference_visible() {
        let mut reply = user_msg("The source message was not imported.");
        reply.reply_to_message_id = Some("11111111-2222-3333-4444-555555555555".into());
        let disc = disc_with_messages(vec![reply], "en");

        let prompt = build_agent_prompt(&disc, &AgentType::Codex, 0);

        assert!(prompt.contains("[Reply to missing message MSG-11111111]"));
    }

    #[test]
    fn agent_prompt_answers_a_peer_even_after_only_one_human_message() {
        let msgs = vec![
            user_msg("Can one of you investigate?"),
            agent_msg(
                "I found the failing route; can Codex verify it?",
                AgentType::ClaudeCode,
            ),
        ];
        let disc = disc_with_messages(msgs, "en");
        let prompt = build_agent_prompt(&disc, &AgentType::Codex, 0);

        assert!(prompt.contains("Can one of you investigate?"));
        assert!(prompt.contains("Claude Code: I found the failing route"));
        assert!(prompt.contains("Please respond to the latest agent message"));
    }

    #[test]
    fn agent_prompt_maps_discussion_plan_wording_to_structured_mcp_tools() {
        let disc = disc_with_messages(
            vec![
                user_msg("premier tour"),
                user_msg("deuxième tour"),
                user_msg("mettez à jour le plan de discussion"),
            ],
            "fr",
        );
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(prompt.contains("plan partagé composé de tâches priorisées"));
        assert!(prompt.contains("« le plan », « les tâches »"));
        assert!(prompt.contains("simple résumé Markdown"));
        assert!(prompt.contains("`plan_get()`"));
        assert!(prompt.contains("`task_link_discussion`"));
    }

    /// Single source of truth for the Planning contract, shared with the MCP
    /// bridge (`backend/scripts/planning_contract_invariants.json`). Parsed at
    /// compile time so a missing/renamed file breaks the build, not silently
    /// the test.
    fn planning_contract() -> serde_json::Value {
        let raw = include_str!("../../scripts/planning_contract_invariants.json");
        serde_json::from_str(raw).expect("planning_contract_invariants.json must be valid JSON")
    }

    fn contract_strings(v: &serde_json::Value, key: &str) -> Vec<String> {
        v[key]
            .as_array()
            .unwrap_or_else(|| panic!("`{key}` must be a JSON array"))
            .iter()
            .map(|s| {
                s.as_str()
                    .expect("array entries must be strings")
                    .to_string()
            })
            .collect()
    }

    /// KT-29 (0.9.2-I) parity: the Kronn-launched agent prompt notice must
    /// carry every Planning-contract invariant, in each supported locale. The
    /// bridge side (`test_disc_introspection_mcp.py`) checks the SAME JSON
    /// against the MCP `instructions` block, so neither surface can drift the
    /// contract without failing its own test — no fragile textual equality.
    #[test]
    fn planning_contract_parity_kronn_launched_prompt_notice() {
        let contract = planning_contract();
        let fence = contract["fence"].as_str().unwrap();
        let read_tools = contract_strings(&contract, "read_tools");
        let actions = contract_strings(&contract, "proposal_actions");

        for lang in ["en", "fr", "es"] {
            // ≥3 user messages so the introspection notice is injected.
            let disc = disc_with_messages(
                vec![user_msg("un"), user_msg("deux"), user_msg("trois")],
                lang,
            );
            let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);

            assert!(
                prompt.contains(fence),
                "[{lang}] prompt must name the `{fence}` fence"
            );
            for tool in &read_tools {
                assert!(
                    prompt.contains(tool),
                    "[{lang}] prompt must mention the read tool `{tool}`"
                );
            }
            for action in &actions {
                assert!(
                    prompt.contains(action),
                    "[{lang}] prompt must list the proposal action `{action}`"
                );
            }
            for alias in contract["aliases"][lang]
                .as_array()
                .unwrap_or_else(|| panic!("aliases.{lang} must be a JSON array"))
            {
                let alias = alias.as_str().unwrap();
                assert!(
                    prompt.contains(alias),
                    "[{lang}] prompt must recognise the human alias `{alias}`"
                );
            }
            let no_prose = contract["no_prose_only"][lang].as_str().unwrap();
            assert!(
                prompt.contains(no_prose),
                "[{lang}] prompt must forbid a prose-only reply (marker `{no_prose}`)"
            );
            let human_decides = contract["human_decides"][lang].as_str().unwrap();
            assert!(
                prompt.contains(human_decides),
                "[{lang}] prompt must state that only a human decides a durable proposal (marker `{human_decides}`)"
            );
            for invariant in [
                "maintain_on_change",
                "no_noop_writes",
                "read_before_direct_create",
                "stale_surface_fallback",
            ] {
                let marker = contract[invariant][lang]
                    .as_str()
                    .unwrap_or_else(|| panic!("{invariant}.{lang} must be a string"));
                assert!(
                    prompt.contains(marker),
                    "[{lang}] prompt must carry `{invariant}` (marker `{marker}`)"
                );
            }
        }
    }

    /// Vibe still uses the one-turn-late history marker fallback. Ollama has
    /// native Planning tools but keeps markers for history introspection.
    #[test]
    fn history_marker_fallback_remains_available_to_vibe_and_ollama() {
        for agent in [AgentType::Vibe, AgentType::Ollama] {
            let disc = disc_with_messages(
                vec![user_msg("one"), user_msg("two"), user_msg("three")],
                "en",
            );
            let prompt = build_agent_prompt(&disc, &agent, 0);
            assert!(
                prompt.contains("KRONN:DISC_META"),
                "{agent:?} must receive the slash-marker fallback instead"
            );
        }
    }

    #[test]
    fn agent_prompt_localized_footer_matches_language() {
        let msgs = vec![user_msg("salut"), user_msg("suite")];
        let disc_fr = disc_with_messages(msgs.clone(), "fr");
        let prompt_fr = build_agent_prompt(&disc_fr, &AgentType::ClaudeCode, 0);
        assert!(prompt_fr.contains("Conversation précédente"));
        assert!(prompt_fr.contains("Répondez en français"));

        let disc_es = disc_with_messages(msgs, "es");
        let prompt_es = build_agent_prompt(&disc_es, &AgentType::ClaudeCode, 0);
        assert!(prompt_es.contains("Conversación anterior"));
        assert!(prompt_es.contains("Responda en español"));
    }

    #[test]
    fn agent_prompt_placeholder_title_does_not_leak() {
        // Titles like "New discussion" shouldn't leak into the prompt —
        // they're a UI artefact, not real context the agent needs.
        let mut disc = disc_with_messages(vec![user_msg("hi")], "en");
        disc.title = "New discussion".into();
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(!prompt.contains("Discussion topic"));
    }

    #[test]
    fn kt2011_http_prompt_identifies_the_worktree_for_review_and_isolation() {
        for mode in ["Review", "Isolated"] {
            let mut disc = disc_with_messages(vec![user_msg("read the files")], "en");
            disc.workspace_mode = mode.into();
            disc.workspace_path = Some("/tmp/test checkout".into());
            let prompt = build_agent_prompt(&disc, &AgentType::Ollama, 0);
            assert!(
                prompt.contains("workspace_root = \"/tmp/test checkout\""),
                "{prompt}"
            );
        }
    }

    #[test]
    fn agent_prompt_isolated_mode_injects_worktree_notice_short_form() {
        // Single-message path: notice must be present with the branch name when Isolated.
        let mut disc = disc_with_messages(vec![user_msg("add a feature")], "en");
        disc.workspace_mode = "Isolated".into();
        disc.worktree_branch = Some("kronn/add-feature".into());
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(
            prompt.contains("GIT ISOLATION"),
            "notice heading missing: {}",
            prompt
        );
        assert!(
            prompt.contains("kronn/add-feature"),
            "branch name missing: {}",
            prompt
        );
        assert!(prompt.contains("git commit"), "commit instruction missing");
    }

    #[test]
    fn agent_prompt_isolated_mode_injects_worktree_notice_multi_form() {
        // Multi-message path: notice must land in the header (before "Previous conversation").
        let msgs = vec![user_msg("first"), user_msg("follow-up")];
        let mut disc = disc_with_messages(msgs, "fr");
        disc.workspace_mode = "Isolated".into();
        disc.worktree_branch = Some("kronn/ui-theme".into());
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(prompt.contains("ISOLATION GIT"));
        assert!(prompt.contains("kronn/ui-theme"));
        // Notice must precede the conversation history to set expectations early.
        let notice_pos = prompt.find("ISOLATION GIT").unwrap();
        let conv_pos = prompt.find("Conversation précédente").unwrap();
        assert!(
            notice_pos < conv_pos,
            "worktree notice should precede conversation"
        );
    }

    #[test]
    fn agent_prompt_direct_mode_omits_worktree_notice() {
        // Default workspace_mode = "Direct" → no notice injected.
        let disc = disc_with_messages(vec![user_msg("hello")], "en");
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(!prompt.contains("GIT ISOLATION"));
        assert!(!prompt.contains("worktree"));
    }

    #[test]
    fn agent_prompt_isolated_without_branch_skips_notice() {
        // Defensive path: workspace_mode set to Isolated but branch missing
        // (e.g. mid-migration, broken DB row) → no notice, no panic.
        let mut disc = disc_with_messages(vec![user_msg("hello")], "en");
        disc.workspace_mode = "Isolated".into();
        disc.worktree_branch = None;
        let prompt = build_agent_prompt(&disc, &AgentType::ClaudeCode, 0);
        assert!(!prompt.contains("GIT ISOLATION"));
    }

    #[test]
    fn agent_prompt_budget_truncates_old_messages() {
        // Deliberately oversize: fill so that old messages must be omitted.
        // Using Vibe (budget 60_000 chars) + extra_context_len eating most of it
        // forces the truncation path.
        let big = "x".repeat(5_000);
        let msgs = vec![
            user_msg(&big),
            user_msg(&big),
            user_msg(&big),
            user_msg(&big),
            user_msg(&big),
            user_msg("final"),
        ];
        let disc = disc_with_messages(msgs, "en");
        let prompt = build_agent_prompt(&disc, &AgentType::Vibe, 50_000);
        // The latest "final" message must always be included.
        assert!(prompt.contains("final"));
        // At least one old message should have been dropped — look for the notice.
        assert!(
            prompt.contains("CONTEXT LIMITED"),
            "expected truncation notice in prompt"
        );
    }

    #[test]
    fn orchestration_prompt_round_one_asks_unique_perspective() {
        let agents = ["Claude Code".to_string(), "Codex".to_string()];
        let ctx = OrchestrationContext {
            question: "Should we ship?",
            current_agent: &AgentType::ClaudeCode,
            all_agents: &agents,
            previous_rounds: &[],
            round: 1,
            max_rounds: 2,
            lang: "en",
            conversation_context: "",
        };
        let prompt = build_orchestration_prompt(&ctx);
        assert!(prompt.contains("Should we ship?"));
        assert!(prompt.contains("Claude Code"));
        assert!(prompt.contains("unique perspective"));
        // No "previous exchanges" in round 1.
        assert!(!prompt.contains("previous exchanges"));
    }

    #[test]
    fn orchestration_prompt_round_two_includes_prior_rounds() {
        let r1 = vec![
            ("Claude Code".into(), "ship it".into()),
            ("Codex".into(), "more tests first".into()),
        ];
        let agents = ["Claude Code".to_string(), "Codex".to_string()];
        let ctx = OrchestrationContext {
            question: "Should we ship?",
            current_agent: &AgentType::Codex,
            all_agents: &agents,
            previous_rounds: &[r1],
            round: 2,
            max_rounds: 2,
            lang: "en",
            conversation_context: "",
        };
        let prompt = build_orchestration_prompt(&ctx);
        assert!(prompt.contains("--- Round 1 ---"));
        assert!(prompt.contains("ship it"));
        assert!(prompt.contains("more tests first"));
        assert!(prompt.contains("IMPORTANT RULES"));
    }

    #[test]
    fn synthesis_prompt_includes_initial_and_final_positions() {
        let r1 = vec![("A".into(), "init-a".into()), ("B".into(), "init-b".into())];
        let r2 = vec![
            ("A".into(), "final-a".into()),
            ("B".into(), "final-b".into()),
        ];
        let prompt = build_synthesis_prompt("Q?", &[r1, r2], "en");
        assert!(prompt.contains("Initial positions"));
        assert!(prompt.contains("Final positions (round 2)"));
        assert!(prompt.contains("init-a"));
        assert!(prompt.contains("final-b"));
        assert!(prompt.contains("AGREEMENT"));
    }

    #[test]
    fn synthesis_prompt_single_round_skips_final_section() {
        let r1 = vec![("A".into(), "only-a".into())];
        let prompt = build_synthesis_prompt("Q?", &[r1], "en");
        assert!(prompt.contains("Initial positions"));
        assert!(!prompt.contains("Final positions"));
    }
}
