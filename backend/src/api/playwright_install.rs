//! KT-1975. The operator can install the browser of the catalogue's pinned
//! server. No command, directory or argument comes from a tool result.

use super::{detach, GroupKill};
use crate::api::strong_confirm::Strong;
use crate::core::{cmd, registry::PLAYWRIGHT_MCP_PACKAGE};
use crate::models::{ApiErrorCode, ApiResponse};
use crate::AppState;
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use std::process::Stdio;
use tokio::{
    sync::Mutex,
    time::{timeout, Duration},
};

static INSTALL: Mutex<()> = Mutex::const_new(());

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserRequest {
    // A precondition, never part of argv. Old turns can name a different build.
    package: String,
}

fn refusal(status: StatusCode, code: ApiErrorCode, detail: &'static str) -> Response {
    (status, Json(ApiResponse::<()>::err_coded(code, detail))).into_response()
}

/// POST /api/mcps/playwright/install-browser. The plugin write gate requires
/// a trusted caller. An enrolled operator also confirms this installation.
pub async fn install(
    State(state): State<AppState>,
    strong: Strong,
    Json(request): Json<BrowserRequest>,
) -> Response {
    if request.package != PLAYWRIGHT_MCP_PACKAGE {
        return refusal(
            StatusCode::CONFLICT,
            ApiErrorCode::Conflict,
            "The requested browser does not match the Playwright catalogue version",
        );
    }
    let Ok(_guard) = INSTALL.try_lock() else {
        return refusal(
            StatusCode::CONFLICT,
            ApiErrorCode::Conflict,
            "A browser installation is already running",
        );
    };
    if let Err(response) = strong.require(&state).await {
        return response;
    }
    match run(cmd::tool_cmd("npx"), Duration::from_secs(300)).await {
        Ok(true) => Json(ApiResponse::ok(true)).into_response(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => refusal(
            StatusCode::CONFLICT,
            ApiErrorCode::AgentPrerequisiteMissing,
            "Install Node.js with npx on the Kronn server",
        ),
        _ => refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorCode::AgentInstallFailed,
            "The Playwright browser installation failed",
        ),
    }
}

async fn run(mut process: tokio::process::Command, deadline: Duration) -> std::io::Result<bool> {
    // An empty working directory keeps npm away from project binaries and .npmrc.
    let directory = tempfile::tempdir()?;
    process
        .args([
            "-y",
            PLAYWRIGHT_MCP_PACKAGE,
            "install-browser",
            "chrome-for-testing",
        ])
        .current_dir(directory.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    detach(&mut process);
    let mut child = process.spawn()?;
    let mut group = GroupKill(child.id());
    match timeout(deadline, child.wait()).await {
        Ok(status) => {
            group.0 = None;
            Ok(status?.success())
        }
        Err(_) => {
            drop(group);
            #[cfg(windows)]
            let _ = cmd::stop_windows_tree(&mut child).await;
            let _ = child.kill().await;
            Ok(false)
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    #[test]
    fn playwright_install_accepts_no_command_override() {
        let value = serde_json::json!({"package":PLAYWRIGHT_MCP_PACKAGE,"command":"other"});
        assert!(serde_json::from_value::<BrowserRequest>(value).is_err());
    }

    #[cfg(unix)] // The fixture uses a POSIX script instead of downloading a browser.
    #[tokio::test]
    async fn playwright_install_runs_only_the_catalogue_arguments_and_checks_the_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let executable = tmp.path().join("npx");
        let receipt = tmp.path().join("args");
        crate::core::test_mode::write_executable(
            &executable,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$OUT\"\nexit \"$RESULT\"\n",
        );
        for (code, ok) in [("0", true), ("1", false)] {
            let mut command = cmd::tool_cmd(&executable);
            command.env("OUT", &receipt).env("RESULT", code);
            assert_eq!(run(command, Duration::from_secs(5)).await.unwrap(), ok);
            assert_eq!(
                std::fs::read_to_string(&receipt).unwrap(),
                format!("-y\n{PLAYWRIGHT_MCP_PACKAGE}\ninstall-browser\nchrome-for-testing\n")
            );
        }
    }
}
