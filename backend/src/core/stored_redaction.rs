//! Stored text served again on every read (a run's step outputs, the API call
//! log), masked by [`redact::redact_stored_text`]. That pass runs the
//! structural reader and the baseline readers over the whole text, and a client
//! polls a running run: [`redact_memoized`] pays it once per content while the
//! memo keeps it, as [`content_memo`] explains (KT-2285).
//!
//! An agent's text about to be written is masked before the closure that
//! writes it ([`AgentOutputAhead`]), and handed to that closure only.

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::{Arc, LazyLock};

use crate::core::content_memo::{self, ContentMemo};
use crate::core::redact;

/// Upper bound on what the memo keeps. A running hourly cron run stores about
/// 5 MB of step output, and most of it comes back unchanged.
const MEMO_BUDGET: usize = 32 * 1024 * 1024;

/// What an entry costs besides its masked text: its key (64 hex characters,
/// held by the map and the eviction queue) and their bookkeeping. A text the
/// redaction leaves as it was keeps no copy.
const ENTRY_WEIGHT: usize = 256;

/// The masked text by the fingerprint of the stored one; `None` when the
/// redaction left it as it was.
static MEMO: LazyLock<ContentMemo<Option<Arc<str>>>> =
    LazyLock::new(|| ContentMemo::new(MEMO_BUDGET));

/// A stored text as served: as stored, or masked and shared with the memo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Masked<'a> {
    Unchanged(&'a str),
    Changed(Arc<str>),
}

impl std::ops::Deref for Masked<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Unchanged(text) => text,
            Self::Changed(masked) => masked,
        }
    }
}

/// [`redact::redact_stored_text`] of `text`, run once per content: the same
/// text read again is served from memory, a changed one is masked again.
pub fn redact_memoized(text: &str) -> Masked<'_> {
    let key = content_memo::fingerprint(&[b"stored-text", text.as_bytes()]);
    let masked = MEMO
        .get_or_try_insert(
            &key,
            // An `Arc<str>` holds exactly its length.
            |masked: &Option<Arc<str>>| ENTRY_WEIGHT + masked.as_ref().map_or(0, |m| m.len()),
            || {
                let masked = redact_once(text);
                Ok::<_, std::convert::Infallible>((masked != text).then(|| Arc::from(masked)))
            },
        )
        .unwrap_or_else(|never| match never {});
    match masked.as_ref() {
        Some(masked) => Masked::Changed(Arc::clone(masked)),
        None => Masked::Unchanged(text),
    }
}

/// [`redact::redact_stored_text`] of a text masked once, a row about to be
/// written: nothing is kept.
pub fn redact_once(text: &str) -> String {
    #[cfg(any(test, feature = "test-support"))]
    hooks::count(text);
    redact::redact_stored_text(text)
}

fn redact_agent_output_once(text: &str) -> String {
    #[cfg(any(test, feature = "test-support"))]
    hooks::count(text);
    redact::redact_agent_output(text)
}

/// Agent texts masked by [`redact::redact_agent_output`] before the closure
/// that stores them, each beside the exact text it came from. Nothing else
/// keeps them: a text the closure has not scrubbed of its lent values yet
/// leaves no copy behind (KT-2285).
#[derive(Default)]
pub struct AgentOutputAhead(Vec<(String, Option<String>)>);

thread_local! {
    static AHEAD: RefCell<Option<AgentOutputAhead>> = const { RefCell::new(None) };
}

impl AgentOutputAhead {
    /// Masks `texts` on a blocking thread. A failed pass hands nothing on: the
    /// closure then masks the texts itself.
    pub async fn mask(texts: Vec<String>) -> Self {
        let masked = tokio::task::spawn_blocking(move || {
            let pairs = texts.into_iter().map(|text| {
                let masked = redact_agent_output_once(&text);
                let masked = (masked != text).then_some(masked);
                (text, masked)
            });
            Self(pairs.collect())
        })
        .await;
        masked.unwrap_or_else(|error| {
            tracing::error!("masking an agent's text ahead failed: {error}");
            Self::default()
        })
    }

    /// Runs `f`, the closure holding the connection, with these texts at hand
    /// for [`redact_agent_output_ahead`].
    pub fn scope<R>(self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<AgentOutputAhead>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let previous = self.0.take();
                let _ = AHEAD.try_with(|slot| slot.replace(previous));
            }
        }
        let _restore = Restore(AHEAD.with(|slot| slot.replace(Some(self))));
        f()
    }
}

/// [`redact::redact_agent_output`] of `text`: the result masked ahead when the
/// current [`AgentOutputAhead::scope`] holds exactly this text, else masked here.
pub fn redact_agent_output_ahead(text: &str) -> Cow<'_, str> {
    let ahead = AHEAD.with(|slot| {
        let slot = slot.borrow();
        let pairs = slot.as_ref().map_or(&[][..], |ahead| &ahead.0[..]);
        pairs
            .iter()
            .find(|(input, _)| input == text)
            .map(|(_, masked)| masked.clone())
    });
    match ahead {
        Some(Some(masked)) => Cow::Owned(masked),
        Some(None) => Cow::Borrowed(text),
        None => Cow::Owned(redact_agent_output_once(text)),
    }
}

