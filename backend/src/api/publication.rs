//! KT-2353 — « Publier N PR »: what a room's task workers integrated, one
//! branch per repository, and the human's act that pushes each branch and opens
//! its pull request. The act is a human's only: it asks for the strong
//! confirmation and no bridge token reaches it. It does not re-check the
//! room's code grants (KT-2352): those bound what the room's workers may do;
//! publishing what they integrated is the human's own decision.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Mutex, OnceLock};

use axum::{
    extract::{Path, State},
    Json,
};

use crate::core::orchestration_messages::orchestrator_message;
use crate::core::room_lang::RoomLang;
use crate::core::scanner;
use crate::db::planning::RoomAwaitingMerge;
use crate::models::{
    ApiErrorCode, ApiResponse, PlanningActor, PlanningActorKind, PublicationRepository,
    PublicationTask, PublishRequest, PublishResult, RoomPublication,
};
use crate::AppState;

/// The message id prefix of the publication card Kronn posts in a room: the
/// card renders only on these, never on a fence an agent wrote.
pub const PUBLISH_CARD_PREFIX: &str = "kronn-publish:";

/// One repository's tasks, as the room's workers integrated them.
struct Group {
    project_id: String,
    project_name: String,
    /// `None` when the tasks cannot be placed in a repository (`problem` says why).
    repo: Option<PathBuf>,
    branch: String,
    tasks: Vec<RoomAwaitingMerge>,
    problem: Option<&'static str>,
}

fn git_text(repo: &FsPath, args: &[&str]) -> Option<String> {
    crate::core::lane_git::git_output(repo, args)
        .map(|out| String::from_utf8_lossy(&out).trim().to_string())
}

