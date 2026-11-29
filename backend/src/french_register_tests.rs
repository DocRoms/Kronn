//! KT-2148 — French text Kronn's backend shows a person says « vous »
//! (docs/conventions/ui-text.md, "French register"). Prompts and briefs
//! addressed to agents are not checked: they may stay in « tu ».

use crate::core::room_lang::RoomLang;
use crate::models::{AgentType, StepType, WorkflowStep};

const TU_PRONOUNS: [&str; 7] = ["tu", "te", "toi", "ton", "ta", "tes", "tien"];
const JOINED_PRONOUNS: [&str; 9] = ["le", "la", "les", "lui", "moi", "toi", "tu", "en", "y"];
/// Second-person singular imperatives, reported where a clause starts only:
/// mid-sentence, « Kronn vérifie » is the third person.
const IMPERATIVES: [&str; 44] = [
    "vérifie",
    "choisis",
    "relance",
    "ajoute",
    "utilise",
    "ouvre",
    "lance",
    "configure",
    "sélectionne",
    "réessaie",
    "attends",
    "reprends",
    "recharge",
    "retire",
    "passe",
    "mets",
    "donne",
    "fais",
    "édite",
    "reformule",
    "réponds",
    "coche",
    "remplace",
    "colle",
    "déclare",
    "indique",
    "laisse",
    "reste",
    "autorise",
    "démarre",
    "corrige",
    "installe",
    "règle",
    "change",
    "restaure",
    "réaffecte",
    "committe",
    "garde",
    "épingle",
    "rattache",
    "annule",
    "examine",
    "relis",
    "crée",
];

/// The « tu » forms of `text`, one entry per word found.
fn tu_forms(text: &str) -> Vec<String> {
    // Each word, and whether a clause starts with it.
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut word = String::new();
    let mut clause_start = true;
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_alphabetic() || c == '\'' || c == '’' || c == '-' {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            words.push((std::mem::take(&mut word), clause_start));
            clause_start = false;
        }
        if matches!(c, '.' | '!' | '?' | ':' | ';' | '—' | '\n' | '(') {
            clause_start = true;
        }
    }
    let mut found = Vec::new();
    let mut previous = String::new();
    for (word, clause_start) in words {
        let lower = word.to_lowercase();
        // « le ton », « un ton »… is the tone.
        let tone = lower == "ton" && ["le", "un", "même", "du", "au", "de"].contains(&&*previous);
        let joined = lower.split_once('-').is_some_and(|(verb, pronoun)| {
            JOINED_PRONOUNS.contains(&pronoun) && !verb.ends_with("ez") && !verb.ends_with("es")
        });
        if (TU_PRONOUNS.contains(&lower.as_str()) && !tone)
            || lower.starts_with("t'")
            || lower.starts_with("t’")
            || joined
            || (clause_start && IMPERATIVES.contains(&lower.as_str()))
        {
            found.push(word);
        }
        previous = lower;
    }
    found
}

#[test]
fn the_checker_finds_each_tu_form_and_passes_vous() {
    for (text, form) in [
        ("Solution : édite le workflow.", "édite"),
        ("Vérifie que tu importes bien un workflow.", "Vérifie"),
        ("Retire-le, puis relance.", "Retire-le"),
        ("Ton template utilise `.data`.", "Ton"),
        ("As-tu testé le step précédent ?", "As-tu"),
        ("depuis que t'as lu la ligne", "t'as"),
        ("Restaure le worktree de la tâche.", "Restaure"),
        ("Committe ou retire les fichiers.", "Committe"),
    ] {
        assert!(tu_forms(text).iter().any(|found| found == form), "{text}");
    }
    for text in [
        "Solution : éditez le workflow et choisissez un projet, puis relancez.",
        "Retirez-le. Avez-vous testé le step précédent ?",
        "Kronn vérifie la branche, puis relance l'intégration.",
        "Le ton du message reste neutre : peut-être plus tard.",
    ] {
        assert_eq!(tu_forms(text), Vec::<String>::new(), "{text}");
    }
}

fn step(step_type: StepType) -> WorkflowStep {
    WorkflowStep {
        name: "étape".into(),
        step_type,
        ..WorkflowStep::default()
    }
}

#[test]
fn backend_messages_shown_to_a_person_say_vous() {
    let mut messages = vec![
        crate::api::orchestration::global_commit_identity_notice(RoomLang::Fr, "a@b.c"),
        crate::core::inline_code::safe_recipe("ticket"),
        crate::models::quick::refuse_reserved_names(["run.id"]).unwrap_err(),
    ];
    for output in [
        "insufficient_quota: free tier exhausted",
        "ERROR: You've hit your usage limit. Upgrade to Pro or try again at 5:04 PM.",
    ] {
        messages.push(
            crate::api::discussions::orchestration::detect_agent_error_hint(
                output,
                &AgentType::Codex,
            )
            .expect("a quota hint"),
        );
    }
    for step_type in [
        StepType::SubWorkflow,
        StepType::TriggerWorkflow,
        StepType::PublishPageData,
        StepType::CollectApiData,
        StepType::TransformData,
    ] {
        messages.push(
            crate::api::workflows::validate_step_required_fields(&step(step_type)).unwrap_err(),
        );
    }
    // Integration-hold fixes shown in the principal room.
    messages.push(crate::api::orchestration::CHILD_WORKTREE_FIX.to_string());
    let failure =
        |exit_code: Option<i32>, output: &str| crate::api::orchestration::ValidationFailure {
            command: "make test".into(),
            exit_code,
            output: output.into(),
        };
    let denied = "permission denied while trying to connect to the docker daemon";
    let missing_socket: Result<std::path::PathBuf, String> = Err("no socket".into());
    let present_socket: Result<std::path::PathBuf, String> = Ok("/var/run/docker.sock".into());
    use crate::models::ValidationsAccess::{Docker, Sandbox};
    for (access, socket, failure) in [
        (Sandbox, None, failure(None, "refused: sandbox")),
        (Sandbox, None, failure(Some(1), denied)),
        (Docker, Some(&present_socket), failure(Some(1), denied)),
        (Docker, Some(&missing_socket), failure(Some(1), denied)),
        (
            Docker,
            None,
            failure(Some(1), "cannot connect to the docker daemon"),
        ),
        (Sandbox, None, failure(Some(127), "make: not found")),
        (Sandbox, None, failure(Some(1), "operation not permitted")),
        (Sandbox, None, failure(Some(1), "could not resolve host")),
        (Sandbox, None, failure(Some(1), "no such service")),
    ] {
        messages.push(
            crate::api::orchestration::environment_cause(access, socket, &failure)
                .expect("an environment cause")
                .fix,
        );
    }
    for message in &messages {
        assert_eq!(tu_forms(message), Vec::<String>::new(), "{message}");
    }
}
