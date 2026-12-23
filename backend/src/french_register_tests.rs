//! KT-2148 — French text Kronn produces says « vous », to people and agents
//! alike: messages, agent prompts and worker briefs (docs/conventions/ui-text.md,
//! "French register"). A lint holds every literal under `src/` to it.

use std::path::{Path, PathBuf};

use crate::core::room_lang::RoomLang;
use crate::models::{AgentType, StepType, WorkflowStep};

const TU_PRONOUNS: [&str; 7] = ["tu", "te", "toi", "ton", "ta", "tes", "tien"];
const JOINED_PRONOUNS: [&str; 9] = ["le", "la", "les", "lui", "moi", "toi", "tu", "en", "y"];
/// Second-person singular imperatives, reported where a clause starts only:
/// mid-sentence, « Kronn vérifie » is the third person.
const IMPERATIVES: &[&str] = &[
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
    "reponds",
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
    "lis",
    "appelle",
    "résume",
    "génère",
    "produis",
    "émets",
    "termine",
    "invente",
    "cherche",
    "commence",
    "exécute",
    "décide",
    "continue",
    "applique",
    "propose",
    "dis",
    "confirme",
    "écris",
    "valide",
    "suis",
    "signale",
    "rappelle",
    "pose",
    "affirme",
    "oublie",
    "improvise",
    "écoute",
    "intègre",
    "reproduis",
    "complète",
    "consulte",
    "enregistre",
    "mentionne",
    "publie",
    "renvoie",
    "rends",
    "prends",
    "sois",
    "fournis",
    "préfère",
    "évite",
    "explique",
    "cite",
    "résous",
    "conserve",
    "ignore",
    "traite",
    "regarde",
    "accepte",
    "vois",
    "montre",
    "nomme",
    "adresse",
    "ajuste",
    "essaie",
    "tente",
    "travaille",
    "priorise",
    "concentre",
    "joins",
    "arrête",
    "considère",
    "interroge",
    "envoie",
    "compare",
    "identifie",
    "inclus",
    "modifie",
    "supprime",
    "touche",
    "teste",
    "écrase",
    "ré-ancre",
    "déplace",
    "renseigne",
    "copie",
    "dépose",
    "tiens",
    "rejoue",
    "joue",
    "reviens",
    "pense",
    "reporte",
    "implémente",
    "enchaîne",
    "saute",
    "vise",
    "récupère",
    "poursuis",
    "livre",
    "décris",
];
/// Forms only « tu » (or « je ») takes, reported anywhere outside « je … ».
const ALWAYS_TU: &[&str] = &[
    "lis",
    "dis",
    "fais",
    "mets",
    "prends",
    "reprends",
    "écris",
    "poursuis",
    "produis",
    "réponds",
    "attends",
    "relis",
    "sois",
    "rends",
    "émets",
    "résous",
    "reproduis",
    "joins",
    "tiens",
    "reviens",
    "vois",
    "décris",
];
const FRENCH_MARKERS: &[&str] = &[
    "les", "une", "des", "est", "pas", "qui", "pour", "dans", "avec", "sur", "vous", "votre",
    "vos", "ton", "tes", "toi", "et", "du", "au", "ce", "cette", "ne", "sont",
];
const SPANISH_MARKERS: &[&str] = &[
    "el", "los", "las", "del", "con", "por", "para", "es", "una", "y", "lo", "sus", "esta", "este",
    "al", "su", "como", "pero", "no", "son",
];

/// Literals that read as « tu » without Kronn addressing anyone:
/// (file under `src/`, a phrase of the literal, why).
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "french_register_tests.rs",
        "",
        "the checker's own word lists and planted fixtures",
    ),
    (
        "api/workflows.rs",
        "Résume les tickets fermés",
        "a template description: the workflow summarises",
    ),
    (
        "api/workflows.rs",
        "Génère un changelog",
        "a template description: the workflow generates",
    ),
    (
        "api/workflows.rs",
        "Génère un rapport mensuel",
        "a template description: the workflow generates",
    ),
    (
        "skills/kronn-docs.md",
        "forms: \"génère\"",
        "a comment quoting the user's verb forms a trigger matches",
    ),
];