/// `N files changed, I insertions(+), D deletions(-)`, any part absent.
fn shortstat(text: &str) -> (u32, u32, u32) {
    let mut counts = (0, 0, 0);
    for part in text.split(',') {
        let mut words = part.split_whitespace();
        let (Some(number), Some(word)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(number) = number.parse::<u32>() else {
            continue;
        };
        if word.starts_with("file") {
            counts.0 = number;
        } else if word.starts_with("insertion") {
            counts.1 = number;
        } else if word.starts_with("deletion") {
            counts.2 = number;
        }
    }
    counts
}

/// What a room's publication stands for: each task at its integrated commit.
fn fingerprint(tasks: &[RoomAwaitingMerge]) -> String {
    use sha2::{Digest, Sha256};
    let mut parts: Vec<String> = tasks
        .iter()
        .map(|task| format!("{}@{}", task.task_id, task.sha))
        .collect();
    parts.sort();
    Sha256::digest(parts.join("\n").as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The number a request's address ends with (`…/pull/7`, `…/-/merge_requests/12`).
fn request_number(url: &str) -> Option<u32> {
    let (_, tail) = url
        .rsplit_once("/pull/")
        .or_else(|| url.rsplit_once("/merge_requests/"))?;
    tail.split(['/', '?', '#']).next()?.parse().ok()
}

/// What one group gives on the card, read from its repository.
fn describe(group: &Group) -> PublicationRepository {
    let mut described = PublicationRepository {
        project_id: group.project_id.clone(),
        project_name: group.project_name.clone(),
        branch: group.branch.clone(),
        base: None,
        commits_ahead: 0,
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        provider: "other".into(),
        pushed: false,
        tip: None,
        request_url: group
            .tasks
            .iter()
            .filter_map(|task| task.published_url.clone())
            .find(|url| url.starts_with("https://")),
        request_number: None,
        published: false,
        tasks: group
            .tasks
            .iter()
            .map(|task| PublicationTask {
                reference: task.reference.clone(),
                title: task.title.clone(),
            })
            .collect(),
        problem: group.problem.map(str::to_string),
    };
    let Some(repo) = group.repo.as_deref() else {
        return described;
    };
    let base_ref = crate::core::lane_git::default_branch_ref(repo);
    described.base = base_ref.as_deref().map(|full| {
        full.strip_prefix("refs/heads/")
            .or_else(|| full.strip_prefix("refs/remotes/origin/"))
            .unwrap_or(full)
            .to_string()
    });
    let head_ref = format!("refs/heads/{}", group.branch);
    let local_tip = git_text(repo, &["rev-parse", "--verify", "--quiet", &head_ref]);
    let remote_tip = git_text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{}", group.branch),
        ],
    );
    if let (Some(base_ref), Some(_)) = (&base_ref, &local_tip) {
        described.commits_ahead = git_text(
            repo,
            &["rev-list", "--count", &format!("{base_ref}..{head_ref}")],
        )
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
        (
            described.files_changed,
            described.insertions,
            described.deletions,
        ) = git_text(
            repo,
            &["diff", "--shortstat", &format!("{base_ref}...{head_ref}")],
        )
        .map(|text| shortstat(&text))
        .unwrap_or_default();
    }
    described.provider = match crate::api::git_ops::detect_provider(repo) {
        "github" => "github",
        "gitlab" => "gitlab",
        _ => "other",
    }
    .into();
    described.pushed = local_tip.is_some() && local_tip == remote_tip;
    described.request_number = described.request_url.as_deref().and_then(request_number);
    // A push with the project's token leaves origin's tracking ref behind: a
    // request counts at the tip it was recorded at, whatever that ref says.
    described.published = local_tip.is_some()
        && if described.provider == "other" {
            described.pushed
        } else {
            group.tasks.iter().any(|task| {
                task.published_url.is_some() && task.published_sha.as_ref() == local_tip.as_ref()
            })
        };
    // The branch must stand where one of the room's integrations left it:
    // a commit added since then is not what the workers delivered. A branch
    // another room's workers also integrate into reads as moved here: what
    // this room would push is not only its own work.
    // Every task it lists must be in it too: a task whose commit left the
    // branch would be published, then closed by the merge, without its work.
    let integrated = local_tip.as_ref().is_some_and(|tip| {
        group.tasks.iter().any(|task| &task.sha == tip)
            && group.tasks.iter().all(|task| {
                crate::core::lane_git::git_output(
                    repo,
                    &["merge-base", "--is-ancestor", &task.sha, tip],
                )
                .is_some()
            })
    });
    described.problem = described.problem.or(if local_tip.is_none() {
        Some("branch_missing".into())
    } else if described.base.is_none() {
        Some("no_default_branch".into())
    } else if described.base.as_deref() == Some(group.branch.as_str()) {
        Some("default_branch".into())
    } else if described.commits_ahead == 0 {
        Some("nothing_ahead".into())
    } else if !integrated {
        Some("branch_moved".into())
    } else if git_text(repo, &["remote", "get-url", "--push", "origin"])
        .is_none_or(|url| url.is_empty())
    {
        Some("no_origin".into())
    } else {
        None
    });
    described.tip = local_tip;
    described
}

/// The room's awaiting-merge tasks, grouped by repository and branch.
async fn groups(
    state: &AppState,
    discussion_id: &str,
) -> anyhow::Result<Option<(Vec<Group>, String)>> {
    let id = discussion_id.to_string();
    state
        .db
        .with_read_conn(move |conn| {
            if crate::db::discussions::get_discussion(conn, &id)?.is_none() {
                return Ok(None);
            }
            let tasks = crate::db::planning::room_awaiting_merge(conn, &id)?;
            let fingerprint = fingerprint(&tasks);
            let reaches = crate::db::orchestration::live_executions_of_room(conn, &id)?;
            // A live worker that cannot be placed may be working anywhere.
            let live_anywhere = reaches.iter().any(|reach| reach.project_id.is_none());
            let live: HashSet<String> = reaches
                .into_iter()
                .filter_map(|reach| reach.project_id)
                .collect();
            let mut grouped: BTreeMap<(Option<String>, String), Vec<RoomAwaitingMerge>> =
                BTreeMap::new();
            for task in tasks {
                grouped
                    .entry((task.project_id.clone(), task.branch.clone()))
                    .or_default()
                    .push(task);
            }
            let mut groups = Vec::with_capacity(grouped.len());
            for ((project_id, branch), tasks) in grouped {
                let project = match &project_id {
                    Some(project_id) => crate::db::projects::get_project(conn, project_id)?,
                    None => None,
                };
                let problem = match (&project_id, &project) {
                    (None, _) => Some("unplaced"),
                    (Some(_), None) => Some("project_missing"),
                    (Some(project_id), Some(_)) if live_anywhere || live.contains(project_id) => {
                        Some("worker_live")
                    }
                    _ => None,
                };
                groups.push(Group {
                    project_id: project_id.unwrap_or_default(),
                    project_name: project
                        .as_ref()
                        .map(|project| project.name.clone())
                        .unwrap_or_default(),
                    repo: project.map(|project| scanner::resolve_host_path(&project.path)),
                    branch,
                    tasks,
                    problem,
                });
            }
            Ok(Some((groups, fingerprint)))
        })
        .await
}

async fn describe_all(groups: Vec<Group>) -> Vec<(Group, PublicationRepository)> {
    tokio::task::spawn_blocking(move || {
        groups
            .into_iter()
            .map(|group| {
                let described = describe(&group);
                (group, described)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// GET /api/discussions/{id}/publication
pub async fn get_publication(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
) -> Json<ApiResponse<RoomPublication>> {
    match groups(&state, &discussion_id).await {
        Ok(Some((groups, fingerprint))) => Json(ApiResponse::ok(RoomPublication {
            discussion_id,
            repositories: describe_all(groups)
                .await
                .into_iter()
                .map(|(_, described)| described)
                .collect(),
            fingerprint,
        })),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "discussion not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

fn request_title(room_title: &str, tasks: &[RoomAwaitingMerge]) -> String {
    match tasks {
        [one] => format!("{} ({})", one.title, one.reference),
        _ => {
            let references: Vec<&str> = tasks.iter().map(|task| task.reference.as_str()).collect();
            format!("{room_title} ({})", references.join(", "))
        }
    }
}

fn request_body(room_title: &str, tasks: &[RoomAwaitingMerge]) -> String {
    let mut body = String::new();
    for task in tasks {
        body.push_str(&format!("- {} — {}\n", task.reference, task.title));
    }
    body.push_str(&format!(
        "\nIntegrated by Kronn task workers from the room « {room_title} », reviewed there before this request."
    ));
    body
}

fn result_of(
    group: &Group,
    outcome: &str,
    request_url: Option<String>,
    detail: String,
) -> PublishResult {
    PublishResult {
        project_id: group.project_id.clone(),
        project_name: group.project_name.clone(),
        branch: group.branch.clone(),
        outcome: outcome.to_string(),
        request_url: request_url.filter(|url| url.starts_with("https://")),
        detail,
    }
}

/// Push the commit the human read to its branch and open the branch's
/// request. Blocking (git, forge CLI). A failure is a code each screen words
/// in its language; the tool's own text, scrubbed, goes to the log only.
fn publish_one(
    group: &Group,
    described: &PublicationRepository,
    room_title: &str,
    draft: bool,
    github_env: &[(String, String)],
) -> PublishResult {
    let result = |outcome: &str, request_url: Option<String>, detail: String| {
        result_of(group, outcome, request_url, detail)
    };
    let (Some(repo), Some(base), Some(tip), None) = (
        group.repo.as_deref(),
        described.base.clone(),
        described.tip.as_deref(),
        described.problem.as_deref(),
    ) else {
        return result(
            "refused",
            None,
            described
                .problem
                .clone()
                .unwrap_or_else(|| "unplaced".into()),
        );
    };
    let failed = |code: &str, text: &str| {
        let detail = crate::api::git_ops::scrub_command_text(text, github_env);
        tracing::warn!(
            project = %group.project_name,
            branch = %group.branch,
            code,
            %detail,
            "publication failed"
        );
        result("failed", None, code.to_string())
    };
    match crate::api::git_ops::run_git_push_branch_at(repo, github_env, &group.branch, Some(tip)) {
        Ok(push) if push.success => {}
        Ok(push) => return failed("push_refused", &push.message),
        Err(error) => return failed("push_failed", &error),
    }
    match crate::api::git_ops::run_create_pr_for_branch(
        repo,
        &request_title(room_title, &group.tasks),
        &request_body(room_title, &group.tasks),
        &base,
        &group.branch,
        draft,
        github_env,
    ) {
        Ok(crate::api::git_ops::ForgeRequest::Opened(url)) => result("opened", url, base),
        Ok(crate::api::git_ops::ForgeRequest::AlreadyOpen(url)) => result(
            "already_open",
            url.or_else(|| described.request_url.clone()),
            base,
        ),
        // Pushed where the human can open the request: a code each screen words.
        Ok(crate::api::git_ops::ForgeRequest::Unsupported { .. }) => {
            result("pushed_only", None, "unsupported_forge".into())
        }
        Err(failure) => failed(failure.code(), failure.detail()),
    }
}

/// Why a repository failed, as the room reads it (the card words the same codes).
fn failure_reason(lang: RoomLang, code: &str) -> &'static str {
    match code {
        "push_refused" => lang.pick(
            "échec : le dépôt distant a refusé la branche, rien n'a été poussé",
            "failed: the remote turned the branch down, nothing was pushed", "falló: el repositorio remoto rechazó la rama, no se envió nada", "失败：远程仓库拒绝了该分支，未推送任何内容",
        ),
        "push_failed" => lang.pick(
            "échec : la branche n'a pas pu être poussée",
            "failed: the branch could not be pushed", "falló: no se pudo enviar la rama", "失败：无法推送该分支",
        ),
        "forge_cli_missing" => lang.pick(
            "branche poussée, mais gh (GitHub) ou glab (GitLab) n'est pas installé : aucune PR ouverte",
            "branch pushed, but gh (GitHub) or glab (GitLab) is not installed: no PR opened", "rama enviada, pero gh (GitHub) o glab (GitLab) no está instalado: no se abrió ninguna PR", "分支已推送，但未安装 gh（GitHub）或 glab（GitLab）：未创建 PR",
        ),
        "forge_refused" => lang.pick(
            "branche poussée, mais la forge a refusé la PR : vérifiez la connexion du compte et ses droits sur le dépôt",
            "branch pushed, but the forge refused the PR: check the account's connection and its permissions on the repository", "rama enviada, pero la forja rechazó la PR: comprueba la conexión de la cuenta y sus permisos sobre el repositorio", "分支已推送，但代码托管平台拒绝了该 PR：请检查账号的连接及其在该仓库上的权限",
        ),
        "forge_failed" => lang.pick(
            "branche poussée, mais la PR n'a pas pu être ouverte",
            "branch pushed, but the PR could not be opened", "rama enviada, pero no se pudo abrir la PR", "分支已推送，但无法创建 PR",
        ),
        _ => lang.pick(
            "échec : la publication s'est interrompue",
            "failed: the publication stopped", "falló: la publicación se interrumpió", "失败：发布已中断",
        ),
    }
}

/// Why a repository was not published, as the room reads it (the card words
/// the same codes).
fn refusal_reason(lang: RoomLang, code: &str) -> &'static str {
    match code {
        "unplaced" => lang.pick(
            "le dépôt où le worker a travaillé est introuvable",
            "the repository the worker worked in cannot be found",
            "no se encuentra el repositorio donde trabajó el worker",
            "找不到 worker 工作所在的仓库",
        ),
        "project_missing" => lang.pick(
            "ce projet n'existe plus",
            "this project no longer exists",
            "este proyecto ya no existe",
            "此项目已不存在",
        ),
        "worker_live" => lang.pick(
            "un worker de cette discussion travaille encore dans ce dépôt",
            "a worker of this discussion is still working in this repository",
            "un worker de esta discusión sigue trabajando en este repositorio",
            "此讨论的一个 worker 仍在此仓库中工作",
        ),
        "branch_missing" => lang.pick(
            "la branche n'existe plus dans ce dépôt",
            "the branch no longer exists in this repository",
            "la rama ya no existe en este repositorio",
            "此仓库中该分支已不存在",
        ),
        "no_default_branch" => lang.pick(
            "aucune branche par défaut n'est trouvée dans ce dépôt",
            "no default branch is found in this repository",
            "no se encuentra ninguna rama por defecto en este repositorio",
            "此仓库中找不到默认分支",
        ),
        "default_branch" => lang.pick(
            "c'est la branche par défaut du dépôt",
            "this is the repository's default branch",
            "es la rama por defecto del repositorio",
            "这是该仓库的默认分支",
        ),
        "nothing_ahead" => lang.pick(
            "rien de neuf par rapport à la branche par défaut",
            "nothing new compared with the default branch",
            "nada nuevo respecto a la rama por defecto",
            "与默认分支相比没有新内容",
        ),
        "branch_moved" => lang.pick(
            "la branche contient des commits qu'aucun worker de cette discussion n'a livrés",
            "the branch holds commits no worker of this discussion delivered",
            "la rama contiene commits que ningún worker de esta discusión entregó",
            "该分支包含此讨论中没有任何 worker 交付的提交",
        ),
        "no_origin" => lang.pick(
            "aucune destination Git « origin » pour ce dépôt",
            "this repository has no Git push destination named “origin”",
            "este repositorio no tiene ningún destino de envío Git llamado « origin »",
            "此仓库没有名为 “origin” 的 Git 推送目标",
        ),
        "not_listed" => lang.pick(
            "ce dépôt ne figure plus dans la publication, rechargez la carte",
            "this repository is no longer in the publication, reload the card",
            "este repositorio ya no figura en la publicación, recarga la tarjeta",
            "此仓库已不在发布列表中，请重新加载卡片",
        ),
        "tip_changed" => lang.pick(
            "la branche a changé depuis la lecture de la carte, rechargez-la",
            "the branch changed since the card was read, reload it",
            "la rama cambió desde que se leyó la tarjeta, recárgala",
            "自读取卡片以来该分支已更改，请重新加载卡片",
        ),
        _ => lang.pick(
            "rien n'a été poussé",
            "nothing was pushed",
            "no se envió nada",
            "未推送任何内容",
        ),
    }
}

fn result_line(lang: RoomLang, result: &PublishResult) -> String {
    let detail = result.detail.as_str();
    let what = match result.outcome.as_str() {
        "opened" => lang.pick(
            format!("PR ouverte vers `{detail}`"),
            format!("PR opened against `{detail}`"),
            format!("PR abierta hacia `{detail}`"),
            format!("已针对 `{detail}` 创建 PR"),
        ),
        "already_open" => lang.pick(
            format!("PR déjà ouverte vers `{detail}`"),
            format!("PR already open against `{detail}`"),
            format!("PR ya abierta hacia `{detail}`"),
            format!("针对 `{detail}` 的 PR 已存在"),
        ),
        "pushed_only" => lang
            .pick(
                "branche poussée ; la forge n'est ni GitHub ni GitLab, ouvrez la PR sur cette forge",
                "branch pushed; the forge is neither GitHub nor GitLab, open the PR there",
                "rama enviada; la forja no es GitHub ni GitLab, abre la PR en ella",
                "分支已推送；该代码托管平台既不是 GitHub 也不是 GitLab，请在该平台上创建 PR",
            )
            .to_string(),
        "refused" => format!(
            "{} ({})",
            lang.pick("non publiée", "not published", "no publicada", "未发布"),
            refusal_reason(lang, detail)
        ),
        _ => failure_reason(lang, detail).to_string(),
    };
    let link = result
        .request_url
        .as_deref()
        .map(|url| format!(" — {url}"))
        .unwrap_or_default();
    // A space before the colon is French typography only.
    let colon = lang.pick(" :", ":", ":", "：");
    let name = match result.project_name.as_str() {
        "" => lang.pick(
            "dépôt introuvable",
            "repository not found",
            "repositorio no encontrado",
            "找不到仓库",
        ),
        name => name,
    };
    format!("- **{name}** `{}`{colon} {what}{link}", result.branch)
}

/// The line above the card, as agents read it: « PR », as the card itself
/// says. The screen shows it in the reader's language (KT-2505).
fn card_heading(lang: RoomLang) -> &'static str {
    lang.pick(
        "Prêt à publier : une PR par dépôt",
        "Ready to publish: one PR per repository",
        "Listo para publicar: una PR por repositorio",
        "准备发布：每个仓库一个 PR",
    )
}

/// The rooms publishing now: one publication at a time per room.
fn publishing() -> &'static Mutex<HashSet<String>> {
    static PUBLISHING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    PUBLISHING.get_or_init(|| Mutex::new(HashSet::new()))
}

struct PublishingRoom(String);

impl PublishingRoom {
    fn take(room: &str) -> Option<Self> {
        let mut rooms = publishing()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        rooms
            .insert(room.to_string())
            .then(|| Self(room.to_string()))
    }
}

impl Drop for PublishingRoom {
    fn drop(&mut self) {
        publishing()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&self.0);
    }
}

async fn human(state: &AppState) -> String {
    state
        .config
        .read()
        .await
        .server
        .pseudo
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "human".into())
}

/// POST /api/discussions/{id}/publication/publish — human only (strong
/// confirmation, no bridge route). Each kept repository must be one the room's
/// publication lists now, at the tip the human read: the body names a choice,
/// never a branch or a commit to push.
pub async fn publish(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
    Json(request): Json<PublishRequest>,
) -> Json<ApiResponse<Vec<PublishResult>>> {
    if request.repositories.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "no repository to publish",
        ));
    }
    let Some(publishing) = PublishingRoom::take(&discussion_id) else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            "this room is already publishing",
        ));
    };
    // Detached: a client that leaves mid-way never frees the room while its
    // pushes still run; the lock goes with the task.
    match tokio::spawn(run_publication(state, discussion_id, request, publishing)).await {
        Ok(reply) => reply,
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("publication stopped: {error}"),
        )),
    }
}

