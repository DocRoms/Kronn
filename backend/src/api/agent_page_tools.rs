//! Native Page tools. Like the MCP bridge, they reach only project-less Pages
//! and the current project's Pages.
use super::*;
use crate::api::live_pages;
use crate::models::{
    CreateLivePageDataset, CreateLivePageRequest, LivePageFileChange, UpdateLivePageHtmlRequest,
    UpdateLivePageRequest,
};
use axum::{extract::Path, extract::Query, extract::State, Json};

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_page_tests.rs"]
mod tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_page_bench.rs"]
mod bench;

/// Said where a model writes the HTML: an agent that skips tool_manual otherwise
/// hardcodes the rows it has just stored.
macro_rules! dataset_view {
    () => {
        "Show a dataset by reading window.KronnPageData.datasets.<name>.current (snapshot, collection) or .points (time_series), or the kronn:page-data event (same object in detail); never copy its rows into the HTML."
    };
}

pub(super) fn declarations() -> Vec<Value> {
    let dataset = json!({
        "name": {"type":"string"},
        "kind": {"type":"string","enum":["snapshot","time_series","collection"]},
        "initial": {}, "schema": {},
        "max_points": {"type":"integer"}, "max_age_days": {"type":"integer"}
    });
    let selector = json!({"type":"string","description":"Id or slug from page_list."});
    let mut add_dataset = dataset.clone();
    add_dataset["page_id"] = selector.clone();
    [
        ("page_list", "List shared Artifacts. For a complex brief, offer one summary Artifact. Check project and purpose with page_get. Write only with permission. Reuse a matching destination for PublishPageData.", json!({}), json!([])),
        ("page_get", "Read before editing or linking: current HTML revision, files, datasets, retained points, workflows, discussions. path: one text file.", json!({"page_id":selector,"path":{"type":"string"}}), json!(["page_id"])),
        ("page_create", "Call page_list first. Create a sandboxed HTML Artifact with permission. Use its id in PublishPageData. HTTP(S) links need target=\"_blank\" for Kronn's relay. See tool_manual for data and actions.", json!({
            "title":{"type":"string","description":"Title, 1-200 chars."},
            "slug":{"type":"string","description":"Optional ASCII slug."},
            "project_id":{"type":"string","description":"Default: the current scope."},
            "discussion_id":{"type":"string","description":"Default: the current room."},
            "html":{"type":"string","description":concat!("Complete HTML. ", dataset_view!())},
            "media":{"type":"boolean"},
            "datasets":{"type":"array","description":"For a standalone summary always send an empty array []. Declare named datasets only for data updates via PublishPageData.","items":{"type":"object","properties":dataset,"required":["name","kind"]}}
        }), json!(["title","html","datasets"])),
        ("page_update_html", "page_get first. New revision; datasets and history stay. Whole html, or files for a part. slug renames. HTTP(S) links need target=\"_blank\" for Kronn's relay. Read tool_manual.", json!({"page_id":selector,"html":{"type":"string","description":dataset_view!()},"files":{"type":"array","items":{"type":"object"}},"media":{"type":"boolean"},"split":{"type":"string"},"base_revision_id":{"type":"string"},"slug":{"type":"string"}}), json!(["page_id"])),
        ("page_add_dataset", concat!("Attach a dataset so PublishPageData can write to it. Idempotent on name+kind; reusing a name with another kind conflicts. ", dataset_view!()), add_dataset, json!(["page_id","name","kind"]))
    ].into_iter().map(|(name,description,properties,required)| json!({"type":"function","function":{"name":name,"description":description,"parameters":{"type":"object","properties":properties,"required":required}}})).collect()
}

/// A model may send a dataset's `initial` or `schema` as the JSON text of an
/// object or array; stored as such, the Artifact would receive a string.
fn unwrap_dataset_json_text(dataset: &mut Value) {
    for field in ["initial", "schema"] {
        let parsed = match dataset.get(field) {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text)
                .ok()
                .filter(|value| value.is_object() || value.is_array()),
            _ => None,
        };
        if let Some(parsed) = parsed {
            dataset[field] = parsed;
        }
    }
}

