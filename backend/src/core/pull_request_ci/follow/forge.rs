//! Both adapters return the same facts. Only numbers go into API paths from a caller.
use super::super::{Failure, Observation};
use super::{github, Client, Forge, Repository, Snapshot, Target};
use crate::core::cmd::{run_bounded_output, BoundedOutput};
use anyhow::{bail, Context};
use serde_json::Value;
use std::time::Duration;

fn sha(value: &Value) -> anyhow::Result<String> {
    Ok(value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("missing commit")?
        .to_owned())
}

fn job_link(url: Option<&str>, slug: &str, id: Option<u64>) -> Option<String> {
    // Never relay a forge-supplied query, token or unrelated external URL.
    let prefix = format!("https://github.com/{slug}/");
    if let Some(raw) = url {
        let path = raw.split(['?', '#']).next()?;
        if path
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/:._-".contains(&b))
            && !path.contains("/../")
        {
            return Some(path.to_owned());
        }
    }
    id.map(|id| format!("{prefix}runs/{id}"))
}

impl Snapshot {
    pub(in crate::core::pull_request_ci) fn closed(obs: &Observation, merged: bool) -> Self {
        Self {
            head: obs.head.clone(),
            closed: Some(if merged { "merged" } else { "closed" }),
            ..Default::default()
        }
    }

    pub(in crate::core::pull_request_ci) fn github(
        obs: &Observation,
        jobs: Vec<Failure>,
        slug: &str,
    ) -> Self {
        let verdict = if obs.verdict.failure.as_ref().is_some_and(|f| f.cancelled) {
            Some("cancelled")
        } else {
            obs.verdict.state.map(|ci| ci.as_str())
        };
        Self {
            head: obs.head.clone(),
            verdict,
            jobs: jobs
                .into_iter()
                .map(|f| (f.name, job_link(f.url.as_deref(), slug, f.id)))
                .collect(),
            ..Default::default()
        }
    }

    pub(in crate::core::pull_request_ci) async fn reviews(
        &mut self,
        client: &Client<'_>,
        slug: &str,
        number: u32,
    ) {
        // GitHub returns reviews oldest first. Never treat a truncated page
        // or a failed read as an empty list.
        let mut latest = 0;
        for page in 1..=super::super::MAX_PAGES {
            let Ok(Some(Value::Array(rows))) = client
                .get(&format!(
                    "repos/{slug}/pulls/{number}/reviews?per_page=100&page={page}"
                ))
                .await
            else {
                return;
            };
            for row in &rows {
                if row["state"] != "PENDING" {
                    let Some(id) = row["id"].as_u64() else { return };
                    latest = latest.max(id);
                }
            }
            if rows.len() < 100 {
                self.review = Some(latest.to_string());
                return;
            }
        }
    }
}

impl Target {
    pub(super) async fn observe(&self, api_base: &str) -> anyhow::Result<Snapshot> {
        let slug = &self.repo.slug;
        let number = self.number;
        match &self.repo.forge {
            Forge::Github => {
                let (_, token) = github::env_for_launch(Some(&self.repo.project))
                    .await
                    .into_iter()
                    .next()
                    .context("project not connected")?;
                let client = Client {
                    http: github::http_client(),
                    api_base,
                    token: &token,
                };
                if self.kind == "pr" {
                    let (obs, mut snapshot) = client.observe(slug, number as u32).await?;
                    if obs.open {
                        snapshot.reviews(&client, slug, number as u32).await;
                    }
                    return Ok(snapshot);
                }
                let base = format!("repos/{slug}/actions/runs/{number}");
                let run = client.get(&base).await?.context("run unavailable")?;
                let mut snapshot = Snapshot {
                    head: sha(&run["head_sha"])?,
                    ..Default::default()
                };
                if run["status"] != "completed" {
                    return Ok(snapshot);
                }
                let state = match run["conclusion"].as_str().context("no run conclusion")? {
                    "success" | "neutral" => "green",
                    "skipped" => "skipped",
                    "cancelled" => "cancelled",
                    "action_required" => "approval",
                    _ => "red",
                };
                snapshot.verdict = Some(state);
                if matches!(state, "red" | "cancelled") {
                    let (jobs, _) = client
                        .list(&format!("{base}/jobs?filter=latest&"), "jobs")
                        .await?;
                    for job in jobs {
                        if matches!(
                            job["conclusion"].as_str(),
                            Some("failure" | "timed_out" | "cancelled" | "startup_failure")
                        ) {
                            snapshot.jobs.push((
                                job["name"].as_str().unwrap_or("CI").into(),
                                job_link(job["html_url"].as_str(), slug, job["id"].as_u64()),
                            ));
                        }
                    }
                }
                Ok(snapshot)
            }
            Forge::Gitlab(_) => {
                let target = self.clone();
                tokio::task::spawn_blocking(move || {
                    gitlab(&target, |endpoint| glab(&target.repo, endpoint))
                })
                .await?
            }
        }
    }
}