async fn run_publication(
    state: AppState,
    discussion_id: String,
    request: PublishRequest,
    _publishing: PublishingRoom,
) -> Json<ApiResponse<Vec<PublishResult>>> {
    let groups = match groups(&state, &discussion_id).await {
        Ok(Some((groups, _))) => groups,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "discussion not found",
            ))
        }
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            ))
        }
    };
    let id = discussion_id.clone();
    let room = state
        .db
        .with_read_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
        .await
        .ok()
        .flatten();
    let (room_title, lang) = room
        .map(|room| (room.title, RoomLang::from_code(&room.language)))
        .unwrap_or_default();

    let described = describe_all(groups).await;
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    for target in &request.repositories {
        if !seen.insert((target.project_id.clone(), target.branch.clone())) {
            continue;
        }
        let Some((group, repository)) = described.iter().find(|(group, _)| {
            group.project_id == target.project_id && group.branch == target.branch
        }) else {
            results.push(PublishResult {
                project_id: target.project_id.clone(),
                project_name: String::new(),
                branch: target.branch.clone(),
                outcome: "refused".into(),
                request_url: None,
                detail: "not_listed".into(),
            });
            continue;
        };
        if repository.tip.as_deref() != Some(target.tip.as_str()) {
            results.push(result_of(group, "refused", None, "tip_changed".into()));
            continue;
        }
        let github_env =
            crate::core::github_connection::env_for_launch(Some(&group.project_id)).await;
        let published = {
            let (group, repository, title) = (
                Group {
                    project_id: group.project_id.clone(),
                    project_name: group.project_name.clone(),
                    repo: group.repo.clone(),
                    branch: group.branch.clone(),
                    tasks: group.tasks.clone(),
                    problem: group.problem,
                },
                repository.clone(),
                room_title.clone(),
            );
            let draft = request.draft;
            crate::core::child_env::spawn_blocking(move || {
                publish_one(&group, &repository, &title, draft, &github_env)
            })
            .await
        };
        let published = match published {
            Ok(published) => published,
            Err(error) => {
                tracing::warn!(%error, branch = %group.branch, "publication stopped");
                result_of(group, "failed", None, "stopped".into())
            }
        };
        if let Some(url) = published.request_url.clone() {
            let tasks: Vec<String> = group
                .tasks
                .iter()
                .map(|task| task.task_id.clone())
                .collect();
            let by = human(&state).await;
            let label = if repository.provider == "gitlab" {
                "MR"
            } else {
                "PR"
            }
            .to_string();
            let (branch, sha) = (group.branch.clone(), target.tip.clone());
            let recorded = state
                .db
                .with_conn(move |conn| {
                    let actor = PlanningActor {
                        kind: PlanningActorKind::Human,
                        id: Some(by),
                        session_id: None,
                        source_message_id: None,
                        token_declared: false,
                    };
                    for task in &tasks {
                        crate::db::planning::record_published_request(
                            conn, task, &label, &url, &branch, &sha, &actor,
                        )?;
                    }
                    Ok(())
                })
                .await;
            if let Err(error) = recorded {
                tracing::warn!(%error, "published request not recorded on its tasks");
            }
        }
        results.push(published);
    }

    let lines: Vec<String> = results
        .iter()
        .map(|result| result_line(lang, result))
        .collect();
    let content = format!("**Publication**\n\n{}", lines.join("\n"));
    let room = discussion_id.clone();
    let posted = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::insert_message(
                conn,
                &room,
                &orchestrator_message(format!("kronn-published:{}", uuid::Uuid::new_v4()), content),
            )?;
            Ok(())
        })
        .await;
    if let Err(error) = posted {
        tracing::warn!(%error, "publication result not posted in the room");
    }
    Json(ApiResponse::ok(results))
}

