//! Command, trust and variable checks shared by stored Quick Execs and inline steps.
use crate::models::{PromptVariable, QuickExec};

/// The [`Trust`](crate::core::argv_roles::Trust) of a saved Quick Exec: it
/// pins no script, so a script shape needs the approval.
pub fn quick_exec_trust(item: &QuickExec) -> crate::core::argv_roles::Trust {
    crate::core::argv_roles::Trust {
        approved: item.unmodelled_args_approved == Some(true),
        agent_written: item.agent_written == Some(true),
        declared_scripts: Vec::new(),
    }
}

/// Whether `command` names a denied program, compared as a block names a
/// binary (`db::quick_execs::binary_of`: `Bash.EXE` is `bash`).
pub fn is_denied_binary(command: &str) -> bool {
    crate::models::is_denied_program(command)
}

/// Why `command` may never be stored as the command of a workflow Exec step,
/// its setup, an Exec allowlist entry or a command source, or `None`
/// (KT-2212, owner decision of 5 December 2026): a wrapper or a launcher
/// (`nice`, `timeout`, `env`, `arch`, `script`…: `argv_roles::is_wrapper_or_launcher`)
/// runs another program than the one the command names, for an agent or a
/// human alike.
pub fn wrapper_command_refusal(command: &str) -> Option<String> {
    let command = command.trim();
    crate::core::argv_roles::is_wrapper_or_launcher(command).then(|| {
        format!(
            "`{command}` cannot invoke a shell or command wrapper: it runs another program, and \
             Kronn never runs a wrapper or a launcher as a command. Name the program itself; for \
             a time limit, use the timeout field"
        )
    })
}

/// Why `command` may never be a Quick Exec command (saved, imported or an
/// inline CollectApiData source), or `None` (KT-2212): one bare name in ASCII
/// letters, digits and `._+-` (a case-insensitive disk folds other letters:
/// `baſh` runs `bash` on APFS), not a denied program, compared as a binary
/// (`bash.exe`), and not a wrapper or a launcher ([`wrapper_command_refusal`]).
pub fn quick_exec_command_refusal(command: &str) -> Option<String> {
    let command = command.trim();
    if !crate::db::quick_execs::plain_program_name(command) || command.contains("..") {
        return Some(
            "Quick Exec command must be one bare binary name: ASCII letters, digits and . _ + - only"
                .to_string(),
        );
    }
    if is_denied_binary(command) {
        return Some(format!(
            "Quick Exec cannot invoke a shell or command wrapper: `{command}` runs a command line \
             of its own"
        ));
    }
    wrapper_command_refusal(command).map(|refusal| format!("Quick Exec {refusal}"))
}

/// The refusal of a saved Quick Exec whose stored command no longer passes the
/// save rules ([`quick_exec_command_refusal`]: stored before round 10, or by a
/// path that skipped them), naming why and the way out; `None` when it passes.
/// No activation lifts it: only an edit of the line does.
pub fn stale_quick_exec_refusal(item: &QuickExec) -> Option<String> {
    let refusal = quick_exec_command_refusal(&item.command)?;
    Some(format!(
        "Quick Exec « {} » refused: its stored command `{}` is no longer accepted ({refusal}). \
         Nothing ran, and no activation unblocks it: edit the line to run the program directly \
         (for a time limit, use its timeout field instead of `timeout`).",
        item.name,
        item.command.trim()
    ))
}

pub fn validate_variables(
    declarations: &[PromptVariable],
    values: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    for variable in declarations {
        variable.validate_source()?;
        if !variable.requires_user_input() {
            continue;
        }
        let value = values.get(&variable.name).map(String::as_str).unwrap_or("");
        if variable.required && value.trim().is_empty() {
            return Err(format!("Missing required variable `{}`", variable.name));
        }
        if let Some(pattern) = &variable.pattern {
            if !value.is_empty() {
                let regex = regex_lite::Regex::new(&format!("^(?:{pattern})$"))
                    .map_err(|_| format!("Invalid pattern for variable `{}`", variable.name))?;
                if !regex.is_match(value) {
                    return Err(format!(
                        "Variable `{}` does not match its pattern",
                        variable.name
                    ));
                }
            }
        }
    }
    Ok(())
}