/// Each word of `text` and whether a clause starts with it. Inline code and
/// `{placeholders}` are skipped; a code span still takes the word's place.
fn words(text: &str) -> Vec<(String, bool)> {
    #[derive(Clone, Copy)]
    enum Start {
        Literal,
        Clause,
        Inside,
    }
    fn push(word: &mut String, start: &mut Start, out: &mut Vec<(String, bool)>) {
        let trimmed = word.trim_start_matches(['\'', '’']);
        if let Some(first) = trimmed.chars().find(|c| c.is_alphanumeric()) {
            // A literal that opens in lower case is a fragment, not a sentence.
            let clause = match *start {
                Start::Literal => first.is_uppercase(),
                Start::Clause => true,
                Start::Inside => false,
            };
            out.push((trimmed.to_string(), clause));
            *start = Start::Inside;
        }
        word.clear();
    }
    let mut out = Vec::new();
    let mut word = String::new();
    let mut start = Start::Literal;
    let mut code = false;
    let mut chars = text.chars().chain(std::iter::once(' ')).peekable();
    while let Some(c) = chars.next() {
        if c == '`' {
            push(&mut word, &mut start, &mut out);
            code = !code;
            if code {
                start = Start::Inside;
            }
            continue;
        }
        if code {
            continue;
        }
        if c == '{' {
            push(&mut word, &mut start, &mut out);
            for skipped in chars.by_ref() {
                if skipped == '}' {
                    break;
                }
            }
            continue;
        }
        if c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_') {
            word.push(c);
            continue;
        }
        push(&mut word, &mut start, &mut out);
        let sentence_end = c == '.' && !matches!(chars.peek(), Some(next) if !next.is_whitespace());
        if sentence_end || matches!(c, '!' | '?' | ':' | ';' | '—' | '\n' | '(') {
            start = Start::Clause;
        }
    }
    out
}

fn is_elided(word: &str) -> bool {
    word.chars().count() > 2
        && ["l", "d", "n", "s", "j", "c", "t", "qu"]
            .iter()
            .any(|head| {
                word.strip_prefix(head)
                    .is_some_and(|rest| rest.starts_with(['\'', '’']))
            })
}

/// Whether `text` reads as French: an accented letter or two common French
/// words, and no more Spanish words than French ones.
fn is_french(text: &str, words: &[(String, bool)]) -> bool {
    if text.chars().any(|c| "ñ¿¡áíóúÁÍÓÚÑ".contains(c)) {
        return false;
    }
    let (mut french, mut spanish) = (0, 0);
    for (word, _) in words {
        let lower = word.to_lowercase();
        if FRENCH_MARKERS.contains(&lower.as_str()) || is_elided(&lower) {
            french += 1;
        }
        if SPANISH_MARKERS.contains(&lower.as_str()) {
            spanish += 1;
        }
    }
    french >= spanish
        && (text
            .chars()
            .any(|c| "àâèêëîïôùûçœéÀÂÈÉÊËÎÏÔÙÛÇŒ".contains(c))
            || french >= 2)
}

/// The « tu » forms among `words`, one entry per word found.
fn tu_forms_in(words: &[(String, bool)]) -> Vec<String> {
    let mut found = Vec::new();
    let (mut previous, mut before_previous) = (String::new(), String::new());
    let mut previous_starts = false;
    for (word, clause_start) in words {
        let lower = word.to_lowercase();
        // « le ton », « un ton »… is the tone.
        let tone = lower == "ton" && ["le", "un", "même", "du", "au", "de"].contains(&&*previous);
        let joined = lower.split_once('-').is_some_and(|(verb, pronoun)| {
            !verb.is_empty()
                && JOINED_PRONOUNS.contains(&pronoun)
                && !verb.ends_with("ez")
                && !verb.ends_with("es")
        });
        let elided_negation = lower
            .strip_prefix("n'")
            .or_else(|| lower.strip_prefix("n’"));
        let negated = (previous_starts
            && ["ne", "n'", "n’"].contains(&&*previous)
            && IMPERATIVES.contains(&lower.as_str()))
            || (*clause_start && elided_negation.is_some_and(|verb| IMPERATIVES.contains(&verb)));
        let after_je = ["je", "j'", "j’"].contains(&&*previous)
            || ["je", "j'", "j’"].contains(&&*before_previous);
        if (TU_PRONOUNS.contains(&lower.as_str()) && !tone)
            || lower.starts_with("t'")
            || lower.starts_with("t’")
            || joined
            || negated
            || (*clause_start && IMPERATIVES.contains(&lower.as_str()))
            || (ALWAYS_TU.contains(&lower.as_str()) && !after_je)
        {
            found.push(word.clone());
        }
        before_previous = std::mem::replace(&mut previous, lower);
        previous_starts = *clause_start;
    }
    found
}

/// The « tu » forms of `text`, one entry per word found.
fn tu_forms(text: &str) -> Vec<String> {
    tu_forms_in(&words(text))
}