fn page_selector(arguments: &Value) -> Result<String, &'static str> {
    arguments
        .get("page_id")
        .filter(|value| !value.is_null() && **value != "")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or("page_id is required; use page_list")
}

#[derive(Default)]
struct PageEdit {
    html: Option<String>,
    files: Vec<LivePageFileChange>,
    base: Option<String>,
    slug: Option<String>,
    media: Option<bool>,
}

/// What a `page_update_html` call asks, refused as a whole when one part is invalid so a
/// rename never lands alone.
fn page_edit(arguments: &Value) -> Result<PageEdit, String> {
    page_edit_of(arguments).map_err(str::to_string)?;
    let files = match arguments.get("files") {
        None | Some(Value::Null) => Vec::new(),
        Some(files) => serde_json::from_value(files.clone())
            .map_err(|error| format!("page_update_html: 'files': {error}"))?,
    };
    let text = |name: &str| arguments[name].as_str().map(str::to_string);
    let media = match arguments.get("media") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(media)) => Some(*media),
        Some(_) => return Err("page_update_html: 'media' is true or false".into()),
    };
    let edit = PageEdit {
        media,
        html: text("html"),
        files,
        base: text("base_revision_id"),
        slug: text("slug"),
    };
    if edit.html.is_none() && edit.files.is_empty() && edit.slug.is_none() && media.is_none() {
        return Err("page_update_html: missing 'html' or 'files' (or 'slug' to rename)".into());
    }
    Ok(edit)
}

fn page_edit_of(arguments: &Value) -> Result<(), &'static str> {
    if !matches!(
        arguments.get("slug"),
        None | Some(Value::Null | Value::String(_))
    ) {
        return Err("page_update_html: 'slug' must be a string");
    }
    match arguments.get("html") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(html)) if html.len() > live_pages::PAGE_HTML_SAFETY_BYTES => {
            Err("page_update_html: 'html' exceeds the 24 MiB safety guard")
        }
        Some(Value::String(html)) if !html.trim().is_empty() => Ok(()),
        Some(_) => Err("page_update_html: missing required 'html'"),
    }
}

const OUT_OF_SCOPE: &str = "Artifact is not available in this scope; use page_list";

impl KronnToolExecutor {
    async fn split_page(&self, call: &ToolCall, id: String, scope: Option<String>) -> ToolOutcome {
        let text = |name: &str| call.arguments[name].as_str();
        let alone = call.arguments.as_object().is_some_and(|given| {
            given.iter().all(|(name, value)| {
                value.is_null()
                    || matches!(
                        name.as_str(),
                        "page_id" | "id" | "split" | "base_revision_id"
                    )
            })
        });
        let (apply, data) = match text("split") {
            Some("apply") if alone => (true, false),
            Some("apply_data") if alone => (true, true),
            Some("preview") if alone => (false, false),
            _ => {
                return fail(
                    call,
                    "page_update_html: 'split' is 'preview', 'apply' or 'apply_data', alone in its call",
                )
            }
        };
        let id = match self.page_in_scope(id, scope).await {
            Ok(id) => id,
            Err(error) => return fail(call, error),
        };
        let request = crate::models::SplitLivePageRequest {
            apply,
            data: Some(data),
            seen: text("base_revision_id").map(str::to_string),
            created_by_agent: self
                .actor_type
                .as_ref()
                .map(crate::db::discussions::format_agent_type),
        };
        let Json(response) =
            live_pages::split(State(self.state.clone()), Path(id), Json(request)).await;
        unwrap_api_noticed(call, response)
    }

