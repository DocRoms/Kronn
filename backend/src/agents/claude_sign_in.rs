//! KT-2734 — how the user signs Claude Code in, for an audit step that loads none of
//! their settings.
//!
//! `~/.claude/settings.json` holds rules and hooks, which the step must not take, and
//! for some users the sign-in itself: a key helper, a company gateway, a cloud
//! provider. Only that part is carried over. The variables go through the process
//! environment, never the command line, which other users of the machine can read.

use serde_json::Value;

/// Settings that name a command the CLI runs to get its credentials.
const HELPERS: &[&str] = &[
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "gcpAuthRefresh",
];

/// Variables of the `env` block that choose the provider or sign in to it.
const ENV_PREFIXES: &[&str] = &[
    "ANTHROPIC_",
    "AWS_",
    "CLAUDE_CODE_USE_",
    "CLAUDE_CODE_SKIP_",
    "CLAUDE_CODE_CLIENT_",
    "CLAUDE_CODE_OAUTH_",
    "VERTEX_REGION_",
];
const ENV_NAMES: &[&str] = &[
    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    "CLOUD_ML_REGION",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "NODE_EXTRA_CA_CERTS",
];

/// A settings file past this size is not one the CLI's user wrote by hand.
const MAX_BYTES: u64 = 1024 * 1024;

/// The user's own settings, `Null` when there are none to read. A test process
/// never reads those of the machine it runs on.
pub fn user_settings() -> Value {
    #[cfg(any(test, feature = "test-support"))]
    return test_settings::get();
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let dir = crate::core::child_env::parent_var("CLAUDE_CONFIG_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| directories::UserDirs::new().map(|dirs| dirs.home_dir().join(".claude")));
        dir.map_or(Value::Null, |dir| read(&dir.join("settings.json")))
    }
}

#[cfg_attr(any(test, feature = "test-support"), allow(dead_code))]
fn read(path: &std::path::Path) -> Value {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return Value::Null;
    };
    let mut text = String::new();
    match file.take(MAX_BYTES).read_to_string(&mut text) {
        Ok(_) => serde_json::from_str(&text).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// `settings` (an inline document) with the credential commands of `user`.
pub fn with_helpers(settings: &str, user: &Value) -> Result<String, String> {
    let mut settings: Value = serde_json::from_str(settings).map_err(|error| error.to_string())?;
    for name in HELPERS {
        if let Some(Value::String(command)) = user.get(name) {
            settings[*name] = Value::String(command.clone());
        }
    }
    Ok(settings.to_string())
}

/// The sign-in variables of the `env` block of `user`.
pub fn env(user: &Value) -> Vec<(String, String)> {
    let Some(block) = user.get("env").and_then(Value::as_object) else {
        return Vec::new();
    };
    block
        .iter()
        .filter(|(name, _)| {
            ENV_NAMES.contains(&name.as_str())
                || ENV_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        })
        .filter_map(|(name, value)| match value {
            Value::String(text) => Some((name.clone(), text.clone())),
            Value::Number(_) | Value::Bool(_) => Some((name.clone(), value.to_string())),
            _ => None,
        })
        .filter(|(_, value)| !value.contains('\0'))
        .collect()
}

/// Variables that sign in or choose the provider by themselves. The others (a
/// region, a profile, a model) only complete one of these.
const SIGN_IN_NAMES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
];

/// Whether `user` holds a way to sign in or a provider to call.
pub fn holds_sign_in(user: &Value) -> bool {
    user["apiKeyHelper"]
        .as_str()
        .is_some_and(|text| !text.is_empty())
        || env(user).iter().any(|(name, value)| {
            !matches!(value.as_str(), "" | "0" | "false")
                && (SIGN_IN_NAMES.contains(&name.as_str()) || name.starts_with("CLAUDE_CODE_USE_"))
        })
}

/// The settings a test gives in place of the machine's.
#[cfg(any(test, feature = "test-support"))]
pub mod test_settings {
    use serde_json::Value;
    use std::sync::Mutex;

    static GIVEN: Mutex<Value> = Mutex::new(Value::Null);

    pub fn get() -> Value {
        GIVEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(value: Value) {
        *GIVEN.lock().unwrap_or_else(|e| e.into_inner()) = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sign_in_of_the_user_settings_is_carried() {
        let user = serde_json::json!({
            "apiKeyHelper": "/opt/key.sh",
            "permissions": { "allow": ["Bash(*)"], "defaultMode": "bypassPermissions" },
            "hooks": { "PreToolUse": [] },
            "env": {
                "ANTHROPIC_BASE_URL": "https://gateway.test",
                "ANTHROPIC_AUTH_TOKEN": "t0ken",
                "CLAUDE_CODE_USE_BEDROCK": 1,
                "PATH": "/elsewhere",
                "NODE_OPTIONS": "--require x"
            }
        });
        let settings = with_helpers(r#"{"permissions":{"deny":["Edit(//x)"]}}"#, &user).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&settings).unwrap(),
            serde_json::json!({
                "permissions": { "deny": ["Edit(//x)"] },
                "apiKeyHelper": "/opt/key.sh"
            })
        );
        assert!(!settings.contains("t0ken"));
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        let mut carried = env(&user);
        carried.sort();
        assert_eq!(
            carried,
            [
                pair("ANTHROPIC_AUTH_TOKEN", "t0ken"),
                pair("ANTHROPIC_BASE_URL", "https://gateway.test"),
                pair("CLAUDE_CODE_USE_BEDROCK", "1"),
            ]
        );
        assert!(env(&Value::Null).is_empty());
    }

    #[test]
    fn a_sign_in_is_told_from_a_choice_of_model() {
        for (user, holds) in [
            (serde_json::json!({"apiKeyHelper": "/opt/key.sh"}), true),
            (
                serde_json::json!({"env": {"ANTHROPIC_BASE_URL": "https://g.test"}}),
                true,
            ),
            (
                serde_json::json!({"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}),
                true,
            ),
            (
                serde_json::json!({"env": {"ANTHROPIC_MODEL": "m", "HTTPS_PROXY": "p"}}),
                false,
            ),
            (
                serde_json::json!({"env": {"ANTHROPIC_AUTH_TOKEN": "t"}}),
                true,
            ),
            // Kept for other tools: the account of the CLI still signs in.
            (
                serde_json::json!({"env": {"AWS_REGION": "eu-west-1", "AWS_PROFILE": "work"},
                    "awsAuthRefresh": "aws sso login"}),
                false,
            ),
            (
                serde_json::json!({"permissions": {"defaultMode": "auto"}}),
                false,
            ),
            (
                serde_json::json!({"apiKeyHelper": "", "env": {"CLAUDE_CODE_USE_BEDROCK": 0}}),
                false,
            ),
            (Value::Null, false),
        ] {
            assert_eq!(holds_sign_in(&user), holds, "{user}");
        }
    }

    #[test]
    fn an_absent_or_broken_settings_file_carries_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        assert_eq!(read(&path), Value::Null);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(read(&path), Value::Null);
        std::fs::write(&path, r#"{"apiKeyHelper":"k"}"#).unwrap();
        assert_eq!(read(&path)["apiKeyHelper"], "k");
    }
}