/// Each string literal of a Rust source (plain, byte, C or raw) with the line
/// it starts on, escapes decoded and line continuations joined.
fn string_literals(source: &str) -> Vec<(usize, String)> {
    let bytes = source.as_bytes();
    let mut literals = Vec::new();
    let (mut i, mut line, mut counted) = (0, 1, 0);
    let mut line_at = |offset: usize| {
        line += bytes[counted..offset]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        counted = offset;
        line
    };
    while i < bytes.len() {
        let after_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += bytes[i..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .unwrap_or(bytes.len() - i);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 0;
                while i < bytes.len() {
                    if bytes[i..].starts_with(b"/*") {
                        depth += 1;
                        i += 2;
                    } else if bytes[i..].starts_with(b"*/") {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'\'' => {
                // A char literal, or a lifetime / label.
                if bytes.get(i + 1) == Some(&b'\\') {
                    i += 3 + bytes[i + 3..].iter().position(|&b| b == b'\'').unwrap_or(0) + 1;
                } else {
                    let width = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                    let closes = bytes.get(i + 1 + width) == Some(&b'\'');
                    i += if closes { width + 2 } else { 1 };
                }
            }
            b'r' | b'b' | b'c' if !after_ident => {
                let prefix = if bytes[i] == b'r' {
                    1
                } else if bytes.get(i + 1) == Some(&b'r') {
                    2
                } else {
                    0
                };
                let hashes = bytes[i + prefix.max(1)..]
                    .iter()
                    .take_while(|&&b| b == b'#')
                    .count();
                let quote = i + prefix.max(1) + hashes;
                if prefix > 0 && bytes.get(quote) == Some(&b'"') {
                    let close = format!("\"{}", "#".repeat(hashes));
                    let body = quote + 1;
                    let end = source[body..]
                        .find(&close)
                        .map_or(bytes.len(), |at| body + at);
                    literals.push((line_at(i), source[body..end].to_string()));
                    i = (end + close.len()).min(bytes.len());
                } else if prefix == 0 && bytes[i] != b'r' && bytes.get(i + 1) == Some(&b'"') {
                    let (text, end) = plain_string(source, i + 2);
                    literals.push((line_at(i), text));
                    i = end;
                } else {
                    i += 1;
                }
            }
            b'"' => {
                let (text, end) = plain_string(source, i + 1);
                literals.push((line_at(i), text));
                i = end;
            }
            _ => i += 1,
        }
    }
    literals
}

/// Decodes a plain string body from `start` to its closing quote; returns the
/// text and the offset after the quote.
fn plain_string(source: &str, start: usize) -> (String, usize) {
    let bytes = source.as_bytes();
    let mut text = String::new();
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'"' {
        if bytes[i] != b'\\' {
            let c = source[i..].chars().next().unwrap_or(' ');
            text.push(c);
            i += c.len_utf8();
            continue;
        }
        match bytes.get(i + 1) {
            Some(b'n') => text.push('\n'),
            Some(b'\n' | b'\r') => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                continue;
            }
            Some(b'u') => {
                let close = source[i..].find('}').map_or(bytes.len(), |at| i + at);
                let code = source.get(i + 3..close).unwrap_or("");
                text.extend(u32::from_str_radix(code, 16).ok().and_then(char::from_u32));
                i = close + 1;
                continue;
            }
            Some(&other) => text.push(other as char),
            None => {}
        }
        i += 2;
    }
    (text, (i + 1).min(bytes.len()))
}

/// The « tu » literals of one file, `name` relative to `src/`, as
/// `file:line: forms :: text`; `used` marks each `allow` entry that matched.
fn tu_literals(
    name: &str,
    source: &str,
    allow: &[(&str, &str, &str)],
    used: &mut [bool],
) -> Vec<String> {
    let units: Vec<(usize, String)> = if name.ends_with(".md") {
        source
            .lines()
            .enumerate()
            .map(|(index, text)| (index + 1, text.to_string()))
            .collect()
    } else {
        string_literals(source)
    };
    let mut found = Vec::new();
    for (line, text) in units {
        // A lone ASCII token (identifier, path, key) is never a French sentence.
        if text.is_ascii() && !text.contains(char::is_whitespace) {
            continue;
        }
        let words = words(&text);
        if !is_french(&text, &words) {
            continue;
        }
        let forms = tu_forms_in(&words);
        if forms.is_empty() {
            continue;
        }
        let allowed = allow
            .iter()
            .position(|(file, phrase, _)| *file == name && text.contains(phrase));
        match allowed {
            Some(entry) => used[entry] = true,
            None => {
                let excerpt: String = text.chars().take(120).collect();
                found.push(format!("{name}:{line}: {forms:?} :: {excerpt:?}"));
            }
        }
    }
    found
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            source_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "rs" || extension == "md")
        {
            out.push(path);
        }
    }
}

