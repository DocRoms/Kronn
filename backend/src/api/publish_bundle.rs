//! Writes the version of this Kronn over an export committed in the repository of a project,
//! where it sits (KT-2202). HEAD stays what an import reads: a person commits.

use axum::extract::{Path, Query, State};
use axum::Json;

use crate::core::bridge_token::{agent_authored, AgentMark, BridgeCaller};
use crate::core::repository_readme::Found;
use crate::core::{bundle_folder, repository_bundles, repository_readme};
use crate::db::repository_bundles as records;
use crate::models::{
    ApiErrorCode, ApiResponse, ProjectRepositoryResourceKind, PublishRepositoryBundleRequest,
    PublishedRepositoryBundle,
};
use crate::AppState;

/// The export of `id` a person would download now, as JSON.
async fn exported(
    state: &AppState,
    kind: ProjectRepositoryResourceKind,
    id: String,
) -> anyhow::Result<serde_json::Value> {
    let (state, id, query) = (State(state.clone()), Path(id), Query(Default::default()));
    let workflow = kind == ProjectRepositoryResourceKind::Workflow;
    let answer = if workflow {
        crate::api::workflows::export_workflow(state, id, None, None, query).await
    } else {
        crate::api::artifact_portability::export(state, id, query).await
    };
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await?;
    let mut read: serde_json::Value = serde_json::from_slice(&body)?;
    if !workflow {
        anyhow::ensure!(read["success"] == true, "{}", read["error"]);
        read = read["data"].take();
    }
    anyhow::ensure!(
        bundle_folder::root_field(&read).is_some(),
        "The export failed: {}",
        read["error"]
    );
    Ok(read)
}

/// `POST /api/projects/{id}/repository-bundles/publish`
pub async fn publish(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    marker: AgentMark,
    Json(request): Json<PublishRepositoryBundleRequest>,
) -> Json<ApiResponse<PublishedRepositoryBundle>> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ResourceAlignHuman,
            "Only a human publishes over an export of the repository",
        ));
    }
    match published(&state, project_id, request).await {
        Ok(done) => Json(ApiResponse::ok(done)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::ResourcePublish,
            format!("{error:#}"),
        )),
    }
}

async fn published(
    state: &AppState,
    project_id: String,
    request: PublishRepositoryBundleRequest,
) -> anyhow::Result<PublishedRepositoryBundle> {
    let (kind, _) = records::bundle_path_kind(&request.path)
        .ok_or_else(|| anyhow::anyhow!("« {} » is no export", request.path))?;
    let (project, path) = (project_id.clone(), request.path.clone());
    let read = state.db.with_read_conn(move |conn| {
        let copy = records::imported_copy(conn, &project, &path, kind)?;
        Ok((crate::db::projects::get_project(conn, &project)?, copy))
    });
    let (Some(project), Some(copy)) = read.await? else {
        anyhow::bail!("This export was never imported into this project");
    };
    anyhow::ensure!(
        copy.current_fingerprint.is_some(),
        "The copy of this export is no longer in this project"
    );
    let root = crate::core::scanner::resolve_host_path(&project.path);
    let writable =
        crate::core::repository_resources::can_write_project_repository(&project.path, &root);
    if let (false, reason) = writable {
        anyhow::bail!("Kronn cannot write into this repository ({reason:?})");
    }

    let mut bundle = exported(state, kind, copy.target_id.clone()).await?;
    records::without_approvals(&mut bundle);
    let as_read = records::exported_state(
        &bundle,
        bundle_folder::root_field(&bundle).unwrap_or_default(),
    );
    let (as_read, beside) =
        as_read.ok_or_else(|| anyhow::anyhow!("The export could not be followed: try again"))?;
    let masked = bundle["redacted_fields"].as_array().map_or(0, Vec::len);
    let ids = bundle_folder::ids(&bundle);
    let field = bundle_folder::root_field(&bundle).unwrap_or_default();
    let language = state.config.read().await.ui_language.clone();
    let target = copy.target_id.clone();
    let prepared = state.db.with_conn(move |conn| {
        crate::core::connection_names::name(conn, &mut bundle)?;
        let first = crate::db::resource_identities::first_ids(conn, &ids)?;
        let kept = crate::db::export_readmes::of(conn, field, &target, &language)?;
        let beside = crate::db::bundle_children::exported(&bundle, &first, &beside);
        let shared = crate::db::shared_files::wanted(conn, &mut bundle)?;
        Ok((bundle, first, kept, beside, shared))
    });
    let (mut bundle, first, kept, beside, shared) = prepared.await?;
    let (path, replace) = (request.path.clone(), request.replace);
    let (known, last) = (copy.bundle_oid, copy.published);
    let (placed, hash) = tokio::task::spawn_blocking(move || {
        // What people wrote in the file of the repository stays there.
        let base = &path[..path.rfind('/').map_or(0, |at| at + 1)];
        let readme = format!("{base}{}", crate::core::bundle_readme::FILE);
        let readme = repository_readme::find(&root, &readme);
        let kept = match &readme {
            Found::Ours(kept, _) => kept.clone(),
            _ => kept,
        };
        let size = serde_json::to_vec(&bundle)?.len();
        let room = repository_bundles::MAX_BUNDLE_BYTES.saturating_sub(size);
        crate::db::shared_files::bring(&mut bundle, &shared, room)?;
        let (_, files, hash) = super::export_folder::folder_of(bundle, field, &first, &kept)?;
        let files = files
            .into_iter()
            .filter_map(|(path, bytes)| Some((path.split_once('/')?.1.to_string(), bytes)))
            .collect();
        let over = repository_bundles::Over {
            known: &known,
            last: last.as_ref(),
            replace: replace.as_deref(),
            readme: &readme,
        };
        let placed = repository_bundles::publish_over(&root, &path, files, &over)?;
        anyhow::Ok((placed, hash))
    })
    .await??;
    let answer = PublishedRepositoryBundle {
        path: placed.path.clone(),
        masked: u32::try_from(masked).unwrap_or(u32::MAX),
    };
    let save = state.db.with_conn(move |conn| {
        let tx = conn.unchecked_transaction()?;
        let (id, from, to) = (&copy.target_id, &request.path, &placed.path);
        records::record_exchange(&tx, kind, id, Some(to), &hash, &as_read)?;
        crate::db::bundle_children::record_export(&tx, id, &beside)?;
        let written = records::Published {
            oid: placed.oid,
            paths: placed.paths,
            written: placed.written,
            target_fingerprint: as_read,
        };
        records::record_published(&tx, &project_id, from, to, kind, id, &written)?;
        Ok(tx.commit()?)
    });
    save.await?;
    Ok(answer)
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "publish_bundle_tests.rs"]
mod tests;