/// Post the « Publier N PR » card in the room, unless one already stands for
/// the same integrated state. Returns whether a card was posted.
pub(crate) fn post_publish_card(
    conn: &rusqlite::Connection,
    discussion_id: &str,
) -> anyhow::Result<bool> {
    let Some(room) = crate::db::discussions::get_discussion(conn, discussion_id)? else {
        return Ok(false);
    };
    let tasks = crate::db::planning::room_awaiting_merge(conn, discussion_id)?;
    if tasks.is_empty() {
        return Ok(false);
    }
    let id = format!(
        "{PUBLISH_CARD_PREFIX}{discussion_id}:{}",
        fingerprint(&tasks)
    );
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
        [&id],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(false);
    }
    let lang = RoomLang::from_code(&room.language);
    let content = format!(
        "**{}**\n\n```kronn-publish\n{}\n```",
        card_heading(lang),
        serde_json::json!({"version": 1, "discussion_id": discussion_id})
    );
    crate::db::discussions::insert_message(
        conn,
        discussion_id,
        &orchestrator_message(id, content),
    )?;
    Ok(true)
}

/// KT-2353 — the merge sweep's pass: every room with work awaiting its merge
/// and no live worker gets its card, whatever ended its last execution.
pub(crate) async fn offer_cards_to_idle_rooms(db: &crate::db::Database) {
    let offered = db
        .with_conn(|conn| {
            for room in crate::db::planning::rooms_with_awaiting_merge(conn)? {
                if crate::db::orchestration::live_executions_of_room(conn, &room)?.is_empty() {
                    post_publish_card(conn, &room)?;
                }
            }
            Ok(())
        })
        .await;
    if let Err(error) = offered {
        tracing::warn!(%error, "merge sweep could not offer publication cards");
    }
}

/// POST /api/discussions/{id}/publication/card — post the card now.
pub async fn request_card(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
) -> Json<ApiResponse<bool>> {
    match state
        .db
        .with_conn(move |conn| post_publish_card(conn, &discussion_id))
        .await
    {
        Ok(posted) => Json(ApiResponse::ok(posted)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

#[cfg(test)]
#[path = "publication_tests.rs"]
mod tests;