fn command(repo: &Repository, args: &[&str]) -> std::process::Command {
    let mut command = crate::api::git_ops::glab_command(&repo.path);
    command.args(args).args(["--hostname", repo.host()]);
    command
}

pub(super) fn authenticated(repo: &Repository) -> bool {
    let mut cmd = command(repo, &["auth", "status"]);
    matches!(run_bounded_output(&mut cmd, &[], Duration::from_secs(6)),
             Ok(BoundedOutput::Exited(out)) if out.status.success())
}

fn glab(repo: &Repository, endpoint: &str) -> anyhow::Result<Value> {
    let mut command = command(repo, &["api", "--method", "GET", endpoint]);
    match run_bounded_output(&mut command, &[], Duration::from_secs(10))? {
        BoundedOutput::Exited(out) if out.status.success() => {
            Ok(serde_json::from_slice(&out.stdout)?)
        }
        _ => bail!("GitLab read unavailable"),
    }
}

pub(super) fn gitlab(
    target: &Target,
    mut get: impl FnMut(&str) -> anyhow::Result<Value>,
) -> anyhow::Result<Snapshot> {
    let repo = &target.repo.slug;
    let base = format!("projects/{}", repo.replace('/', "%2F"));
    let number = target.number;
    let mut seen = Snapshot::default();
    let pipeline = if target.kind == "pr" {
        let mr = format!("{base}/merge_requests/{number}");
        let mut request = get(&mr)?;
        seen.head = sha(&request["sha"])?;
        match request["state"].as_str() {
            Some("opened") => {}
            Some("merged") => seen.closed = Some("merged"),
            Some("closed") => seen.closed = Some("closed"),
            _ => bail!("unknown merge request state"),
        }
        if seen.closed.is_some() {
            return Ok(seen);
        }
        if let Ok(Value::Array(rows)) = get(&format!(
            "{mr}/notes?sort=desc&order_by=created_at&per_page=100"
        )) {
            // Exclude system notes for label and pipeline changes. Never copy review prose.
            let latest = rows
                .iter()
                .filter(|n| n["system"] == false)
                .filter_map(|n| n["id"].as_u64())
                .max();
            if latest.is_some() || rows.len() < 100 {
                seen.review = Some(latest.unwrap_or(0).to_string());
            }
        }
        let pipeline = request["head_pipeline"].take();
        if pipeline.is_null()
            || pipeline["sha"] != seen.head
            || !request["project_id"].is_u64()
            || pipeline["project_id"] != request["project_id"]
        {
            return Ok(seen);
        }
        pipeline
    } else {
        let pipeline = get(&format!("{base}/pipelines/{number}"))?;
        seen.head = sha(&pipeline["sha"])?;
        pipeline
    };
    seen.verdict = match pipeline["status"].as_str() {
        Some("success") => Some("green"),
        Some("failed") => Some("red"),
        Some("canceled") => Some("cancelled"),
        Some("skipped") => Some("skipped"),
        Some(
            "created"
            | "waiting_for_resource"
            | "preparing"
            | "pending"
            | "running"
            | "manual"
            | "scheduled",
        ) => None,
        _ => bail!("unknown pipeline state"),
    };
    if matches!(seen.verdict, Some("red" | "cancelled")) {
        let id = pipeline["id"].as_u64().context("missing pipeline id")?;
        for page in 1..=super::super::MAX_PAGES {
            let jobs = get(&format!(
                "{base}/pipelines/{id}/jobs?per_page=100&page={page}"
            ))?;
            let jobs = jobs.as_array().context("invalid jobs")?;
            for job in jobs {
                if matches!(job["status"].as_str(), Some("failed" | "canceled")) {
                    let url = job["id"]
                        .as_u64()
                        .map(|id| format!("https://{}/{repo}/-/jobs/{id}", target.repo.host()));
                    seen.jobs
                        .push((job["name"].as_str().unwrap_or("CI").into(), url));
                }
            }
            if jobs.len() < 100 {
                return Ok(seen);
            }
        }
        bail!("incomplete jobs");
    }
    Ok(seen)
}

#[cfg(all(test, feature = "full-tests"))]
#[test]
fn auth_and_api_use_the_same_private_host_without_global_credentials() {
    let repo = Repository {
        project: "project".into(),
        forge: Forge::Gitlab("code.example.test:8443".into()),
        slug: "group/repo".into(),
        path: std::env::temp_dir(),
    };
    for args in [
        &["auth", "status"][..],
        &["api", "--method", "GET", "projects/group%2Frepo"],
    ] {
        let cmd = command(&repo, args);
        let flags = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        assert_eq!(
            &flags[args.len()..],
            &["--hostname", "code.example.test:8443"]
        );
        assert!(cmd.get_envs().all(|(key, value)| {
            !matches!(
                key.to_str(),
                Some("GITLAB_TOKEN" | "GITLAB_HOST" | "OAUTH_TOKEN" | "CI_JOB_TOKEN")
            ) || value.is_none()
        }));
    }
}
