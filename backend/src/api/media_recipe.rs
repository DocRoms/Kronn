//! What a generation runs with, resolved once (KT-2727): when it is accepted, and
//! again only when a refused job moves to another source.

use crate::core::comfyui::{self, ComfyFamily, ComfyGenSettings, IMAGE_SIZES, VIDEO_SIZES};
use crate::models::{MediaModality, MediaParams, MediaRecipe};
use crate::AppState;

/// The recipe of `job_id` on `connection_id`. A provider that keeps its settings
/// to itself leaves only the model and the seed the caller chose.
pub async fn resolve(
    state: &AppState,
    connection_id: &str,
    modality: MediaModality,
    model: &str,
    params: &MediaParams,
    job_id: &str,
) -> MediaRecipe {
    if let Some(run) = &params.graph {
        let mut run = run.clone();
        let approved = super::media_workflows::approved(state, model).await;
        let mut seed = None;
        if let Some(approved) = approved.ok().flatten() {
            let definition = &approved.version.definition;
            let drawn = comfyui::seed_for(job_id);
            crate::core::comfyui_graph::draw_seeds(definition, &mut run.inputs, drawn);
            seed = crate::core::comfyui_graph::seed_of(definition, &run.inputs);
        }
        return MediaRecipe {
            model: model.to_string(),
            seed,
            graph: Some(run),
            ..MediaRecipe::default()
        };
    }
    let named = MediaRecipe {
        model: model.to_string(),
        seed: params.seed,
        negative_prompt: params.negative_prompt.clone(),
        seamless: params.seamless.then_some(true),
        ..MediaRecipe::default()
    };
    if connection_id != comfyui::CONNECTION_ID {
        return named;
    }
    let seed = Some(params.seed.unwrap_or_else(|| comfyui::seed_for(job_id)));
    let config = state.config.read().await.comfyui.clone();
    // Accepted with source images: the workflow checked then is the one that runs.
    let context = params.comfyui_reference_context.as_ref();
    let family = match (context, modality) {
        (Some(context), _) => Some(context.family),
        (None, MediaModality::Image) => {
            match crate::api::comfyui::reference_family(&config, model, modality) {
                Some(family) => Some(family),
                None => {
                    let base = crate::api::comfyui::base_url(&config);
                    crate::api::comfyui::model_family(&base, &config, comfyui::IMAGE_FOLDER, model)
                        .await
                }
            }
        }
        (None, MediaModality::Video | MediaModality::File) => Some(
            crate::api::comfyui::reference_family(&config, model, modality)
                .unwrap_or(ComfyFamily::Wan21T2v),
        ),
    };
    let Some(family) = family else {
        // Unknown workflow: the job fails with what to choose, as before.
        return MediaRecipe { seed, ..named };
    };
    let overrides = match context {
        Some(context) => context.settings.clone(),
        None => crate::api::comfyui::overrides_for(&config, model, modality),
    };
    local(family, &overrides, params, MediaRecipe { seed, ..named })
}

fn local(
    family: ComfyFamily,
    overrides: &ComfyGenSettings,
    params: &MediaParams,
    named: MediaRecipe,
) -> MediaRecipe {
    let settings = family.settings(overrides);
    let sizes = match family.modality() {
        MediaModality::Image => IMAGE_SIZES,
        MediaModality::Video | MediaModality::File => VIDEO_SIZES,
    };
    let size = comfyui::size_for(sizes, params.aspect_ratio.as_deref()).ok();
    let redraws = family == ComfyFamily::Sdxl && !params.reference_ids().is_empty();
    MediaRecipe {
        negative_prompt: family.takes_negative(&settings).then(|| {
            params
                .negative_prompt
                .clone()
                .or(family.default_negative().map(str::to_string))
                .unwrap_or_default()
        }),
        steps: Some(settings.steps),
        cfg: Some(settings.cfg),
        sampler: Some(settings.sampler),
        scheduler: Some(settings.scheduler),
        denoise: redraws.then(|| overrides.denoise.unwrap_or(comfyui::DEFAULT_DENOISE)),
        // Redrawn from a picture, it keeps the size of that picture, not of the ratio.
        width: size.filter(|_| !redraws).map(|(width, _)| width),
        height: size.filter(|_| !redraws).map(|(_, height)| height),
        workflow: Some(family),
        ..named
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    const SDXL: &str = "RealVisXL_V5.0_fp16.safetensors";

    fn params(seed: Option<u64>) -> MediaParams {
        MediaParams {
            seed,
            aspect_ratio: Some("16:9".into()),
            ..MediaParams::default()
        }
    }

    async fn state(overrides: ComfyGenSettings) -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let mut config = crate::core::config::default_config();
        config.comfyui.image_settings = overrides;
        config.comfyui.image_model = Some(SDXL.into());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    #[tokio::test]
    async fn a_local_recipe_holds_everything_the_workflow_runs_with() {
        let state = state(ComfyGenSettings {
            steps: Some(12),
            ..ComfyGenSettings::default()
        })
        .await;
        let model = SDXL;
        let recipe = |seed| {
            let state = state.clone();
            async move {
                resolve(
                    &state,
                    comfyui::CONNECTION_ID,
                    MediaModality::Image,
                    model,
                    &params(seed),
                    "job-1",
                )
                .await
            }
        };
        let chosen = recipe(Some(0)).await;
        assert_eq!(chosen.seed, Some(0), "zero is a seed, not an absence");
        assert_eq!((chosen.steps, chosen.cfg), (Some(12), Some(5.0)));
        assert_eq!((chosen.width, chosen.height), (Some(1344), Some(768)));
        assert_eq!(chosen.workflow, Some(ComfyFamily::Sdxl));
        assert_eq!(chosen.denoise, None, "no source image to redraw");
        let redrawn = resolve(
            &state,
            comfyui::CONNECTION_ID,
            MediaModality::Image,
            model,
            &MediaParams {
                reference_asset_ids: vec!["square".into()],
                ..params(None)
            },
            "job-1",
        )
        .await;
        assert!(redrawn.denoise.is_some());
        assert_eq!(
            redrawn.width, None,
            "the picture decides, not the 16:9 asked"
        );
        assert_eq!(
            chosen.negative_prompt.as_deref(),
            ComfyFamily::Sdxl.default_negative(),
            "the default nobody asked for is told too"
        );
        assert_eq!(
            recipe(None).await.seed,
            Some(comfyui::seed_for("job-1")),
            "a seed nobody chose is still told"
        );
    }

    #[tokio::test]
    async fn the_overrides_of_the_slot_stay_with_its_model() {
        let state = state(ComfyGenSettings {
            steps: Some(12),
            ..ComfyGenSettings::default()
        })
        .await;
        let recipe = resolve(
            &state,
            comfyui::CONNECTION_ID,
            MediaModality::Image,
            "flux1-schnell-fp8.safetensors",
            &params(None),
            "job-1",
        )
        .await;
        assert_eq!(recipe.steps, Some(4), "twelve was tuned for another model");
    }

    #[tokio::test]
    async fn a_provider_recipe_never_invents_a_seed() {
        let state = state(ComfyGenSettings::default()).await;
        let recipe = resolve(
            &state,
            "conn-a",
            MediaModality::Image,
            "m",
            &params(None),
            "job-1",
        )
        .await;
        assert_eq!(
            recipe,
            MediaRecipe {
                model: "m".into(),
                ..MediaRecipe::default()
            }
        );
    }
}
