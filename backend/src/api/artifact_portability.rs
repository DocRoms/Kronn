//! Artifact portability: a bounded, versioned graph of content and automation
//! definitions. Export and preview are read-only; import never starts a run.
mod import;
pub use import::{import, preview};
pub use import::{import_shipped_in_transaction, remap_shipped_workflow_actions};

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, bail, Context, Result};
use axum::{
    extract::{Path, State},
    Json,
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};

use crate::db::discussion_actions::{ActionFence, DiscussionActionKind};
use crate::{models::*, AppState};

pub const BUNDLE_KIND: &str = "kronn.artifact";
/// 2 adds bundled custom skills and workflow refs (KT-1446, KT-1448);
/// version 1 bundles still import. 3 adds the files of a page (KT-2521) and its
/// right to play media (KT-2062), and is written only when there are some: an older Kronn would drop them without a word.
pub const BUNDLE_VERSION: u32 = 3;
const VERSION_WITHOUT_FILES: u32 = 2;
pub const MIN_BUNDLE_VERSION: u32 = 1;
/// Holds a Page at its 24 MiB HTML guard plus its datasets (#252).
pub const MAX_BUNDLE_BYTES: usize = crate::core::repository_bundles::MAX_BUNDLE_BYTES;
const MAX_BUNDLE_ITEMS: usize = 512;

use ArtifactResourceKind as ResourceKind;

fn action_dependencies(html: &str) -> Result<Vec<(ResourceKind, String)>> {
    let mut seen = BTreeSet::new();
    let mut dependencies = Vec::new();
    for (reference, raw) in crate::db::live_page_actions::extract_page_action_blocks(html) {
        if !seen.insert(reference.clone()) {
            continue;
        }
        let action: ActionFence = serde_json::from_str(&raw)
            .with_context(|| format!("Invalid Artifact action {reference}"))?;
        let kind = match action.kind {
            DiscussionActionKind::Workflow => ResourceKind::Workflow,
            DiscussionActionKind::QuickPrompt => ResourceKind::QuickPrompt,
            DiscussionActionKind::QuickApi => ResourceKind::QuickApi,
            DiscussionActionKind::QuickExec => ResourceKind::QuickExec,
            DiscussionActionKind::Invalid => bail!("Invalid Artifact action {reference}"),
        };
        if action.target_id.trim().is_empty() {
            bail!("Missing target for Artifact action {reference}");
        }
        dependencies.push((kind, action.target_id));
    }
    Ok(dependencies)
}

/// The origins an exported Page needs: those its HTML spells out, plus those
/// it was imported with (content its scripts build at runtime).
fn export_embed_origins(conn: &Connection, page_id: &str, html: &str) -> Result<Vec<String>> {
    let stored: String = conn.query_row(
        "SELECT declared_embed_origins FROM live_pages WHERE id = ?1",
        [page_id],
        |row| row.get(0),
    )?;
    let stored: Vec<String> = serde_json::from_str(&stored).unwrap_or_default();
    let mut origins = crate::core::embed_origins::declared_origins(html);
    origins.extend(crate::core::embed_origins::normalize_declared(&stored));
    Ok(crate::core::embed_origins::normalize_declared(&origins))
}

/// The page with its datasets' contents: what a project resource file carries.
pub fn export_page(conn: &Connection, id: &str) -> Result<ArtifactBundlePage> {
    read_page(conn, id, true)
}

/// The page as an Artifact file carries it: its datasets keep their name,
/// kind, schema and limits, never their snapshot or points. Those are the
/// data the page published (API answers, names, links), not its definition.
pub(crate) fn export_bare_page(conn: &Connection, id: &str) -> Result<ArtifactBundlePage> {
    read_page(conn, id, false)
}