    /// The text of one file of a page.
    async fn page_file(&self, call: &ToolCall, id: String) -> ToolOutcome {
        use crate::db::page_files::{self, Found};
        let path = call.arguments["path"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let asked = path.clone();
        let read = self
            .state
            .db
            .with_read_conn(move |conn| {
                let found = page_files::find(conn, &id, None, &path)?;
                Ok(match found {
                    None => None,
                    Some(Found::Index(html)) => Some(html),
                    Some(Found::File(file)) => Some(page_files::text_of(
                        &crate::core::asset_store::root()?,
                        &file,
                    )?),
                })
            })
            .await;
        match read {
            Ok(Some(content)) => ok(call, json!({"path": asked, "content": content})),
            Ok(None) => fail(call, format!("No file '{asked}' in this Artifact")),
            Err(error) => fail(call, error.to_string()),
        }
    }

    /// The canonical id of a Page this executor may read and write.
    async fn page_in_scope(
        &self,
        selector: String,
        scope: Option<String>,
    ) -> Result<String, String> {
        use rusqlite::OptionalExtension;
        let full = self.full_access().await;
        let found = self
            .state
            .db
            .with_read_conn(move |conn| {
                // Same resolution as the page handlers, so a renamed page's old
                // slug is checked as the page it opens.
                let Some(id) = crate::db::live_pages::resolve_live_page_id(conn, &selector)? else {
                    return Ok(None);
                };
                Ok(conn
                    .query_row(
                        "SELECT id, project_id FROM live_pages WHERE id = ?1",
                        [&id],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                    )
                    .optional()?)
            })
            .await
            .map_err(|error| format!("Unable to load Artifact: {error}"))?;
        match found {
            Some((id, project))
                if project_is_in_scope(project.as_deref(), scope.as_deref(), full) =>
            {
                Ok(id)
            }
            _ => Err(OUT_OF_SCOPE.into()),
        }
    }

    /// Workflow and discussion links of other projects stay hidden.
    async fn scoped_links(&self, detail: &mut Value, scope: Option<String>) {
        let full = self.full_access().await;
        let workflows: Vec<String> = detail["workflows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|link| link["id"].as_str().map(str::to_owned))
            .collect();
        let discussions: Vec<String> = detail["discussions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|link| link["discussion_id"].as_str().map(str::to_owned))
            .collect();
        let own = self.disc_id.clone();
        let visible = self
            .state
            .db
            .with_read_conn(move |conn| {
                let project_of = |sql: &str, id: &str| -> rusqlite::Result<Option<String>> {
                    conn.query_row(sql, [id], |row| row.get(0))
                };
                let mut keep = std::collections::HashSet::new();
                for id in workflows {
                    let project = project_of("SELECT project_id FROM workflows WHERE id = ?1", &id)
                        .unwrap_or(Some(String::new()));
                    if project_is_in_scope(project.as_deref(), scope.as_deref(), full) {
                        keep.insert(id);
                    }
                }
                for id in discussions {
                    let project =
                        project_of("SELECT project_id FROM discussions WHERE id = ?1", &id)
                            .ok()
                            .flatten();
                    // A project-less discussion stays private to itself.
                    if own.as_deref() == Some(id.as_str())
                        || (project.is_some() && project == scope)
                    {
                        keep.insert(id);
                    }
                }
                Ok(keep)
            })
            .await
            .unwrap_or_default();
        for (field, key) in [("workflows", "id"), ("discussions", "discussion_id")] {
            if let Some(links) = detail[field].as_array_mut() {
                links.retain(|link| link[key].as_str().is_some_and(|id| visible.contains(id)));
            }
        }
    }

    pub(super) async fn execute_page_tool(&self, call: &ToolCall) -> ToolOutcome {
        let state = State(self.state.clone());
        let scope = self.effective_project_id().await;
        let full = self.full_access().await;
        match call.name.as_str() {
            "page_list" => {
                let Json(response) =
                    live_pages::list(state, Query(live_pages::ListLivePagesQuery::default())).await;
                let in_scope = |page: &crate::models::LivePage| {
                    project_is_in_scope(page.project_id.as_deref(), scope.as_deref(), full)
                };
                let data = response.data.map(|pages| pages.into_iter().filter(in_scope).map(|page| json!({
                    "id":page.id,"title":page.title,"slug":page.slug,"project_id":page.project_id,
                    "data_revision":page.data_revision,"updated_at":page.updated_at,
                    "last_published_at":page.last_published_at,"pinned":page.pinned,"archived":page.archived
                })).collect::<Vec<_>>());
                unwrap_api(call, response.success, data, response.error)
            }
            "page_create" => {
                // Match the bridge's closed body: source_message_id and actor
                // overrides are not part of this authoring contract.
                if !call.arguments["datasets"].is_array() {
                    return fail(call, "page_create: datasets must be an array");
                }
                let mut body = json!({});
                for field in [
                    "title",
                    "html",
                    "datasets",
                    "slug",
                    "project_id",
                    "discussion_id",
                    "media",
                ] {
                    if let Some(value) = call.arguments.get(field) {
                        body[field] = value.clone();
                    }
                }
                if body["discussion_id"].is_null() || body["discussion_id"] == "" {
                    body["discussion_id"] = json!(self.disc_id);
                } else if body["discussion_id"].as_str() != self.disc_id.as_deref() {
                    return fail(
                        call,
                        "page_create: discussion_id must be the current discussion",
                    );
                }
                match body.get("project_id") {
                    None => body["project_id"] = json!(scope),
                    Some(Value::Null) => {}
                    Some(project) => {
                        if !project.as_str().is_some_and(|project| {
                            project_is_in_scope(Some(project), scope.as_deref(), full)
                        }) {
                            return fail(call, "page_create: project_id is outside this scope");
                        }
                    }
                }
                if let Some(datasets) = body["datasets"].as_array_mut() {
                    datasets.iter_mut().for_each(unwrap_dataset_json_text);
                }
                body["created_by_agent"] = json!(self
                    .actor_type
                    .as_ref()
                    .map(crate::db::discussions::format_agent_type));
                let request: CreateLivePageRequest = match serde_json::from_value(body) {
                    Ok(request) => request,
                    Err(error) => return fail(call, format!("Invalid Artifact: {error}")),
                };
                let Json(response) = live_pages::create(state, None, Json(request)).await;
                unwrap_api_noticed(call, response)
            }
            "page_get" | "page_update_html" | "page_add_dataset" => {
                let id = match page_selector(&call.arguments) {
                    Ok(id) => id,
                    Err(error) => return fail(call, error),
                };
                if call.name == "page_update_html" && !call.arguments["split"].is_null() {
                    return self.split_page(call, id, scope).await;
                }
                // Every argument is checked before the first write.
                let edit = if call.name == "page_update_html" {
                    match page_edit(&call.arguments) {
                        Ok(edit) => Some(edit),
                        Err(error) => return fail(call, error),
                    }
                } else {
                    None
                };
                let id = match self.page_in_scope(id, scope.clone()).await {
                    Ok(id) => id,
                    Err(error) => return fail(call, error),
                };
                match call.name.as_str() {
                    "page_get" if call.arguments["path"].is_string() => {
                        self.page_file(call, id).await
                    }
                    "page_get" => {
                        let Json(response) = live_pages::get(state.clone(), Path(id.clone())).await;
                        let mut detail = match (response.success, response.data) {
                            (true, Some(detail)) => json!(detail),
                            _ => {
                                return fail(
                                    call,
                                    response
                                        .error
                                        .unwrap_or_else(|| "Artifact not found".into()),
                                )
                            }
                        };
                        let Json(workflows) =
                            live_pages::workflows(state.clone(), Path(id.clone())).await;
                        if !workflows.success {
                            return fail(
                                call,
                                workflows
                                    .error
                                    .unwrap_or_else(|| "Unable to load Artifact workflows".into()),
                            );
                        }
                        let trusts_page = id.clone();
                        let Json(discussions) =
                            live_pages::discussions(state.clone(), Path(id)).await;
                        if !discussions.success {
                            return fail(
                                call,
                                discussions.error.unwrap_or_else(|| {
                                    "Unable to load Artifact discussions".into()
                                }),
                            );
                        }
                        detail["workflows"] = json!(workflows.data.unwrap_or_default());
                        detail["discussions"] = json!(discussions.data.unwrap_or_default());
                        // Read-only for agents: which actions a human lets run without a card.
                        match state
                            .db
                            .with_conn(move |conn| {
                                crate::db::live_page_action_trusts::summary_for_page(
                                    conn,
                                    &trusts_page,
                                )
                            })
                            .await
                        {
                            Ok(trusted) => detail["trusted_actions"] = trusted,
                            Err(error) => return fail(call, error.to_string()),
                        }
                        self.scoped_links(&mut detail, scope).await;
                        ok(call, detail)
                    }
                    "page_update_html" => {
                        let PageEdit {
                            html,
                            files,
                            base,
                            slug,
                            media,
                        } = edit.unwrap_or_default();
                        let mut renamed = None;
                        if let Some(slug) = slug {
                            let Json(response) = live_pages::update(
                                state.clone(),
                                Path(id.clone()),
                                Json(UpdateLivePageRequest {
                                    title: None,
                                    slug: Some(slug),
                                    pinned: None,
                                    archived: None,
                                }),
                            )
                            .await;
                            match (response.success, response.data) {
                                (true, Some(detail)) => renamed = Some(detail),
                                _ => {
                                    return fail(
                                        call,
                                        response
                                            .error
                                            .unwrap_or_else(|| "Artifact not found".into()),
                                    )
                                }
                            }
                        }
                        if html.is_none() && files.is_empty() && media.is_none() {
                            return ok(
                                call,
                                json!(renamed.map(|detail| json!({
                                    "id":detail.page.id,"title":detail.page.title,
                                    "slug":detail.page.slug,"slug_aliases":detail.slug_aliases,
                                    "project_id":detail.page.project_id,
                                    "updated_at":detail.page.updated_at,
                                }))),
                            );
                        }
                        let Json(response) = live_pages::update_html(
                            state,
                            Path(id.clone()),
                            Json(UpdateLivePageHtmlRequest {
                                html,
                                files,
                                from_revision_id: None,
                                media,
                                created_by_agent: self
                                    .actor_type
                                    .as_ref()
                                    .map(crate::db::discussions::format_agent_type),
                                base_revision_id: base,
                            }),
                        )
                        .await;
                        match (&renamed, response.success) {
                            (Some(detail), false) => fail(
                                call,
                                format!(
                                    "page_update_html: page '{}' was already renamed to slug '{}', but the HTML revision failed: {}",
                                    detail.page.id,
                                    detail.page.slug,
                                    response.error.unwrap_or_default()
                                ),
                            ),
                            _ => unwrap_api_noticed(call, response),
                        }
                    }
                    _ => {
                        let mut arguments = call.arguments.clone();
                        unwrap_dataset_json_text(&mut arguments);
                        let dataset: CreateLivePageDataset = match serde_json::from_value(arguments)
                        {
                            Ok(dataset) => dataset,
                            Err(error) => {
                                return fail(call, format!("Invalid Artifact dataset: {error}"))
                            }
                        };
                        let Json(response) =
                            live_pages::add_dataset(state, Path(id), Json(dataset)).await;
                        unwrap_api_noticed(call, response)
                    }
                }
            }
            _ => fail(call, "Unknown Artifact tool"),
        }
    }
}

// Keep both HTML manuals in sync with the Workflow Architect's handoff.
macro_rules! artifact_manual {
    ($body:literal) => {
        concat!(
            "Interactive Artifacts share one save across viewers and revisions. At startup await kronn.save.get(): {ok:true, value, version}, value null if empty. If ok is false, show error.message and do not overwrite the save. Include your own version in the JSON. Await kronn.save.set(value, {ifVersion: version}) before leaving (1 MB of UTF-8 JSON unless Settings › System › Disk says otherwise): conflict means somebody saved meanwhile, read again. Without ifVersion the last write wins. kronn.save.clear() starts over. Never store secrets here.\n\nwindow.kronn is there before the page's first script. Every call resolves to {ok:true, value} or {ok:false, error:{code, message}} and never rejects: kronn.on('data', fn) for the datasets, now and at each change; from a click, kronn.data.refresh(name) runs the workflow that fills one; kronn.gates.decide(runId, decision, comment) decides a Gate. Kronn asks the person first; they can tick « Do not ask again » on its card, for workflows that run no agent, those they call included. An edit asks again. Only a person gives or withdraws it. An exported page opens outside Kronn with kronn.available false and every call refused with kronn_unavailable: show what it can without Kronn.\n\n",
            r##"For initial and dynamic HTTP(S) links, Kronn's relay requires `target="_blank"`. Prefer `rel="noopener noreferrer"`. Preserve query parameters and fragments. Example: `<a href="https://example.org/report?lang=en#page=12" target="_blank" rel="noopener noreferrer">View report</a>`. Recognized same-origin Kronn routes may open in the current tab. Keep local buttons and section links inside the Artifact. Use `<a href="#details">Details</a>` for a section with `id="details"`, without `target`."##,
            "\n\n",
            $body
        )
    };
}

pub(super) const CREATE_MANUAL: &str = artifact_manual!("Before composing, read the workflow guide: tool_manual({tool: \"workflow-architect\"}), then the sections you need. Artifact HTML is a complete self-contained document rendered without network access. Declare snapshot, time_series or collection datasets; an empty array creates standalone HTML. initial values support mock design; max_points and max_age_days bound retention. Missing project/discussion bindings inherit the current scope; explicit bindings follow the MCP contract. Artifacts are shared destinations. Use the returned id in PublishPageData.page_publish.page_id. Read data from window.KronnPageData and the kronn:page-data CustomEvent, whose detail is the same object: each declared dataset is `datasets.<name>`: `current` holds a snapshot or collection value, `points` the time-series observations as `{observed_at, value}`. Inline action buttons follow the page_update_html manual.");

pub(super) const UPDATE_MANUAL: &str = artifact_manual!("Replace the whole HTML document with html, or change a part with files; datasets and publication history survive. files is a list, applied all together or not at all, in one new revision. Each entry has a path and exactly one of: content (the whole text), replace ([{old, new}], each old found exactly once in the present text), asset_id (a file of the library of the Artifact's project or of General: pictures, sounds, fonts, models), delete: true. Example: {page_id, base_revision_id, files: [{path: \"index.html\", replace: [{old: \"<h1>One</h1>\", new: \"<h1>Two</h1>\"}]}, {path: \"css/style.css\", content: \"h1{color:navy}\"}, {path: \"img/wall.webp\", asset_id: \"<library id>\"}]}. Files not named are kept, also when you send html alone. index.html is the page itself and the only HTML file. split: \"preview\" says what is heavy in an old single-file Artifact (styles, scripts, pictures in base64) and split: \"apply\" moves the HTML's to files, in a new revision that looks the same, with the preview's `seen` as base_revision_id; \"apply_data\" moves those of its datasets too, which has no way back: first check that the page's code uses them only as the src of a picture, a sound or a video; alone in its call. media: true lets the Artifact play video and sound, from its files or from data: URIs; it stays so until media: false, and the person sees it. Ask for it only when something plays. Prefer replace to sending a long text again. base_revision_id is current_revision_id of page_get: the save is refused if someone saved since. page_get({page_id, path}) reads one text file. Keep stable data-action-id and data-kronn-action references across revisions to preserve launch history. An inline action pairs a visible data-kronn-action=\"stable-ref\" element with an inert <script type=\"application/kronn-action\" data-action-id=\"stable-ref\"> JSON block. References are 1–256 URL-safe [A-Za-z0-9._~-] characters. JSON: {kind,target_id,project_id?,values?}; kind is quick_prompt, quick_api, quick_exec or workflow. Discover real target ids first. Artifact values may use provenance dynamic_binding and source_ref <page.title>, <page.dataset.summary.owner> or <page.dataset.tickets.find(key).id>. data-kronn-bindings is a JSON selector map keyed by variable name, one button per row sharing one block. A user_input value with source_ref starts from the row and stays editable. Never embed secrets or resolved environment values. The sandbox emits intentions; only the native card's explicit human launch executes them. Style data-kronn-action-state (launching, running, succeeded, failed, preflight_failed); data-kronn-action-launch identifies the latest launch. A running row cannot launch twice; clicking it reopens its run. Other clicks offer a fresh attempt with prior history available. A Quick Prompt succeeds once its agent answers. To dress the native card, add one <script type=\"application/json\" kronn-action-skin> block of tokens (colours, radius, border-width, font) with optional light and dark overrides; Kronn drops any token that fails contrast and never lets the Page change a label or the Launch button.");