#[test]
fn every_french_literal_in_the_backend_says_vous() {
    // The `kronn` crate's manifest is `backend/`; the layer crates under
    // `crates/` compile these same files from here.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    source_files(&root, &mut files);
    assert!(
        files.len() > 100,
        "walked {} files under {}",
        files.len(),
        root.display()
    );
    let mut used = vec![false; ALLOWED.len()];
    let mut found = Vec::new();
    for path in &files {
        let name = path
            .strip_prefix(&root)
            .expect("under src/")
            .to_string_lossy()
            .replace('\\', "/");
        let source = std::fs::read_to_string(path).expect("a UTF-8 source file");
        found.extend(tu_literals(&name, &source, ALLOWED, &mut used));
    }
    assert!(
        found.is_empty(),
        "French says « vous » (docs/conventions/ui-text.md); rewrite these, or allow-list one \
         with its reason in ALLOWED:\n{}",
        found.join("\n")
    );
    for ((file, phrase, reason), used) in ALLOWED.iter().zip(used) {
        assert!(
            !reason.is_empty(),
            "allow-list entry ({file}, {phrase:?}) needs its reason"
        );
        assert!(
            used,
            "allow-list entry ({file}, {phrase:?}) matches nothing: remove it"
        );
    }
}

#[test]
fn the_walker_reports_a_planted_tu_literal_and_honours_the_allow_list() {
    let source = r##"
fn notice(owner: &'static str) -> &'static str {
    // Relance la tâche : a comment is not a literal.
    let _quote = '"';
    let _done = r#"Vous pouvez relancer la tâche."#;
    "Relance la tâche, puis vérifiez le résultat."
}
fn quoted() -> &'static str { "Réponds avec ton propre texte." }
fn raw() -> &'static str { r#"Ne touche pas au \"fichier\"."# }
fn continued() -> &'static str {
    "Une image est jointe : ne \
     décris pas son contenu."
}
"##;
    let allow = [("planted.rs", "ton propre texte", "a quoted user message")];
    let mut used = [false];
    let found = tu_literals("planted.rs", source, &allow, &mut used);
    let lines: Vec<&str> = found
        .iter()
        .map(|report| report.split(": ").next().unwrap())
        .collect();
    assert_eq!(
        lines,
        ["planted.rs:6", "planted.rs:9", "planted.rs:11"],
        "{found:#?}"
    );
    assert!(used[0], "the allow-listed literal is matched, not reported");

    let markdown = "# Rôle\nVous êtes un relecteur.\n- Lis le diff, puis signalez les écarts.\n";
    let found = tu_literals("prompt.md", markdown, &[], &mut []);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].starts_with("prompt.md:3:"), "{found:#?}");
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
        ("Ne termine jamais le tour.", "termine"),
        ("Lancez les tests, puis lis le rapport.", "lis"),
        ("L'image manque : ne décris pas son contenu.", "décris"),
    ] {
        assert!(tu_forms(text).iter().any(|found| found == form), "{text}");
    }
    for text in [
        "Solution : éditez le workflow et choisissez un projet, puis relancez.",
        "Retirez-le. Avez-vous testé le step précédent ?",
        "Kronn vérifie la branche, puis relance l'intégration.",
        "Le ton du message reste neutre : peut-être plus tard.",
        "Je lis le diff, puis je fais le reste.",
        "Limite : 0 stoppe le run {RUBRIC_VERSION} avant le premier step.",
        // A lower-case literal is a fragment of a sentence whose subject is elsewhere.
        "reste présente dans la room principale",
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
    messages.push(crate::api::orchestration::docker_held_fix(RoomLang::Fr).to_string());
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
    // KT-2251 — a gate that failed only on a loopback socket the sandbox refused.
    let loopback = crate::core::quick_exec::summarise(
        crate::core::quick_exec::Summariser::CargoTest,
        "test a::b ... FAILED\n\nfailures:\n\n---- a::b stdout ----\n\
         thread 'a::b' panicked at src/a.rs:1:1:\n\
         error sending request for url (http://127.0.0.1:9/)\n\n\
         failures:\n    a::b\n\ntest result: FAILED. 0 passed; 1 failed\n",
        "",
        crate::core::quick_exec::QuickExecStatus::Failed,
        true,
    )
    .summary;
    messages.push(
        crate::api::orchestration::environment_cause(Sandbox, None, &failure(Some(101), &loopback))
            .expect("a loopback cause")
            .fix,
    );
    for message in &messages {
        assert_eq!(tu_forms(message), Vec::<String>::new(), "{message}");
    }
}