/// What the tests read to prove a text is not masked twice, nor on the
/// runtime thread, nor while a database connection is held.
#[cfg(any(test, feature = "test-support"))]
mod hooks {
    use std::cell::Cell;
    use std::sync::{Mutex, PoisonError};

    thread_local! {
        static ON_THIS_THREAD: Cell<usize> = const { Cell::new(0) };
    }
    static WATCHED: Mutex<Vec<(String, Redactions)>> = Mutex::new(Vec::new());

    /// The redactions of the texts holding one marker.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Redactions {
        pub total: usize,
        /// Run by a closure holding a database connection.
        pub inside_a_closure: usize,
    }

    pub(super) fn count(text: &str) {
        ON_THIS_THREAD.with(|count| count.set(count.get() + 1));
        let inside = crate::db::inside_a_connection_closure();
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        for (marker, seen) in watched.iter_mut() {
            if text.contains(marker.as_str()) {
                seen.total += 1;
                seen.inside_a_closure += usize::from(inside);
            }
        }
    }

    /// The redactions this thread has run; a memo hit runs none.
    pub fn redactions_on_this_thread() -> usize {
        ON_THIS_THREAD.with(Cell::get)
    }

    /// The redactions, on any thread, of the texts holding `marker`, counted
    /// from the first call that names it.
    pub fn redactions_of(marker: &str) -> Redactions {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, seen)) = watched.iter().find(|(known, _)| known == marker) {
            return *seen;
        }
        watched.push((marker.to_string(), Redactions::default()));
        Redactions::default()
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use hooks::{redactions_of, redactions_on_this_thread, Redactions};

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// A text no other test masks, so the shared memo cannot hold it yet.
    fn unique(text: &str) -> String {
        format!("[{}]\n{text}", uuid::Uuid::new_v4())
    }

    #[test]
    fn a_text_read_again_unchanged_is_masked_once_and_a_changed_one_again() {
        let text = unique("HTTP 401 token=rawTokenValue42");
        let before = redactions_on_this_thread();
        let first = redact_memoized(&text).to_string();
        let second = redact_memoized(&text).to_string();
        assert_eq!(redactions_on_this_thread() - before, 1, "read twice");
        assert_eq!(first, second);
        assert!(!first.contains("rawTokenValue42"), "{first}");

        let changed = format!("{text} password=hunter2Secret");
        let third = redact_memoized(&changed);
        assert_eq!(redactions_on_this_thread() - before, 2, "changed once");
        assert!(!third.contains("hunter2Secret"), "{}", &*third);
    }

    /// A form body whose password value starts the next line: the baseline
    /// reader masks it, the structural reader keeps it (measured 2026-12-07).
    const BASELINE_ONLY: &str = "'a=1&password='\nhunter2Secret";

    #[test]
    fn a_memoized_read_serves_the_bytes_of_the_uncached_redaction() {
        assert!(
            !crate::core::baseline::redact::redact_stored_text(BASELINE_ONLY)
                .contains("hunter2Secret"),
            "the baseline reader masks it"
        );
        let inputs = [
            BASELINE_ONLY.to_string(),
            // A secret exactly as long as the mask that replaces it.
            "token=Qk7SecretVal99".to_string(),
            serde_json::json!({
                "issues": [{"description": "curl -H \"X-Api-Token: Qk7SecretValue9\" https://x.example"}],
                "next": "https://u:pw0rdValue@api.example.com/v1/items?api_key=Qk7SecretValue9",
            })
            .to_string(),
            "No secret here, only prose: été, 日本, 🎉.".to_string(),
        ];
        for input in inputs {
            let input = unique(&input);
            let uncached = redact::redact_stored_text(&input);
            assert!(!uncached.contains("hunter2Secret"), "{uncached}");
            for read in ["first", "memoized"] {
                let served = redact_memoized(&input);
                assert_eq!(&*served, uncached, "{read} read of {input:?}");
                assert_eq!(matches!(served, Masked::Unchanged(_)), uncached == input);
            }
        }
    }

    /// A text the two passes mask differently: the agent pass keeps a URL's
    /// query, the stored-text pass drops it.
    fn masked_apart(marker: &str) -> String {
        format!("{marker} https://u:pw0rdValue@h.example/x?api_key=Qk7SecretValue9 token=Qk7SecretVal99")
    }

    /// KT-2285 — the stored-text memo never serves the agent pass, nor the
    /// reverse, whichever runs first on the same text.
    #[tokio::test]
    async fn the_stored_and_agent_passes_never_share_a_result() {
        for agent_first in [true, false] {
            let text = masked_apart(&uuid::Uuid::new_v4().to_string());
            let stored = redact::redact_stored_text(&text);
            let agent = redact::redact_agent_output(&text);
            assert_ne!(stored, agent, "the passes must differ on {text:?}");
            let agent_pass = || async {
                AgentOutputAhead::mask(vec![text.clone()])
                    .await
                    .scope(|| redact_agent_output_ahead(&text).into_owned())
            };
            if agent_first {
                assert_eq!(agent_pass().await, agent);
                assert_eq!(&*redact_memoized(&text), stored);
            } else {
                assert_eq!(&*redact_memoized(&text), stored);
                assert_eq!(agent_pass().await, agent);
            }
            assert_eq!(&*redact_memoized(&text), stored, "read again");
        }
    }

    /// KT-2285 — what the closure takes from the ahead pass is byte for byte
    /// the uncached agent pass; a text it was not masked from is masked there.
    #[tokio::test]
    async fn a_text_masked_ahead_is_the_uncached_agent_pass() {
        let inputs: Vec<String> = [
            // As long as the mask that replaces it: the masked text keeps its length.
            "token=Qk7SecretVal99",
            r#"{"mcpServers": {"github": {"env": {"GITHUB_PERSONAL_ACCESS_TOKEN": "t0kenNotShapedLikeAVendor01"}}}}"#,
            "let token = lexer.next_token(); // nothing to mask, été 日本 🎉",
        ]
        .iter()
        .map(|text| unique(text))
        .collect();
        let uncached: Vec<String> = inputs
            .iter()
            .map(|t| redact::redact_agent_output(t))
            .collect();
        assert_eq!(uncached[0].len(), inputs[0].len());
        assert_ne!(uncached[0], inputs[0]);
        assert_eq!(uncached[2], inputs[2]);

        let other = unique("token=Qk7SecretVal99");
        let before = redactions_on_this_thread();
        let (served, here) = AgentOutputAhead::mask(inputs.clone()).await.scope(|| {
            let served: Vec<String> = inputs
                .iter()
                .map(|t| redact_agent_output_ahead(t).into_owned())
                .collect();
            (served, redact_agent_output_ahead(&other).into_owned())
        });
        assert_eq!(served, uncached);
        assert_eq!(
            redactions_on_this_thread() - before,
            1,
            "only the other text"
        );
        assert_eq!(here, redact::redact_agent_output(&other));
        assert_eq!(
            redact_agent_output_ahead(&inputs[0]),
            uncached[0],
            "masked again out of the scope"
        );
    }

    /// KT-2285 — the CPU time of polling a 5 MB run, as `get_run` serves it:
    /// the stored JSON parsed, every step output masked, the run serialized.
    /// `cargo test --release -p kronn-store --lib polling_a_5_mb_run -- --ignored --nocapture`
    #[cfg(unix)] // reads the CPU time through getrusage, which Windows lacks
    #[test]
    #[ignore = "a measurement, run by hand in a release build"]
    fn polling_a_5_mb_run() {
        fn cpu_seconds() -> f64 {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
            // SAFETY: getrusage fills the struct it is handed.
            let usage = unsafe {
                libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
                usage.assume_init()
            };
            let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
            seconds(usage.ru_utime) + seconds(usage.ru_stime)
        }
        let line = |step: usize, row: usize| {
            format!(
                "{{\"key\":\"PROJ-{row}\",\"summary\":\"Step {step} item {row}: check the \
                 deployment of https://api.example.com/v1/items/{row}?page=2\",\
                 \"description\":\"curl -H \\\"Authorization: Bearer abc{row}def\\\" \
                 https://x.example/{row} && echo done\",\"status\":\"Open\",\"points\":{row}}}\n"
            )
        };
        let marker = uuid::Uuid::new_v4();
        let steps: Vec<crate::models::StepResult> = (0..40)
            .map(|step| {
                let mut output = format!("run {marker} step {step}\n");
                let mut row = 0;
                while output.len() < 128 * 1024 {
                    output.push_str(&line(step, row));
                    row += 1;
                }
                serde_json::from_value(serde_json::json!({
                    "step_name": format!("step-{step}"),
                    "status": "Success",
                    "output": output,
                    "duration_ms": 1,
                }))
                .unwrap()
            })
            .collect();
        let stored = serde_json::to_string(&steps).unwrap();
        println!("step_results_json: {} bytes", stored.len());

        type Mask<'a> = &'a dyn Fn(&mut crate::models::StepResult);
        let poll = |mask: Mask| {
            let start = cpu_seconds();
            let mut steps: Vec<crate::models::StepResult> = serde_json::from_str(&stored).unwrap();
            steps.iter_mut().for_each(mask);
            std::hint::black_box(serde_json::to_string(&steps).unwrap());
            cpu_seconds() - start
        };
        let uncached = |step: &mut crate::models::StepResult| {
            step.output = redact::redact_stored_text(&step.output);
        };
        let memoized = |step: &mut crate::models::StepResult| {
            if let Masked::Changed(masked) = redact_memoized(&step.output) {
                step.output = masked.to_string();
            }
        };
        let passes: [(&str, Mask); 2] = [
            ("before (uncached)", &uncached),
            ("after (memoized)", &memoized),
        ];
        for (name, mask) in passes {
            let times: Vec<f64> = (0..5).map(|_| poll(mask)).collect();
            println!(
                "{name}: first poll {:.3} s CPU, next four {:.3} s CPU each on average",
                times[0],
                times[1..].iter().sum::<f64>() / 4.0
            );
        }
    }
}