fn read_page(conn: &Connection, id: &str, with_data: bool) -> Result<ArtifactBundlePage> {
    let page_id = crate::db::live_pages::resolve_live_page_id(conn, id)?
        .ok_or_else(|| anyhow!("Artifact not found: {id}"))?;
    // Refuse oversized observations before hydrating the complete dataset graph.
    // Dataset definitions always travel; values only with the data.
    let estimated: Option<i64> = conn.query_row(
        "SELECT length(CAST(r.html AS BLOB)) +
            COALESCE((SELECT SUM(COALESCE(length(CAST(d.schema_json AS BLOB)), 0) + length(CAST(d.name AS BLOB)) + 80)
                FROM live_page_datasets d WHERE d.page_id = p.id), 0) + CASE WHEN ?2 THEN
            COALESCE((SELECT SUM(COALESCE(length(CAST(d.current_json AS BLOB)), 0))
                FROM live_page_datasets d WHERE d.page_id = p.id), 0) +
            COALESCE((SELECT SUM(length(CAST(pt.payload_json AS BLOB)) + length(CAST(COALESCE(pt.dedupe_key, '') AS BLOB)) + 80)
                FROM live_page_dataset_points pt JOIN live_page_datasets d ON d.id = pt.dataset_id
                WHERE d.page_id = p.id), 0) ELSE 0 END
         FROM live_pages p JOIN live_page_revisions r ON r.id = p.current_revision_id
         WHERE p.id = ?1", rusqlite::params![&page_id, with_data], |row| row.get(0)).optional()?;
    let weight: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM live_page_revision_files
         WHERE revision_id = (SELECT current_revision_id FROM live_pages WHERE id = ?1)",
        [&page_id],
        |row| row.get(0),
    )?;
    let estimated = estimated
        .map(|html_and_data| html_and_data + weight / 3 * 4)
        .ok_or_else(|| anyhow!("Artifact not found: {id}"))?;
    if estimated > MAX_BUNDLE_BYTES as i64 {
        bail!("Artifact exceeds the 64 MiB bundle limit");
    }
    // A bare page reads its dataset definitions only: no value, no point.
    let (page, revision, definitions) = if with_data {
        let detail = crate::db::live_pages::get_live_page(conn, &page_id)?
            .ok_or_else(|| anyhow!("Artifact not found: {id}"))?;
        let definitions = detail.datasets.into_iter().map(|view| view.dataset);
        (detail.page, detail.revision, definitions.collect())
    } else {
        crate::db::live_pages::get_live_page_definition(conn, &page_id)?
            .ok_or_else(|| anyhow!("Artifact not found: {id}"))?
    };
    let created_at = page.created_at;
    let mut datasets = Vec::with_capacity(definitions.len());
    for dataset in definitions {
        let points = if with_data && dataset.kind == LivePageDatasetKind::TimeSeries {
            let mut statement = conn.prepare(
                "SELECT observed_at, payload_json, dedupe_key FROM live_page_dataset_points
                 WHERE dataset_id = ?1 ORDER BY observed_at, rowid",
            )?;
            let rows = statement
                .query_map([&dataset.id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter()
                .map(|(observed_at, payload, dedupe_key)| {
                    Ok(ArtifactBundlePoint {
                        observed_at: chrono::DateTime::parse_from_rfc3339(&observed_at)?
                            .with_timezone(&Utc),
                        payload: serde_json::from_str(&payload)?,
                        dedupe_key,
                    })
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        datasets.push(ArtifactBundleDataset {
            name: dataset.name,
            kind: dataset.kind,
            has_current: with_data && dataset.current.is_some(),
            current: dataset
                .current
                .filter(|_| with_data)
                .unwrap_or(serde_json::Value::Null),
            schema: dataset.schema,
            max_points: dataset.max_points,
            max_age_days: dataset.max_age_days,
            // A bare dataset does not date the page's last publication.
            updated_at: if with_data {
                dataset.updated_at
            } else {
                created_at
            },
            points,
        });
    }
    let embed_origins = export_embed_origins(conn, &page.id, &revision.html)?;
    Ok(ArtifactBundlePage {
        id: page.id,
        title: page.title,
        slug: page.slug,
        embed_origins,
        html: revision.html,
        created_by_agent: revision.created_by_agent,
        datasets,
        files: crate::db::page_files::exported(&revision.files)?,
        media: revision.media,
    })
}

#[cfg(all(test, feature = "full-tests"))]
fn export_bundle(conn: &Connection, id: &str) -> Result<ArtifactBundle> {
    export_bundle_within(conn, id, &BTreeSet::new(), true, ARTIFACT_LIMITS)
}

/// One object the Artifact export reads (KT-2206).
enum Item {
    Page(ArtifactBundlePage),
    Workflow(Box<Workflow>),
    QuickPrompt(QuickPrompt),
    QuickApi(QuickApi),
    QuickExec(QuickExec),
    /// A custom skill, directive or profile: its name and text.
    Text(String, String),
}

fn graph_kind(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Artifact => "page",
        ResourceKind::Workflow => "workflow",
        ResourceKind::QuickPrompt => "quick_prompt",
        ResourceKind::QuickApi => "quick_api",
        ResourceKind::QuickExec => "quick_exec",
    }
}

/// The most an Artifact file holds, cited objects included (KT-2206).
pub const ARTIFACT_LIMITS: crate::core::export_graph::Limits = crate::core::export_graph::Limits {
    items: MAX_BUNDLE_ITEMS,
    bytes: MAX_BUNDLE_BYTES,
    items_error: "Artifact bundle exceeds 512 dependencies",
    bytes_error: "Artifact bundle exceeds 64 MiB",
    bound_roots: true,
};

/// KT-2206 — the bundle follows its typed dependencies first, then, when
/// `follow_cited`, every saved object a bundled text cites by id (but those
/// `excluded`), with what each one uses, transitively. A cited object that
/// cannot be read or would break a limit is left out with the reason.
///
/// The cited objects are held to `limits` (a test sets low ones; the route
/// always uses [`ARTIFACT_LIMITS`]).
pub fn export_bundle_within(
    conn: &Connection,
    id: &str,
    excluded: &BTreeSet<String>,
    follow_cited: bool,
    limits: crate::core::export_graph::Limits,
) -> Result<ArtifactBundle> {
    export_bundle_masked(conn, id, excluded, follow_cited, limits).map(|(bundle, _)| bundle)
}

/// [`export_bundle_within`], with what its masks took out (KT-2580).
pub(crate) fn export_bundle_masked(
    conn: &Connection,
    id: &str,
    excluded: &BTreeSet<String>,
    follow_cited: bool,
    limits: crate::core::export_graph::Limits,
) -> Result<(ArtifactBundle, crate::core::export_keep::Originals)> {
    use crate::core::export_graph::{admit_all, walk, Key, Loaded, Walk};
    use crate::core::export_report as report;
    let known = report::KnownIds::load(conn)?;
    let root_id = crate::db::live_pages::resolve_live_page_id(conn, id)?
        .ok_or_else(|| anyhow!("Artifact not found: {id}"))?;
    let mut roots = vec![("page", root_id.clone())];
    // Include all saved publishers of the exported root, including on_failure.
    // Referenced secondary Artifacts do not pull in unrelated incoming workflows.
    for workflow in crate::db::workflows::list_workflows(conn)? {
        let mut publishes_root = false;
        for publish in workflow
            .steps
            .iter()
            .chain(&workflow.on_failure)
            .filter_map(|step| step.page_publish.as_ref())
        {
            // A publisher may still name a slug the root was renamed from.
            if publish.page_id == root_id
                || crate::db::live_pages::resolve_live_page_id(conn, &publish.page_id)?.as_deref()
                    == Some(root_id.as_str())
            {
                publishes_root = true;
                break;
            }
        }
        if publishes_root {
            roots.push(("workflow", workflow.id));
        }
    }
    let mut load = |key: &Key| -> Result<Option<Loaded<Item>>> {
        let (kind, id) = (key.0, key.1.as_str());
        let loaded =
            |value: Item, id: String, typed: Vec<Key>, cited: Vec<Key>, size: usize| Loaded {
                value,
                ids: vec![id],
                typed,
                cited,
                offered: Vec::new(),
                items: 1,
                bytes: size,
                hidden: false,
            };
        Ok(Some(match kind {
            "page" => {
                let page = export_bare_page(conn, id)?;
                let typed = action_dependencies(&page.html)?
                    .into_iter()
                    .map(|(kind, id)| (graph_kind(kind), id))
                    .collect();
                let size = serde_json::to_vec(&page)?.len();
                let mut node = loaded(Item::Page(page.clone()), page.id, typed, Vec::new(), size);
                node.ids.push(page.slug);
                node
            }
            "workflow" => {
                let mut workflow = crate::db::workflows::get_workflow(conn, id)?
                    .ok_or_else(|| anyhow!("Missing workflow dependency: {id}"))?;
                super::workflows::canonicalize_exported_page_refs(
                    conn,
                    std::slice::from_mut(&mut workflow),
                )?;
                let size = serde_json::to_vec(&workflow)?.len();
                let cited = known.cited_by(&super::workflows::masked_workflow(&workflow)?);
                loaded(
                    Item::Workflow(Box::new(workflow.clone())),
                    workflow.id.clone(),
                    super::workflows::workflow_export_edges(&workflow),
                    cited,
                    size,
                )
            }
            "quick_prompt" => {
                let value = crate::db::quick_prompts::get_quick_prompt(conn, id)?
                    .ok_or_else(|| anyhow!("Missing Quick Prompt dependency: {id}"))?;
                let size = serde_json::to_vec(&value)?.len();
                let typed = super::workflows::quick_prompt_export_edges(&value);
                let cited =
                    known.cited_in(&super::workflows::masked_quick_prompt(&value)?.prompt_template);
                loaded(Item::QuickPrompt(value), id.to_string(), typed, cited, size)
            }
            "quick_api" => {
                let value = crate::db::quick_apis::get_quick_api(conn, id)?
                    .ok_or_else(|| anyhow!("Missing Quick API dependency: {id}"))?;
                let size = serde_json::to_vec(&value)?.len();
                let typed = report::binding_edges(&value.profile_ids, &value.directive_ids);
                loaded(
                    Item::QuickApi(value),
                    id.to_string(),
                    typed,
                    Vec::new(),
                    size,
                )
            }
            "quick_exec" => {
                let value = crate::db::quick_execs::get_quick_exec(conn, id)?
                    .ok_or_else(|| anyhow!("Missing Quick Exec dependency: {id}"))?;
                let size = serde_json::to_vec(&value)?.len();
                loaded(
                    Item::QuickExec(value),
                    id.to_string(),
                    Vec::new(),
                    Vec::new(),
                    size,
                )
            }
            _ => {
                let Some((name, text)) = report::bound_text(kind, id) else {
                    return Ok(None);
                };
                let typed = if kind == "skill" {
                    report::skills_in_text(&text)
                } else {
                    Vec::new()
                };
                let cited = known.cited_in(&text);
                Loaded {
                    bytes: name.len() + text.len(),
                    value: Item::Text(name, text),
                    ids: vec![id.to_string()],
                    typed,
                    cited,
                    offered: Vec::new(),
                    items: 0,
                    hidden: false,
                }
            }
        }))
    };
    let graph = walk(
        roots,
        Walk {
            excluded,
            // Its buttons' targets are dependencies here: nothing is offered.
            added: &BTreeSet::new(),
            follow_cited,
            limits,
            admit: &mut admit_all,
        },
        &mut load,
    )?;
    let mut artifact = None;
    let mut pages = BTreeMap::new();
    let mut workflows = BTreeMap::new();
    let mut quick_prompts = BTreeMap::new();
    let mut quick_apis = BTreeMap::new();
    let mut quick_execs = BTreeMap::new();
    let mut skill_ids = BTreeSet::new();
    let mut texts = Vec::new();
    for node in graph.nodes {
        match node.value {
            Item::Page(page) if page.id == root_id => artifact = Some(page),
            Item::Page(page) => {
                pages.insert(page.id.clone(), page);
            }
            Item::Workflow(workflow) => {
                workflows.insert(workflow.id.clone(), *workflow);
            }
            Item::QuickPrompt(value) => {
                quick_prompts.insert(value.id.clone(), value);
            }
            Item::QuickApi(value) => {
                quick_apis.insert(value.id.clone(), value);
            }
            Item::QuickExec(value) => {
                quick_execs.insert(value.id.clone(), value);
            }
            Item::Text(name, text) => {
                if node.kind == "skill" {
                    skill_ids.insert(node.id);
                }
                texts.push((name, text));
            }
        }
    }
    let artifact = artifact.ok_or_else(|| anyhow!("Artifact not found: {id}"))?;
    let mut redacted_fields = Vec::new();
    let mut workflows: Vec<_> = workflows.into_values().collect();
    let mut quick_apis: Vec<_> = quick_apis.into_values().collect();
    let mut quick_execs: Vec<_> = quick_execs.into_values().collect();
    let mut quick_prompts: Vec<_> = quick_prompts.into_values().collect();
    let mut originals = crate::core::export_keep::Originals::default();
    for workflow in &mut workflows {
        originals.mask_workflow(workflow, &mut redacted_fields)?;
    }
    for prompt in &mut quick_prompts {
        originals.mask_quick_prompt(prompt, &mut redacted_fields)?;
    }
    for api in &mut quick_apis {
        originals.mask_quick_api(api, &mut redacted_fields)?;
    }
    for exec in &mut quick_execs {
        originals.mask_quick_exec(exec, &mut redacted_fields)?;
    }
    let referenced_skills = crate::core::skill_bundle::bundle_skills(&skill_ids);
    let (referenced_directives, referenced_profiles) = crate::core::binding_bundle::bundle_for(
        &workflows.iter().collect::<Vec<_>>(),
        &quick_prompts.iter().collect::<Vec<_>>(),
        &quick_apis.iter().collect::<Vec<_>>(),
    );
    let carried = crate::core::export_report::Carried {
        skills: referenced_skills.iter().map(|s| s.id.clone()).collect(),
        directives: referenced_directives.iter().map(|d| d.id.clone()).collect(),
        profiles: referenced_profiles.iter().map(|p| p.id.clone()).collect(),
        objects: [artifact.id.clone(), artifact.slug.clone()]
            .into_iter()
            .chain(pages.values().flat_map(|p| [p.id.clone(), p.slug.clone()]))
            .chain(workflows.iter().map(|w| w.id.clone()))
            .chain(quick_prompts.iter().map(|q| q.id.clone()))
            .chain(quick_apis.iter().map(|q| q.id.clone()))
            .chain(quick_execs.iter().map(|q| q.id.clone()))
            .collect(),
    };
    let report = report::report(
        report::Exported {
            workflows: &workflows.iter().collect::<Vec<_>>(),
            quick_prompts: &quick_prompts.iter().collect::<Vec<_>>(),
            quick_apis: &quick_apis.iter().collect::<Vec<_>>(),
            texts: &texts,
            pages: &[],
        },
        &carried,
        &graph.rows,
        &known,
    );
    // KT-2203 — the plugin of each config the steps name travels with them.
    let connection_plugins =
        crate::core::connection_import::connection_plugins(conn, &workflows, &quick_apis)?;
    let referenced_artifacts: Vec<_> = pages.into_values().collect();
    let needs_latest = std::iter::once(&artifact)
        .chain(&referenced_artifacts)
        .any(|page| page.media || !page.files.is_empty());
    let exported_at = Utc::now();
    crate::db::repository_bundles::remember_exported(
        conn,
        crate::models::ProjectRepositoryResourceKind::Artifact,
        &root_id,
        &{
            use crate::db::resource_identities::CopyKind;
            let pages = referenced_artifacts
                .iter()
                .map(|p| (CopyKind::Page, p.id.clone()));
            pages
                .chain(workflows.iter().map(|w| (CopyKind::Workflow, w.id.clone())))
                .chain(
                    quick_prompts
                        .iter()
                        .map(|q| (CopyKind::QuickPrompt, q.id.clone())),
                )
                .chain(
                    quick_apis
                        .iter()
                        .map(|q| (CopyKind::QuickApi, q.id.clone())),
                )
                .chain(
                    quick_execs
                        .iter()
                        .map(|q| (CopyKind::QuickExec, q.id.clone())),
                )
                .collect::<Vec<_>>()
        },
        exported_at,
    )?;
    let bundle = ArtifactBundle {
        kind: BUNDLE_KIND.into(),
        version: if needs_latest {
            BUNDLE_VERSION
        } else {
            VERSION_WITHOUT_FILES
        },
        exported_at,
        artifact,
        referenced_artifacts,
        referenced_workflows: workflows,
        referenced_quick_prompts: quick_prompts,
        referenced_quick_apis: quick_apis,
        referenced_quick_execs: quick_execs,
        referenced_skills,
        referenced_directives,
        referenced_profiles,
        redacted_fields,
        not_carried: report.not_carried,
        connection_plugins,
        cited: report.cited,
    };
    if serde_json::to_vec(&bundle)?.len() > MAX_BUNDLE_BYTES {
        bail!("Artifact bundle exceeds 64 MiB");
    }
    Ok((bundle, originals))
}

pub async fn export(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<ExportQuery>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // A download never keeps a value (KT-2580): an older screen is told so.
    if !query.keep.is_empty() {
        return crate::api::export_file::keep_forbidden();
    }
    match masked_bundle(&state, id, &query).await {
        Ok((bundle, _)) => Json(ApiResponse::ok(bundle)).into_response(),
        Err(error) => Json(ApiResponse::<()>::err_coded(
            ApiErrorCode::ArtifactExport,
            error.to_string(),
        ))
        .into_response(),
    }
}

/// The bundle [`export`] answers, read in one transaction, with what its masks
/// took out.
pub(crate) async fn masked_bundle(
    state: &AppState,
    id: String,
    query: &ExportQuery,
) -> Result<(ArtifactBundle, crate::core::export_keep::Originals)> {
    let excluded = query.excluded();
    let follow_cited = query.follows_cited();
    state
        .db
        .with_dedicated_read_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let made = export_bundle_masked(&tx, &id, &excluded, follow_cited, ARTIFACT_LIMITS)?;
            crate::db::repository_bundles::exported_as(&serde_json::to_value(&made.0)?, "artifact");
            Ok(made)
        })
        .await
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn state() -> crate::AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn prompt(id: &str, name: &str) -> crate::models::QuickPrompt {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "icon": "x", "prompt_template": "Review it",
            "variables": [], "agent": "ClaudeCode", "project_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    /// KT-2669 — an export only reads, for seconds when much is linked: it neither
    /// waits for the shared connections nor keeps them.
    #[tokio::test]
    async fn an_export_goes_through_while_the_shared_connections_are_held() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.db");
        let mut state = state();
        state.db = std::sync::Arc::new(crate::db::Database::open_path(&path).unwrap());
        let source = state.db.with_conn(connection_bundle_source).await.unwrap();
        let bundle: serde_json::Value = serde_json::from_str(&source).unwrap();
        let workflow_id = bundle["referenced_workflows"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut releases = Vec::new();
        for writer in [true, false] {
            let (held, holds) = tokio::sync::oneshot::channel::<()>();
            let (release, released) = std::sync::mpsc::channel::<()>();
            let db = state.db.clone();
            tokio::spawn(async move {
                let hold = move |_: &Connection| {
                    let _ = held.send(());
                    let _ = released.recv_timeout(std::time::Duration::from_secs(60));
                    Ok(())
                };
                if writer {
                    db.with_conn(hold).await
                } else {
                    db.with_read_conn(hold).await
                }
            });
            holds.await.unwrap();
            releases.push(release);
        }
        let limit = std::time::Duration::from_secs(20);
        let query = ExportQuery::default();
        let limits = crate::api::workflows::EXPORT_LIMITS;
        let workflow = crate::api::workflows::workflow_export_file(
            &state,
            workflow_id,
            false,
            None,
            &query,
            limits,
        );
        assert!(tokio::time::timeout(limit, workflow)
            .await
            .expect("the workflow export waits for nobody")
            .is_ok());
        tokio::time::timeout(limit, masked_bundle(&state, "page-src".into(), &query))
            .await
            .expect("the Artifact export waits for nobody")
            .unwrap();
    }

    fn plugin_config(id: &str, server: &str, label: &str) -> crate::models::McpConfig {
        crate::models::McpConfig {
            id: id.into(),
            server_id: server.into(),
            label: label.into(),
            env_keys: Vec::new(),
            env_encrypted: String::new(),
            args_override: None,
            is_global: true,
            include_general: true,
            config_hash: format!("hash-{id}"),
            project_ids: Vec::new(),
            host_sync: crate::models::HostSyncMode::None,
        }
    }

    fn github_server() -> crate::models::McpServer {
        crate::models::McpServer {
            id: "mcp-github".into(),
            name: "GitHub".into(),
            description: String::new(),
            transport: crate::models::McpTransport::ApiOnly,
            source: crate::models::McpSource::Manual,
            api_spec: None,
        }
    }

    /// A page whose action runs a workflow: an ApiCall step and an Agent step
    /// on the source's GitHub config, the Agent step on a model connection.
    fn connection_bundle_source(conn: &Connection) -> Result<String> {
        crate::db::mcps::upsert_server(conn, &github_server())?;
        crate::db::mcps::insert_config(conn, &plugin_config("src-gh", "mcp-github", "Mine"))?;
        conn.execute(
            r#"INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
             VALUES ('wf-src', 'Reviews', '{"type":"Manual"}',
                     '[{"name":"fetch","step_type":{"type":"ApiCall"},"api_plugin_slug":"mcp-github","api_config_id":"src-gh","api_endpoint_path":"/user"},
                       {"name":"review","step_type":{"type":"Agent"},"prompt_template":"Review","agent":"Custom","mcp_config_ids":["src-gh"],"agent_settings":{"connection_id":"src-model"}}]', 1,
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"#,
            [],
        )?;
        export_page_running(conn, "workflow", "wf-src")
    }

    /// The bundle of a page whose one action runs `kind` `target`.
    fn export_page_running(conn: &Connection, kind: &str, target: &str) -> Result<String> {
        export_page_running_all(conn, &[(kind, target)])
    }

    /// The bundle of a page with one action per `(kind, target)`.
    fn export_page_running_all(conn: &Connection, actions: &[(&str, &str)]) -> Result<String> {
        let now = chrono::Utc::now();
        let page = crate::models::LivePage {
            id: "page-src".into(),
            project_id: None,
            title: "Reviews".into(),
            slug: "reviews".into(),
            current_revision_id: "rev-src".into(),
            data_revision: 0,
            created_at: now,
            updated_at: now,
            last_published_at: None,
            pinned: false,
            archived: false,
            html_size_bytes: 0,
        };
        let revision = crate::models::LivePageRevision {
            id: "rev-src".into(),
            page_id: "page-src".into(),
            revision: 1,
            html: actions
                .iter()
                .enumerate()
                .map(|(index, (kind, target))| {
                    format!(
                        r#"<script type="application/kronn-action" data-action-id="go-{index}">{{"kind":"{kind}","target_id":"{target}"}}</script>"#
                    )
                })
                .collect(),
            created_by_agent: None,
            created_at: now,
files: Vec::new(), media: false, };
        let tx = conn.unchecked_transaction()?;
        crate::db::live_pages::create_live_page_in_transaction(&tx, &page, &revision, &[], None)?;
        tx.commit()?;
        Ok(serde_json::to_string(&export_bundle(conn, "page-src")?)?)
    }

    /// KT-2203 — the preview names the missing connections' plugin and steps
    /// and this Kronn's own; the import puts the chosen ones in every step.
    #[tokio::test]
    async fn an_artifact_import_binds_each_missing_connection_to_the_chosen_local_one() {
        let content = state()
            .db
            .with_conn(connection_bundle_source)
            .await
            .unwrap();
        let bundle: ArtifactBundle = serde_json::from_str(&content).unwrap();
        assert_eq!(
            bundle.connection_plugins,
            BTreeMap::from([("src-gh".to_owned(), "mcp-github".to_owned())])
        );

        let target = state();
        target
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(conn, &github_server())?;
                crate::db::mcps::insert_config(
                    conn,
                    &plugin_config("dst-gh", "mcp-github", "Team"),
                )?;
                crate::db::mcps::insert_config(
                    conn,
                    &plugin_config("dst-gh-2", "mcp-github", "Bot"),
                )?;
                let now = chrono::Utc::now();
                crate::db::external_api_connections::insert(
                    conn,
                    &crate::models::ExternalApiConnection {
                        id: "dst-model".into(),
                        display_name: "LiteLLM".into(),
                        mention_alias: "litellm".into(),
                        endpoint: Some("https://api.example.test".into()),
                        credential_slug: "credential-dst-model".into(),
                        origin_preset: crate::models::ExternalApiConnectionPreset::Other,
                        economy_model: None,
                        default_model: Some("model".into()),
                        reasoning_model: None,
                        created_at: now,
                        updated_at: now,
                        image_model: None,
                        video_model: None,
                        media_endpoint: None,
                        decision_model: None,
                        tools_enabled: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request =
            |digest: Option<String>, choices: Vec<ConnectionImportChoice>| ArtifactImportRequest {
                content: content.clone(),
                project_id: None,
                choices: vec![],
                approved_quick_exec_ids: vec![],
                preview_digest: digest,
                allow_embed_origins: vec![],
                skill_choices: vec![],
                connection_choices: choices,
                bundle_origin: None,
                names: vec![],
                update_copy: None,
                update_seen: None,
            };
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(request(None, vec![])),
        )
        .await;
        let preview = preview.data.expect("preview");
        assert!(
            preview.warnings.is_empty(),
            "the connections left the warning box: {:?}",
            preview.warnings
        );
        let [github, model] = preview.connections.as_slice() else {
            panic!("two connections to bind: {:?}", preview.connections);
        };
        assert_eq!(github.id, "src-gh");
        assert_eq!(github.plugin_name.as_deref(), Some("GitHub"));
        assert_eq!(github.usages[0].owner, "Reviews");
        assert_eq!(github.usages[0].steps, vec!["fetch", "review"]);
        assert_eq!(github.candidates.len(), 2);
        assert_eq!(
            github.preselected, None,
            "two GitHub configs: the user chooses"
        );
        assert_eq!(model.id, "src-model");
        assert_eq!(model.preselected.as_deref(), Some("dst-model"));

        let choose = |github: Option<&str>| {
            vec![
                ConnectionImportChoice {
                    kind: "plugin_connection".into(),
                    source_id: "src-gh".into(),
                    target_id: github.map(str::to_owned),
                },
                ConnectionImportChoice {
                    kind: "model_connection".into(),
                    source_id: "src-model".into(),
                    target_id: Some("dst-model".into()),
                },
            ]
        };
        let axum::Json(refused) = import::import(
            axum::extract::State(target.clone()),
            None,
            None,
            axum::Json(request(
                Some(preview.digest.clone()),
                choose(Some("dst-model")),
            )),
        )
        .await;
        assert!(
            refused
                .error
                .unwrap()
                .contains("dst-model chosen for src-gh is not on this Kronn"),
            "a model connection is not a GitHub config"
        );
        // Chosen, then configured later: the legacy rebind picks nothing then.
        for (github, expected) in [(Some("dst-gh-2"), "dst-gh-2"), (None, "src-gh")] {
            let axum::Json(fresh) = import::preview(
                axum::extract::State(target.clone()),
                axum::Json(request(None, choose(github))),
            )
            .await;
            let digest = fresh.data.expect("preview").digest;
            let axum::Json(imported) = import::import(
                axum::extract::State(target.clone()),
                None,
                None,
                axum::Json(request(Some(digest), choose(github))),
            )
            .await;
            assert!(imported.success, "{:?}", imported.error);
            let workflow = target
                .db
                .with_conn(crate::db::workflows::list_workflows)
                .await
                .unwrap()
                .into_iter()
                .find(|w| w.name == "Reviews")
                .expect("imported workflow");
            assert_eq!(workflow.steps[0].api_config_id.as_deref(), Some(expected));
            assert_eq!(workflow.steps[1].mcp_config_ids, vec![expected.to_owned()]);
            assert_eq!(
                workflow.steps[1]
                    .agent_settings
                    .as_ref()
                    .and_then(|s| s.connection_id.as_deref()),
                Some("dst-model")
            );
            target
                .db
                .with_conn(move |conn| {
                    conn.execute("DELETE FROM workflows WHERE id = ?1", [&workflow.id])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    fn model_connection(
        id: &str,
        preset: crate::models::ExternalApiConnectionPreset,
    ) -> crate::models::ExternalApiConnection {
        let now = chrono::Utc::now();
        crate::models::ExternalApiConnection {
            id: id.into(),
            display_name: id.into(),
            mention_alias: id.into(),
            endpoint: Some("https://api.example.test".into()),
            credential_slug: format!("credential-{id}"),
            origin_preset: preset,
            economy_model: None,
            default_model: Some("model".into()),
            reasoning_model: None,
            created_at: now,
            updated_at: now,
            image_model: None,
            video_model: None,
            media_endpoint: None,
            decision_model: None,
            tools_enabled: None,
        }
    }

    fn import_request(
        content: &str,
        digest: Option<String>,
        choices: Vec<ConnectionImportChoice>,
    ) -> ArtifactImportRequest {
        ArtifactImportRequest {
            content: content.to_owned(),
            project_id: None,
            choices: vec![],
            approved_quick_exec_ids: vec![],
            preview_digest: digest,
            allow_embed_origins: vec![],
            skill_choices: vec![],
            connection_choices: choices,
            bundle_origin: None,
            names: vec![],
            update_copy: None,
            update_seen: None,
        }
    }

    /// Preview, then import with the preview's digest.
    async fn preview_and_import(
        state: &crate::AppState,
        content: &str,
        choices: Vec<ConnectionImportChoice>,
    ) -> ApiResponse<ArtifactImportResult> {
        let axum::Json(preview) = import::preview(
            axum::extract::State(state.clone()),
            axum::Json(import_request(content, None, choices.clone())),
        )
        .await;
        let digest = preview.data.expect("preview").digest;
        let axum::Json(imported) = import::import(
            axum::extract::State(state.clone()),
            None,
            None,
            axum::Json(import_request(content, Some(digest), choices)),
        )
        .await;
        imported
    }

    /// KT-2324 — imported next to the original, the copy's Artifact and
    /// workflow are offered a free name, and take the names the import chose.
    #[tokio::test]
    async fn an_artifact_import_beside_its_original_offers_and_applies_free_names() {
        let content = state()
            .db
            .with_conn(|conn| {
                conn.execute(
                    r#"INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-src', 'Reviews', '{"type":"Manual"}',
                             '[{"name":"say","step_type":{"type":"Agent"},"prompt_template":"Hi","agent":"ClaudeCode"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"#,
                    [],
                )?;
                export_page_running(conn, "workflow", "wf-src")
            })
            .await
            .unwrap();
        let target = state();
        let first = preview_and_import(&target, &content, vec![]).await;
        assert!(first.success, "{:?}", first.error);
        assert!(first
            .data
            .unwrap()
            .entries
            .iter()
            .all(|entry| entry.suggested_name.is_none()));

        let mut request = import_request(&content, None, vec![]);
        request.choices = vec![ArtifactImportChoice {
            kind: ResourceKind::Workflow,
            source_id: "wf-src".into(),
            action: ArtifactImportAction::Create,
            target_id: None,
        }];
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(request.clone()),
        )
        .await;
        let preview = preview.data.expect("preview");
        let suggested: Vec<_> = preview
            .entries
            .iter()
            .map(|entry| (entry.kind, entry.suggested_name.as_deref()))
            .collect();
        assert_eq!(
            suggested,
            vec![
                (ResourceKind::Artifact, Some("Reviews (2)")),
                (ResourceKind::Workflow, Some("Reviews (2)")),
            ]
        );
        let page_source = preview.entries[0].source_id.clone();

        let mut blank = request.clone();
        blank.names = vec![ArtifactImportName {
            kind: ResourceKind::Artifact,
            source_id: page_source.clone(),
            name: "  ".into(),
        }];
        let axum::Json(refused) =
            import::preview(axum::extract::State(target.clone()), axum::Json(blank)).await;
        assert!(!refused.success, "a blank name is refused");

        request.preview_digest = Some(preview.digest);
        request.names = vec![
            ArtifactImportName {
                kind: ResourceKind::Artifact,
                source_id: page_source,
                name: " Reviews copy ".into(),
            },
            ArtifactImportName {
                kind: ResourceKind::Workflow,
                source_id: "wf-src".into(),
                name: "Reviews (2)".into(),
            },
        ];
        let axum::Json(imported) = import::import(
            axum::extract::State(target.clone()),
            None,
            None,
            axum::Json(request),
        )
        .await;
        let imported = imported.data.expect("imported");
        assert_eq!(imported.artifact.title, "Reviews copy");
        assert_eq!(imported.artifact.slug, "reviews-copy");
        let names = target
            .db
            .with_conn(|conn| {
                let mut statement = conn.prepare("SELECT name FROM workflows ORDER BY name")?;
                let names = statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(names)
            })
            .await
            .unwrap();
        assert_eq!(names, vec!["Reviews", "Reviews (2)"]);
        // The review names the Artifact under the title it was imported as.
        let summaries = target
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap()
            .into_iter()
            .map(|item| (item.name, item.summary))
            .collect::<Vec<_>>();
        assert!(summaries.contains(&(
            "Reviews (2)".to_owned(),
            "imported from the artifact « Reviews copy »".to_owned()
        )));
    }

    /// KT-2203 — a bundled Quick Prompt's own connection is a row, bound to
    /// the chosen local one; left for later, the prompt is stored without one
    /// and the result says it runs on the agent's default endpoint here.
    #[tokio::test]
    async fn an_artifact_import_binds_a_quick_prompts_own_connection() {
        use crate::models::ExternalApiConnectionPreset as Preset;
        let content = state()
            .db
            .with_conn(|conn| {
                crate::db::external_api_connections::insert(
                    conn,
                    &model_connection("src-litellm", Preset::LiteLlm),
                )?;
                let mut qp = prompt("qp-src", "Summarise");
                qp.agent = AgentType::LiteLlm;
                qp.connection_id = Some("src-litellm".into());
                crate::db::quick_prompts::insert_quick_prompt(conn, &qp)?;
                export_page_running(conn, "quick_prompt", "qp-src")
            })
            .await
            .unwrap();
        let target = state();
        target
            .db
            .with_conn(|conn| {
                crate::db::external_api_connections::insert(
                    conn,
                    &model_connection("dst-litellm", Preset::LiteLlm),
                )?;
                crate::db::external_api_connections::insert(
                    conn,
                    &model_connection("dst-or", Preset::OpenRouter),
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(import_request(&content, None, vec![])),
        )
        .await;
        let preview = preview.data.expect("preview");
        let [need] = preview.connections.as_slice() else {
            panic!("the prompt's connection: {:?}", preview.connections);
        };
        assert_eq!(need.id, "src-litellm");
        assert_eq!(need.usages[0].owner_kind, "quick_prompt");
        assert_eq!(need.usages[0].prompt_agent, Some(AgentType::LiteLlm));
        assert_eq!(need.for_agents, vec![AgentType::LiteLlm]);
        assert_eq!(
            need.preselected.as_deref(),
            Some("dst-litellm"),
            "the only LiteLLM connection; the OpenRouter one does not fit"
        );

        let choose = |target: Option<&str>| {
            vec![ConnectionImportChoice {
                kind: "model_connection".into(),
                source_id: "src-litellm".into(),
                target_id: target.map(str::to_owned),
            }]
        };
        for (target_id, stored) in [(Some("dst-litellm"), Some("dst-litellm")), (None, None)] {
            let imported = preview_and_import(&target, &content, choose(target_id)).await;
            assert!(imported.success, "{:?}", imported.error);
            let notes = imported.data.unwrap().connection_notes;
            let prompts = target
                .db
                .with_conn(crate::db::quick_prompts::list_quick_prompts)
                .await
                .unwrap();
            let copy = prompts
                .iter()
                .find(|p| p.name == "Summarise")
                .expect("imported prompt");
            assert_eq!(copy.connection_id.as_deref(), stored);
            if stored.is_some() {
                assert!(notes.is_empty(), "{notes:?}");
            } else {
                let [note] = notes.as_slice() else {
                    panic!("one note: {notes:?}");
                };
                assert_eq!(
                    (note.reason.as_str(), note.owner_id.as_str()),
                    ("prompt_default_endpoint", copy.id.as_str())
                );
                assert_eq!(
                    note.message,
                    "Quick Prompt « Summarise » is stored without a connection: it, and the steps that run it on the same agent, use this Kronn's default LiteLlm endpoint until one is chosen."
                );
            }
            let id = copy.id.clone();
            target
                .db
                .with_conn(move |conn| {
                    conn.execute("DELETE FROM quick_prompts WHERE id = ?1", [&id])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    /// KT-2203 — everything an Artifact import leaves for later is in its
    /// notes, read from what it stored: a workflow step on a plugin config,
    /// a shadow and a Decide step on model connections this Kronn lacks, and
    /// a Quick API on the same plugin config.
    #[tokio::test]
    async fn an_artifact_import_notes_each_workflow_step_and_quick_api_left_for_later() {
        let content = state()
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(conn, &github_server())?;
                crate::db::mcps::insert_config(
                    conn,
                    &plugin_config("src-gh", "mcp-github", "Mine"),
                )?;
                conn.execute(
                    r#"INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-src', 'Reviews', '{"type":"Manual"}',
                             '[{"name":"fetch","step_type":{"type":"ApiCall"},"api_plugin_slug":"mcp-github","api_config_id":"src-gh","api_endpoint_path":"/user"},
                               {"name":"review","step_type":{"type":"Agent"},"prompt_template":"Review","agent":"ClaudeCode",
                                "shadows":[{"id":"alt","agent":{"agent":"LiteLlm","connection_id":"src-litellm"}}]},
                               {"name":"route","step_type":{"type":"Decide"},"prompt_template":"",
                                "decide":{"state":"x","questions":[{"id":"q1","kind":"choice","instructions":"Pick","options":{"a":"A","b":"B"}}],
                                          "model":"m-decide","connection_id":"src-or"}}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"#,
                    [],
                )?;
                let api: crate::models::QuickApi = serde_json::from_value(serde_json::json!({
                    "id": "qa-src", "name": "Open PRs", "icon": "x",
                    "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
                    "api_endpoint_path": "/pulls", "project_id": null, "variables": [],
                    "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
                }))?;
                crate::db::quick_apis::insert_quick_api(conn, &api)?;
                export_page_running_all(conn, &[("workflow", "wf-src"), ("quick_api", "qa-src")])
            })
            .await
            .unwrap();
        let target = state();
        target
            .db
            .with_conn(|conn| crate::db::mcps::upsert_server(conn, &github_server()))
            .await
            .unwrap();
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(import_request(&content, None, vec![])),
        )
        .await;
        let preview = preview.data.expect("preview");
        let mut rows: Vec<_> = preview
            .connections
            .iter()
            .map(|need| need.id.as_str())
            .collect();
        rows.sort_unstable();
        assert_eq!(rows, vec!["src-gh", "src-litellm", "src-or"]);
        // Each row left for later.
        let later = preview
            .connections
            .iter()
            .map(|need| ConnectionImportChoice {
                kind: need.kind.clone(),
                source_id: need.id.clone(),
                target_id: None,
            })
            .collect();
        let imported = preview_and_import(&target, &content, later).await;
        assert!(imported.success, "{:?}", imported.error);
        let notes = imported.data.unwrap().connection_notes;
        let mut places: Vec<_> = notes
            .iter()
            .map(|note| {
                (
                    note.owner_kind.as_str(),
                    note.reason.as_str(),
                    note.kind.as_str(),
                    note.step.as_deref(),
                    note.part.as_deref(),
                    note.connection_id.as_str(),
                )
            })
            .collect();
        places.sort_unstable();
        assert_eq!(
            places,
            vec![
                (
                    "quick_api",
                    "missing",
                    "plugin_connection",
                    None,
                    None,
                    "src-gh"
                ),
                (
                    "workflow",
                    "missing",
                    "model_connection",
                    Some("review"),
                    Some("shadow"),
                    "src-litellm"
                ),
                (
                    "workflow",
                    "missing",
                    "model_connection",
                    Some("route"),
                    Some("decision"),
                    "src-or"
                ),
                (
                    "workflow",
                    "missing",
                    "plugin_connection",
                    Some("fetch"),
                    None,
                    "src-gh"
                ),
            ],
            "{notes:#?}"
        );
        let shadow = notes
            .iter()
            .find(|note| note.part.as_deref() == Some("shadow"))
            .unwrap();
        assert_eq!(shadow.shadow_id.as_deref(), Some("alt"));
        assert!(notes
            .iter()
            .filter(|note| note.kind == "plugin_connection")
            .all(|note| note.plugin_name.as_deref() == Some("GitHub")));
        let decision = notes
            .iter()
            .find(|note| note.part.as_deref() == Some("decision"))
            .unwrap();
        assert_eq!(
            decision.message,
            "Workflow « Reviews », step `route`, decision: model connection src-or is not on this Kronn: the run refuses it until a connection is chosen there."
        );
    }

    /// A bundled custom skill, directive and profile, as a file carries them.
    fn bundled_bindings() -> (BundledSkill, Directive, AgentProfile) {
        let content = "---\nname: Guide\ndescription: d\n---\nBody\n".to_owned();
        let skill = BundledSkill {
            id: "custom-guide".into(),
            name: "Guide".into(),
            version: None,
            sha256: crate::core::skill_bundle::sha256_hex(&content),
            content,
        };
        let directive = Directive {
            id: "custom-tone".into(),
            name: "Tone".into(),
            description: "How to answer".into(),
            icon: "T".into(),
            category: DirectiveCategory::Output,
            content: "Answer briefly.".into(),
            is_builtin: false,
            conflicts: vec![],
            token_estimate: 0,
            source_url: None,
        };
        let profile = AgentProfile {
            id: "custom-captain".into(),
            name: "Captain".into(),
            persona_name: "Cap".into(),
            role: "Ships".into(),
            avatar: "C".into(),
            color: "#123456".into(),
            category: ProfileCategory::Technical,
            persona_prompt: "You ship.".into(),
            default_engine: None,
            is_builtin: false,
            token_estimate: 0,
        };
        (skill, directive, profile)
    }

    /// Every file under `dir`.
    fn files_under(dir: &std::path::Path) -> BTreeSet<std::path::PathBuf> {
        let mut files = BTreeSet::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                files.extend(files_under(&path));
            } else {
                files.insert(path);
            }
        }
        files
    }

    /// KT-2203 — a refused connection choice is refused before the bundled
    /// skill, directive and profile files are written; the same file with a
    /// valid choice writes them.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_refused_connection_choice_writes_no_skill_directive_or_profile_file() {
        let _restore =
            crate::core::mcp_scanner::host_sync_tests::EnvRestore::capture(&["KRONN_DATA_DIR"]);
        let data = tempfile::tempdir().unwrap();
        crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
        let content = state()
            .db
            .with_conn(connection_bundle_source)
            .await
            .unwrap();
        let mut bundle: ArtifactBundle = serde_json::from_str(&content).unwrap();
        let (skill, directive, profile) = bundled_bindings();
        bundle.referenced_skills = vec![skill];
        bundle.referenced_directives = vec![directive];
        bundle.referenced_profiles = vec![profile];
        let content = serde_json::to_string(&bundle).unwrap();
        let target = state();
        target
            .db
            .with_conn(|conn| {
                crate::db::mcps::upsert_server(conn, &github_server())?;
                crate::db::mcps::insert_config(
                    conn,
                    &plugin_config("dst-gh", "mcp-github", "Team"),
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let before = files_under(data.path());
        let github = |target: &str| {
            vec![ConnectionImportChoice {
                kind: "plugin_connection".into(),
                source_id: "src-gh".into(),
                target_id: Some(target.into()),
            }]
        };
        let refused = preview_and_import(&target, &content, github("dst-gone")).await;
        assert!(
            refused
                .error
                .as_deref()
                .unwrap()
                .contains("dst-gone chosen for src-gh is not on this Kronn"),
            "{:?}",
            refused.error
        );
        assert_eq!(files_under(data.path()), before, "nothing written");

        let imported = preview_and_import(&target, &content, github("dst-gh")).await;
        assert!(imported.success, "{:?}", imported.error);
        assert!(
            files_under(data.path()).len() >= before.len() + 3,
            "the valid choice writes the skill, the directive and the profile: {:?}",
            files_under(data.path())
        );
    }

    /// KT-1037: an Artifact import that brings a Quick Prompt shadowing a
    /// shared `ref:` disables the enabled workflow already using it.
    #[tokio::test]
    async fn an_artifact_import_that_shadows_a_shared_reference_disables_its_user() {
        // Source instance: a page whose action runs a workflow using "Review".
        let source = state();
        let content = source
            .db
            .with_conn(|conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &prompt("qp-src", "Review"))?;
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-src', 'uses review', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"step_type\":{\"type\":\"Agent\"},\"quick_prompt_id\":\"qp-src\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                let now = chrono::Utc::now();
                let page = crate::models::LivePage {
                    id: "page-src".into(),
                    project_id: None,
                    title: "Board".into(),
                    slug: "board".into(),
                    current_revision_id: "rev-src".into(),
                    data_revision: 0,
                    created_at: now,
                    updated_at: now,
                    last_published_at: None,
                    pinned: false,
                    archived: false,
                    html_size_bytes: 0,
                };
                let revision = crate::models::LivePageRevision {
                    id: "rev-src".into(),
                    page_id: "page-src".into(),
                    revision: 1,
                    html: r#"<script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"wf-src"}</script>"#.into(),
                    created_by_agent: None,
                    created_at: now,
files: Vec::new(), media: false, };
                let tx = conn.unchecked_transaction()?;
                crate::db::live_pages::create_live_page_in_transaction(&tx, &page, &revision, &[], None)?;
                tx.commit()?;
                Ok(serde_json::to_string(&export_bundle(conn, "page-src")?)?)
            })
            .await
            .unwrap();

        // Destination: an enabled unscoped workflow using the shared "Review".
        let target = state();
        target
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('proj-p', 'P', '/tmp/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                crate::db::quick_prompts::insert_quick_prompt(conn, &prompt("qp-global", "Review"))?;
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
                     VALUES ('wf-user', 'shared user', '{\"type\":\"Manual\"}',
                             '[{\"name\":\"s\",\"quick_prompt_id\":\"ref:prompt:review\"}]', 1,
                             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request = |digest: Option<String>| ArtifactImportRequest {
            content: content.clone(),
            project_id: Some("proj-p".into()),
            choices: vec![],
            approved_quick_exec_ids: vec![],
            preview_digest: digest,
            allow_embed_origins: vec![],
            skill_choices: vec![],
            connection_choices: vec![],
            bundle_origin: None,
            names: vec![],
            update_copy: None,
            update_seen: None,
        };
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(request(None)),
        )
        .await;
        let preview = preview.data.expect("preview");
        let axum::Json(imported) = import::import(
            axum::extract::State(target.clone()),
            None,
            None,
            axum::Json(request(Some(preview.digest.clone()))),
        )
        .await;
        assert!(imported.success, "{:?}", imported.error);
        let enabled = target
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT enabled FROM workflows WHERE id = 'wf-user'",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(!enabled, "the shadowed reference's user is disabled");
        let records = target
            .db
            .with_read_conn(crate::db::workflows::list_auto_disabled)
            .await
            .unwrap();
        let record = records
            .iter()
            .find(|item| item.id == "wf-user")
            .expect("listed");
        assert!(
            record.summary.contains("shadows a shared reference"),
            "{}",
            record.summary
        );
    }

    /// KT-1098 — an export taken after renames imports into a fresh database
    /// with every Page reference (steps, on_failure, a button's workflow) on
    /// the imported Pages, even where the source named a former slug.
    #[tokio::test]
    async fn a_renamed_artifact_round_trips_with_former_slug_references() {
        let source = state();
        let content = source
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now();
                for (id, title, slug, html) in [
                    ("page-1", "Board", "board-old", r#"<script type="application/kronn-action" data-action-id="go">{"kind":"workflow","target_id":"wf-btn"}</script>"#),
                    ("page-2", "Side", "side-old", "<p>side</p>"),
                ] {
                    let page = crate::models::LivePage {
                        id: id.into(),
                        project_id: None,
                        title: title.into(),
                        slug: slug.into(),
                        current_revision_id: format!("rev-{id}"),
                        data_revision: 0,
                        created_at: now,
                        updated_at: now,
                        last_published_at: None,
                        pinned: false,
                        archived: false,
                        html_size_bytes: 0,
                    };
                    let revision = crate::models::LivePageRevision {
                        id: format!("rev-{id}"),
                        page_id: id.into(),
                        revision: 1,
                        html: html.into(),
                        created_by_agent: None,
                        created_at: now,
files: Vec::new(), media: false, };
                    let summary = crate::models::CreateLivePageDataset {
                        name: "summary".into(),
                        kind: crate::models::LivePageDatasetKind::Snapshot,
                        initial: None,
                        schema: None,
                        max_points: None,
                        max_age_days: None,
                    };
                    crate::db::live_pages::create_live_page(conn, &page, &revision, &[summary], None)?;
                }
                let publish = |page: &str| {
                    format!(r#"[{{"name":"a","step_type":{{"type":"Agent"}},"prompt_template":"go"}},{{"name":"p","step_type":{{"type":"PublishPageData"}},"page_publish":{{"page_id":"{page}","writes":[{{"dataset":"summary","operation":"replace","value_from":"steps.a.data"}}]}}}}]"#)
                };
                let agent = r#"[{"name":"a","step_type":{"type":"Agent"},"prompt_template":"go"}]"#.to_string();
                for (id, steps, on_failure) in [
                    ("wf-step", publish("board-old"), "[]".to_string()),
                    ("wf-fail", agent.clone(), publish("board-old")),
                    ("wf-btn", publish("side-old"), "[]".to_string()),
                ] {
                    conn.execute(
                        "INSERT INTO workflows (id, name, trigger_json, steps_json, on_failure, enabled, created_at, updated_at)
                         VALUES (?1, ?1, '{\"type\":\"Manual\"}', ?2, ?3, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                        rusqlite::params![id, steps, on_failure],
                    )?;
                }
                for (id, slug) in [("page-1", "board-new"), ("page-2", "side-new")] {
                    crate::db::live_pages::update_live_page(
                        conn,
                        id,
                        &crate::models::UpdateLivePageRequest {
                            title: None,
                            slug: Some(slug.into()),
                            pinned: None,
                            archived: None,
                        },
                    )?;
                }
                // The source workflows keep their own references.
                let kept: String = conn.query_row(
                    "SELECT steps_json FROM workflows WHERE id = 'wf-step'",
                    [],
                    |row| row.get(0),
                )?;
                assert!(kept.contains("board-old"));
                Ok(serde_json::to_string(&export_bundle(conn, "board-old")?)?)
            })
            .await
            .unwrap();

        let target = state();
        let request = |digest: Option<String>| ArtifactImportRequest {
            content: content.clone(),
            project_id: None,
            choices: vec![],
            approved_quick_exec_ids: vec![],
            preview_digest: digest,
            allow_embed_origins: vec![],
            skill_choices: vec![],
            connection_choices: vec![],
            bundle_origin: None,
            names: vec![],
            update_copy: None,
            update_seen: None,
        };
        let axum::Json(preview) = import::preview(
            axum::extract::State(target.clone()),
            axum::Json(request(None)),
        )
        .await;
        let preview = preview
            .data
            .unwrap_or_else(|| panic!("preview: {:?}", preview.error));
        let axum::Json(imported) = import::import(
            axum::extract::State(target.clone()),
            None,
            None,
            axum::Json(request(Some(preview.digest.clone()))),
        )
        .await;
        assert!(imported.success, "{:?}", imported.error);

        let (pages, workflows) = target
            .db
            .with_conn(|conn| {
                let mut pages = std::collections::HashMap::new();
                for title in ["Board", "Side"] {
                    let id: String = conn.query_row(
                        "SELECT id FROM live_pages WHERE title = ?1",
                        [title],
                        |row| row.get(0),
                    )?;
                    pages.insert(title, id);
                }
                Ok((pages, crate::db::workflows::list_workflows(conn)?))
            })
            .await
            .unwrap();
        assert!(!["page-1", "page-2"].contains(&pages["Board"].as_str()));
        let target_of = |name: &str, on_failure: bool| {
            let workflow = workflows.iter().find(|w| w.name == name).expect(name);
            let steps = if on_failure {
                &workflow.on_failure
            } else {
                &workflow.steps
            };
            steps
                .iter()
                .find_map(|step| step.page_publish.as_ref())
                .unwrap()
                .page_id
                .clone()
        };
        assert_eq!(target_of("wf-step", false), pages["Board"]);
        assert_eq!(target_of("wf-fail", true), pages["Board"]);
        assert_eq!(target_of("wf-btn", false), pages["Side"]);
    }

    /// KT-1098 — after a rename, the old slug still exports the Artifact, and a
    /// publisher naming the old slug (step or on_failure) stays in the bundle.
    #[test]
    fn a_renamed_artifact_exports_by_old_slug_with_its_old_slug_publishers() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        let page = crate::models::LivePage {
            id: "page-1".into(),
            project_id: None,
            title: "Board".into(),
            slug: "board-old".into(),
            current_revision_id: "rev-1".into(),
            data_revision: 0,
            created_at: now,
            updated_at: now,
            last_published_at: None,
            pinned: false,
            archived: false,
            html_size_bytes: 0,
        };
        let revision = crate::models::LivePageRevision {
            id: "rev-1".into(),
            page_id: "page-1".into(),
            revision: 1,
            html: "<p>board</p>".into(),
            created_by_agent: None,
            created_at: now,
            files: Vec::new(),
            media: false,
        };
        crate::db::live_pages::create_live_page(&conn, &page, &revision, &[], None).unwrap();
        let publish = r#"[{"name":"p","step_type":{"type":"PublishPageData"},"page_publish":{"page_id":"board-old","writes":[]}}]"#;
        let agent = r#"[{"name":"a","step_type":{"type":"Agent"}}]"#;
        for (id, steps, on_failure) in [
            ("wf-step", publish, "[]"),
            ("wf-fail", agent, publish),
            ("wf-other", agent, "[]"),
        ] {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, on_failure, enabled, created_at, updated_at)
                 VALUES (?1, ?1, '{\"type\":\"Manual\"}', ?2, ?3, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                rusqlite::params![id, steps, on_failure],
            )
            .unwrap();
        }
        crate::db::live_pages::update_live_page(
            &conn,
            "page-1",
            &crate::models::UpdateLivePageRequest {
                title: None,
                slug: Some("board-new".into()),
                pinned: None,
                archived: None,
            },
        )
        .unwrap()
        .unwrap();

        for selector in ["board-old", "board-new", "page-1"] {
            let bundle = export_bundle(&conn, selector).unwrap();
            assert_eq!(bundle.artifact.id, "page-1", "{selector}");
            assert_eq!(bundle.artifact.slug, "board-new", "{selector}");
            let mut ids: Vec<_> = bundle
                .referenced_workflows
                .iter()
                .map(|workflow| workflow.id.as_str())
                .collect();
            ids.sort();
            assert_eq!(ids, ["wf-fail", "wf-step"], "{selector}");
            assert!(bundle.referenced_artifacts.is_empty(), "{selector}");
        }
        assert!(export_page(&conn, "never-existed").is_err());
    }

    #[test]
    fn action_dependencies_follow_runtime_first_occurrence_and_unicode() {
        let html = r#"<h1>Équipe 🦀</h1>
            <script type="application/kronn-action" data-action-id="open">{"kind":"quick_exec","target_id":"qe-1"}</script>
            <script type="application/kronn-action" data-action-id="open">{"kind":"workflow","target_id":"ignored"}</script>
            <script type='application/kronn-action' data-action-id='refresh'>{"kind":"workflow","target_id":"wf-1"}</script>
            <script>const target_id = 'not-an-action';</script>"#;
        assert_eq!(
            action_dependencies(html).unwrap(),
            vec![
                (ResourceKind::QuickExec, "qe-1".into()),
                (ResourceKind::Workflow, "wf-1".into())
            ]
        );
        assert!(action_dependencies("<p>Static artifact</p>")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn action_dependencies_reject_invalid_or_missing_targets() {
        for body in [
            "{",
            r#"{"kind":"workflow","target_id":" "}"#,
            r#"{"kind":"unsupported","target_id":"wf"}"#,
        ] {
            let html = format!(
                r#"<script type="application/kronn-action" data-action-id="a">{body}</script>"#
            );
            assert!(action_dependencies(&html).is_err(), "{html}");
        }
    }

    /// #273 — a project resource keeps the values an Artifact file drops:
    /// `export_page` carries the snapshot value and the series points, and
    /// `export_bare_page` reads the same page without any of them.
    #[test]
    fn a_project_resource_keeps_the_values_a_bare_export_drops() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now();
        let page = crate::models::LivePage {
            id: "page-1".into(),
            project_id: None,
            title: "Board".into(),
            slug: "board".into(),
            current_revision_id: "rev-1".into(),
            data_revision: 0,
            created_at: now,
            updated_at: now,
            last_published_at: None,
            pinned: false,
            archived: false,
            html_size_bytes: 0,
        };
        let revision = crate::models::LivePageRevision {
            id: "rev-1".into(),
            page_id: "page-1".into(),
            revision: 1,
            html: "<p>board</p>".into(),
            created_by_agent: None,
            created_at: now,
            files: Vec::new(),
            media: false,
        };
        let dataset = |name: &str, kind, initial| crate::models::CreateLivePageDataset {
            name: name.into(),
            kind,
            initial,
            schema: None,
            max_points: Some(10),
            max_age_days: None,
        };
        let datasets = [
            dataset(
                "summary",
                LivePageDatasetKind::Snapshot,
                Some(serde_json::json!({"user": "someone"})),
            ),
            dataset("history", LivePageDatasetKind::TimeSeries, None),
        ];
        crate::db::live_pages::create_live_page(&conn, &page, &revision, &datasets, None).unwrap();
        conn.execute(
            "INSERT INTO live_page_dataset_points (id, dataset_id, observed_at, payload_json, created_at)
             SELECT 'pt-1', id, '2026-01-02T03:04:05Z', '{\"value\":1}', '2026-01-02T03:04:05Z'
               FROM live_page_datasets WHERE page_id = 'page-1' AND name = 'history'",
            [],
        )
        .unwrap();

        let find = |page: &ArtifactBundlePage, name: &str| {
            page.datasets
                .iter()
                .find(|dataset| dataset.name == name)
                .cloned()
                .unwrap()
        };
        let resource = export_page(&conn, "page-1").unwrap();
        let summary = find(&resource, "summary");
        assert!(summary.has_current);
        assert_eq!(summary.current, serde_json::json!({"user": "someone"}));
        let history = find(&resource, "history");
        assert_eq!(history.points.len(), 1);
        assert_eq!(history.points[0].payload, serde_json::json!({"value": 1}));

        let bare = export_bare_page(&conn, "page-1").unwrap();
        let summary = find(&bare, "summary");
        assert!(!summary.has_current);
        assert_eq!(summary.current, serde_json::Value::Null);
        assert!(find(&bare, "history").points.is_empty());
        assert_eq!(bare.html, resource.html);
        assert_eq!(bare.datasets.len(), resource.datasets.len());
    }
}
