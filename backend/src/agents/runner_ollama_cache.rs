//! Share Ollama's installed-model listing with the context budget. Only
//! versioned, parsed metadata and a dimensionless input-cost ratio go to disk.
use super::{fetch_ollama_profile, OllamaModelProfile};
use crate::core::model_catalog::ollama_discovery::{discover, OllamaTag};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OnceCell};

type Slot = Arc<OnceCell<Arc<Profile>>>;
type Servers = std::sync::Mutex<HashMap<String, Arc<Mutex<Server>>>>;

#[derive(Default)]
struct Server {
    next_refresh: Option<Instant>,
    tags: HashMap<String, OllamaTag>,
    profiles: HashMap<String, Slot>,
}

fn server(base: &str) -> Arc<Mutex<Server>> {
    static SERVERS: OnceLock<Servers> = OnceLock::new();
    SERVERS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(base.trim_end_matches('/').to_owned())
        .or_default()
        .clone()
}

fn tag_name(model: &str) -> String {
    if model.rsplit('/').next().is_some_and(|s| s.contains(':')) {
        model.to_owned()
    } else {
        format!("{model}:latest")
    }
}

impl Server {
    fn replace(&mut self, base: &str, tags: &[OllamaTag]) {
        let next: HashMap<_, _> = tags
            .iter()
            .map(|t| (tag_name(&t.name), t.clone()))
            .collect();
        self.profiles.retain(|name, _| {
            let unchanged = next
                .get(name)
                .is_some_and(|tag| self.tags.get(name) == Some(tag));
            if !unchanged {
                if let Ok(mut samples) = super::ollama_memory_samples().lock() {
                    samples.remove(&format!("{base}|{name}"));
                    if let Some(bare) = name.strip_suffix(":latest") {
                        samples.remove(&format!("{base}|{bare}"));
                    }
                }
            }
            unchanged
        });
        self.tags = next;
        self.next_refresh = Some(Instant::now() + Duration::from_secs(300));
    }

    async fn refresh_if_due(&mut self, base: &str) {
        if self.next_refresh.is_some_and(|t| t > Instant::now()) {
            return;
        }
        // A temporary outage must not pin a guess or destroy a good profile.
        if let Ok(tags) = discover(base).await {
            self.replace(base, &tags);
        } else {
            // Profile and size share a listing. Avoid back-to-back timeouts.
            self.next_refresh = Some(Instant::now() + Duration::from_secs(10));
        }
    }
}

pub(crate) async fn refresh(base: &str, tags: &[OllamaTag]) {
    server(base).lock().await.replace(base, tags);
}

pub(super) async fn size(base: &str, model: &str) -> Option<u64> {
    let server = server(base);
    let mut state = server.lock().await;
    state.refresh_if_due(base).await;
    state
        .tags
        .get(&tag_name(model))
        .map(|t| t.size)
        .filter(|n| *n > 0)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    profile: OllamaModelProfile,
    ratio: u64,
}

pub(super) struct Profile {
    pub(super) model: OllamaModelProfile,
    path: Option<PathBuf>,
    ratio: Mutex<u64>,
}

fn path_for(base: &str, name: &str, digest: &str) -> Option<PathBuf> {
    if digest.trim().is_empty() {
        return None;
    }
    let key: String = Sha256::digest(format!("{}\0{name}\0{digest}", base.trim_end_matches('/')))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(
        crate::core::config::config_dir()
            .ok()?
            .join("ollama-cache")
            .join(format!("v1-{key}.json")),
    )
}

impl Profile {
    async fn load(base: &str, model: &str, path: Option<PathBuf>) -> Result<Arc<Self>, ()> {
        if let Some(file) = &path {
            if tokio::fs::symlink_metadata(file)
                .await
                .is_ok_and(|m| m.is_file() && m.len() <= 16_384)
            {
                if let Some(saved) = tokio::fs::read(file)
                    .await
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
                {
                    return Ok(Arc::new(Self {
                        model: saved.profile,
                        path,
                        ratio: Mutex::new(saved.ratio.min(40)),
                    }));
                }
            }
        }
        let profile = Self {
            model: fetch_ollama_profile(base, model).await.ok_or(())?,
            path,
            ratio: Mutex::new(0),
        };
        profile.save(0).await;
        Ok(Arc::new(profile))
    }

    async fn save(&self, ratio: u64) {
        let Some(file) = self.path.clone() else {
            return;
        };
        let saved = Saved {
            profile: self.model.clone(),
            ratio,
        };
        // The cache is disposable. A read-only data directory cannot fail a turn.
        let _ = tokio::task::spawn_blocking(move || {
            let Some(parent) = file.parent() else { return };
            let Ok(bytes) = serde_json::to_vec(&saved) else {
                return;
            };
            if bytes.len() <= 16_384 && std::fs::create_dir_all(parent).is_ok() {
                let _ = crate::core::atomic_file::atomic_write_bytes(&file, &bytes);
            }
        })
        .await;
    }

    // Twentieths of the normal prompt estimate. Never reduce that baseline.
    // Keep one extra 5% step above a measured overrun, up to twice baseline.
    pub(super) async fn margin(&self) -> Margin {
        Margin(*self.ratio.lock().await)
    }

    pub(super) async fn observe(&self, baseline: u64, actual: u64, window: u64) {
        // Tiny inputs are dominated by the template. An exhausted window may
        // report a truncated input. Neither is representative of the next run.
        if baseline < 128 || actual == 0 || actual >= window.saturating_sub(64) {
            return;
        }
        let measured = actual.saturating_mul(20).div_ceil(baseline).min(40);
        let mut ratio = self.ratio.lock().await;
        // React immediately to a denser input and let isolated spikes decay.
        let next = measured.max(ratio.saturating_sub(1));
        if next != *ratio {
            *ratio = next;
            self.save(next).await;
        }
    }
}

#[derive(Default)]
pub(super) struct Margin(u64);

impl Margin {
    pub(super) fn reserve(&self, baseline: u64, ceiling: u64) -> u64 {
        // An unusual previous turn must not reduce the next reply to one token.
        // Leave the usual minimum reply where the unadjusted prompt permits it.
        let ratio = if self.0 > 20 {
            (self.0 + 1).min(40)
        } else {
            20
        };
        let maximum = ceiling.saturating_sub(super::OLLAMA_NUM_PREDICT_FLOOR);
        baseline
            .saturating_mul(ratio)
            .div_ceil(20)
            .min(maximum)
            .max(baseline)
    }
}

pub(super) async fn profile(base: &str, model: &str) -> Option<Arc<Profile>> {
    let name = tag_name(model);
    let (slot, path) = {
        let server = server(base);
        let mut state = server.lock().await;
        state.refresh_if_due(base).await;
        let path = state
            .tags
            .get(&name)
            .and_then(|tag| path_for(base, &name, &tag.digest));
        (state.profiles.entry(name).or_default().clone(), path)
    };
    // Same-model callers share a probe. Different models still run in parallel.
    slot.get_or_try_init(|| Profile::load(base, model, path))
        .await
        .ok()
        .cloned()
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn mock_show(server: &MockServer, expected: u64) {
        Mock::given(method("POST"))
            .and(path("/api/show"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "model_info": {"qwen.context_length":65536},
                "details":{"format":"gguf"},
                "capabilities":["completion","thinking"],
                "template":"do not persist server templates",
                "modelfile":"private local path"
            })))
            .expect(expected)
            .mount(server)
            .await;
    }

    fn tag(digest: &str) -> OllamaTag {
        OllamaTag {
            name: "test-calibration:latest".into(),
            size: 12_345,
            digest: digest.into(),
            modified_at: String::new(),
        }
    }

    #[tokio::test]
    async fn one_probe_survives_a_restart_and_a_new_digest_starts_fresh() {
        let api = MockServer::start().await;
        let base = api.uri();
        let digest = uuid::Uuid::new_v4().to_string();
        mock_show(&api, 2).await;
        let model = "test-calibration";
        refresh(&base, &[tag(&digest)]).await;
        let (one, two) = tokio::join!(
            profile(&base, model),
            profile(&base, "test-calibration:latest")
        );
        let one = one.unwrap();
        assert!(Arc::ptr_eq(&one, &two.unwrap()));
        assert_eq!(size(&base, model).await, Some(12_345));
        assert_eq!(one.model.context_length, Some(65536));
        one.observe(1000, 1300, 4096).await;
        let file = one.path.as_ref().unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        for secret in ["do not persist", "private local", &digest, &base, model] {
            assert!(!text.contains(secret));
        }
        // Lose all in-memory data just as on cold startup.
        *server(&base).lock().await = Server::default();
        refresh(&base, &[tag(&digest)]).await;
        let restored = profile(&base, model).await.unwrap();
        assert!(!Arc::ptr_eq(&one, &restored));
        assert_eq!(restored.margin().await.reserve(1000, 4096), 1350);
        assert_eq!(
            restored.model.capabilities().unwrap(),
            ["completion", "thinking"]
        );
        refresh(&base, &[tag(&format!("{digest}-new"))]).await;
        let replaced = profile(&base, model).await.unwrap();
        assert_eq!(replaced.margin().await.reserve(1000, 4096), 1000);
        assert_ne!(one.path, replaced.path);
        assert_ne!(
            one.path,
            path_for("http://different.invalid", &tag_name(model), &digest)
        );
        assert_ne!(one.path, path_for(&base, "another-model", &digest));
    }

    #[tokio::test]
    async fn unreliable_measurements_are_ignored_and_spikes_decay() {
        let p = Profile {
            model: super::super::parse_ollama_model_profile(&json!({})),
            path: None,
            ratio: Mutex::new(0),
        };
        assert!(path_for("local", "m", "").is_none());
        for (estimate, count) in [(0, 1), (100, 280), (500, 0), (500, 4090), (500, 5000)] {
            p.observe(estimate, count, 4096).await;
        }
        assert_eq!(p.margin().await.reserve(500, 4096), 500);
        p.observe(500, 3000, 4096).await;
        assert_eq!(p.margin().await.reserve(500, 4096), 1000);
        assert_eq!(p.margin().await.reserve(1500, 2048), 1500);
        assert_eq!(p.margin().await.reserve(900, 2048), 1024);
        for _ in 0..25 {
            p.observe(500, 400, 4096).await;
        }
        assert_eq!(p.margin().await.reserve(500, 4096), 500);
    }

    #[tokio::test]
    async fn stale_or_unwritable_cache_does_not_block_a_request() {
        let api = MockServer::start().await;
        mock_show(&api, 2).await;
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken");
        std::fs::write(&broken, "{").unwrap();
        for file in [broken, dir.path().to_path_buf()] {
            let model = Profile::load(&api.uri(), "a", Some(file)).await.unwrap();
            assert_eq!(model.model.context_length, Some(65536));
        }
    }
}
