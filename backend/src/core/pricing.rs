//! Per-model pricing for message cost, computed from the DETAILED token counters.
//!
//! Prices are USD per 1M tokens. A message's cost is only ever derived from the
//! four counters a provider actually reports (uncached input, cache reads, cache
//! writes, output) and the rates of the model that served it. There is no
//! agent-level default rate and no assumed input/output split: KT-894 found a
//! 25.2M-token Codex run priced at $111 because the total was split 60/40 and
//! the cache (98.6% of the volume) was billed at the full input rate. When a
//! counter or a rate is missing the answer is `CostOutcome::Unknown` with the
//! reason, never a figure.
//!
//! Rates updated: 2026-09-29. Sources: OpenAI and Anthropic pricing pages.
//! A model absent from the table is unknown on purpose — add its row once its
//! rate is confirmed rather than borrowing another model's. Only the
//! pass-through prefixes `litellm/`, `openrouter/`, `openai/` and `anthropic/`
//! are stripped; an alias behind `litellm/` is billed at the rate of the listed
//! model it is named after, the one assumption made, and any other prefix stays
//! unknown.

/// The counters one message is billed on. Every field is disjoint from the
/// others: `input_tokens` is the input that was NOT served from cache and is NOT
/// a cache write, so the four never overlap and a sum of them is the traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenCounters {
    /// Input billed at the full input rate.
    pub input_tokens: u64,
    /// Input served from the prompt cache. `None` means the runtime did not
    /// report it — which is not zero, and makes the cost unknowable.
    pub cache_read_tokens: Option<u64>,
    /// Input written to the prompt cache. `None` means not reported.
    pub cache_write_tokens: Option<u64>,
    pub output_tokens: u64,
}

impl TokenCounters {
    /// Anthropic shape: `input_tokens` already excludes the cache reads and
    /// writes, which are reported apart.
    pub fn from_disjoint_input(
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
    ) -> Self {
        Self {
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
        }
    }

    /// OpenAI shape: `input_tokens` INCLUDES the cached share
    /// (`cached_input_tokens`), so the uncached input is the difference. `None`
    /// when the cached share is missing or larger than the input it is part of:
    /// either way the split cannot be trusted.
    pub(crate) fn from_inclusive_input(
        input_tokens: u64,
        output_tokens: u64,
        cached_input_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
    ) -> Option<Self> {
        let cached = cached_input_tokens?;
        Some(Self {
            input_tokens: input_tokens.checked_sub(cached)?,
            cache_read_tokens: Some(cached),
            cache_write_tokens,
            output_tokens,
        })
    }

    /// Counters from what an agent's usage report carries, keyed by how THAT
    /// agent accounts its input. `None` for an agent whose cache accounting is
    /// not known here: its input total cannot be split, so it stays unpriced.
    pub fn from_agent_report(
        agent_type: &str,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
    ) -> Option<Self> {
        match agent_type {
            "ClaudeCode" => Some(Self::from_disjoint_input(
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            )),
            // OpenCode's ACP `session/prompt` usage reports `inputTokens` net of
            // `cachedReadTokens`/`cachedWriteTokens`, whatever the upstream. Its
            // `thoughtTokens` are added to the output by `acp::usage_from_prompt_result`.
            // It sends each cache counter only when it is above zero
            // (anomalyco/opencode@e673ccdcf, packages/cli/src/acp/translate.ts:177-178),
            // so for OpenCode an absent counter is a zero, not an unmeasured one.
            "OpenCode" => Some(Self::from_disjoint_input(
                input_tokens,
                output_tokens,
                cache_read_tokens.or(Some(0)),
                cache_write_tokens.or(Some(0)),
            )),
            "Codex" => Self::from_inclusive_input(
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            ),
            // OpenAI-compatible APIs count the cached share in the input. Kept
            // whole when they do not state that share: a figure to show, and
            // `message_cost` never prices a proxy from it.
            "LiteLlm" | "Custom" | "Nvidia" => Self::from_inclusive_input(
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            )
            .or(Some(Self::from_disjoint_input(
                input_tokens,
                output_tokens,
                None,
                cache_write_tokens,
            ))),
            // GeminiCli reports usage summed over every model the run used, and a
            // cost needs the counters of one served model: it stays unpriced.
            _ => None,
        }
    }

    /// Everything the provider moved: the four counters summed.
    pub fn traffic_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens.unwrap_or(0))
            .saturating_add(self.cache_write_tokens.unwrap_or(0))
            .saturating_add(self.output_tokens)
    }
}

/// Why a cost could not be computed. Kept as a closed set so a UI or a log can
/// state the reason instead of showing a bare dash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownCost {
    /// Only a token total was reported (or the agent's accounting is unknown).
    NoTokenBreakdown,
    /// The counters did not say whether input was served from cache.
    CacheReadNotReported,
    /// The counters did not say how much input was written to the cache, and
    /// this model bills cache writes apart from input.
    CacheWriteNotReported,
    /// Cache writes were reported, but this model has no separate write rate to
    /// price them with.
    CacheWriteUnpriced,
    /// The run did not record which model served it.
    ModelNotReported,
    /// No confirmed rate for the served model.
    NoRateForModel,
    /// An HTTP provider answered without a cost. Its own price applies, so a
    /// list rate for the same model name would be a guess.
    ProviderCostMissing,
}

impl UnknownCost {
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoTokenBreakdown => "only a token total was reported, not the input/output split",
            Self::CacheReadNotReported => "cache reads were not reported",
            Self::CacheWriteNotReported => "cache writes were not reported",
            Self::CacheWriteUnpriced => {
                "cache writes were reported but this model has no write rate"
            }
            Self::ModelNotReported => "the serving model was not recorded",
            Self::NoRateForModel => "no confirmed rate for the serving model",
            Self::ProviderCostMissing => "the provider returned no cost for this model",
        }
    }
}

/// A computed cost, or the reason there is none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CostOutcome {
    Known(f64),
    Unknown(UnknownCost),
}

impl CostOutcome {
    /// The figure to persist: `None` is "unknown", which is never `0.0`.
    pub fn usd(self) -> Option<f64> {
        match self {
            Self::Known(usd) => Some(usd),
            Self::Unknown(_) => None,
        }
    }
}

/// Rates of one model, per 1M tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ModelRates {
    input_per_m: f64,
    cache_read_per_m: f64,
    /// `None` when the provider does not bill cache writes apart from input.
    cache_write_per_m: Option<f64>,
    output_per_m: f64,
}

/// OpenAI bills cached input at a model-specific fraction of input and does not
/// charge for writing the cache.
const fn openai(input_per_m: f64, cache_read_per_m: f64, output_per_m: f64) -> ModelRates {
    ModelRates {
        input_per_m,
        cache_read_per_m,
        cache_write_per_m: None,
        output_per_m,
    }
}

/// Anthropic's published cache multipliers: reads at 0.1x input, 5-minute
/// writes at 1.25x input.
const fn anthropic(input_per_m: f64, output_per_m: f64) -> ModelRates {
    ModelRates {
        input_per_m,
        cache_read_per_m: input_per_m * 0.1,
        cache_write_per_m: Some(input_per_m * 1.25),
        output_per_m,
    }
}

/// Rates copied as published, for models whose cache read is not a fixed
/// fraction of input.
const fn listed(input: f64, cache_read: f64, cache_write: Option<f64>, output: f64) -> ModelRates {
    ModelRates {
        input_per_m: input,
        cache_read_per_m: cache_read,
        cache_write_per_m: cache_write,
        output_per_m: output,
    }
}

/// Model id (dated and `-latest` suffixes removed) -> rates.
const MODEL_RATES: &[(&str, ModelRates)] = &[
    // OpenAI
    ("gpt-4.1", openai(2.0, 0.5, 8.0)),
    ("gpt-4.1-mini", openai(0.4, 0.1, 1.6)),
    ("gpt-4.1-nano", openai(0.1, 0.025, 0.4)),
    ("gpt-4o", openai(2.5, 1.25, 10.0)),
    ("gpt-4o-mini", openai(0.15, 0.075, 0.6)),
    ("gpt-5", openai(1.25, 0.125, 10.0)),
    ("gpt-5-codex", openai(1.25, 0.125, 10.0)),
    ("gpt-5-mini", openai(0.25, 0.025, 2.0)),
    // Checked against LiteLLM's model_prices_and_context_window.json (2026-09-29).
    ("gpt-5.4", openai(2.5, 0.25, 15.0)),
    ("gpt-5.4-mini", openai(0.75, 0.075, 4.5)),
    ("gpt-5.5", openai(5.0, 0.5, 30.0)),
    ("gpt-5.6", openai(4.0, 0.4, 20.0)),
    ("gpt-5.6-sol", openai(4.0, 0.4, 20.0)),
    ("gpt-5.6-terra", openai(2.0, 0.2, 12.0)),
    ("gpt-5.6-luna", openai(0.2, 0.02, 1.2)),
    // Anthropic
    ("claude-3-5-haiku", anthropic(0.8, 4.0)),
    ("claude-haiku-4-5", anthropic(1.0, 5.0)),
    ("claude-3-7-sonnet", anthropic(3.0, 15.0)),
    ("claude-sonnet-4", anthropic(3.0, 15.0)),
    ("claude-sonnet-4-5", anthropic(3.0, 15.0)),
    ("claude-opus-4", anthropic(15.0, 75.0)),
    ("claude-opus-4-1", anthropic(15.0, 75.0)),
    ("claude-opus-4-5", anthropic(5.0, 25.0)),
    ("claude-opus-5", anthropic(5.0, 25.0)),
    ("claude-opus-5-5", listed(4.0, 0.2, Some(5.0), 20.0)),
    ("claude-sonnet-5", anthropic(2.0, 10.0)),
    ("claude-sonnet-5-5", anthropic(2.0, 10.0)),
    ("claude-fable-5", anthropic(10.0, 50.0)),
    ("claude-fable-5-1", listed(10.0, 0.25, Some(12.5), 50.0)),
    // https://platform.claude.com/docs/en/about-claude/pricing — standard
    // and 1M context share these rates, including five-minute cache writes.
    ("claude-fable-5-2", listed(8.0, 0.20, Some(10.0), 40.0)),
    ("claude-fable-5-2[1m]", listed(8.0, 0.20, Some(10.0), 40.0)),
];

/// Drop a trailing `-latest`, `-YYYY-MM-DD` or `-YYYYMMDD` so a snapshot id
/// resolves to its family. Anything else is left alone: an unrecognised suffix
/// must not fall through to a neighbouring model's rate.
fn strip_snapshot_suffix(model: &str) -> &str {
    if let Some(family) = model.strip_suffix("-latest") {
        return family;
    }
    let bytes = model.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    let len = bytes.len();
    // -YYYYMMDD
    if len > 9 && bytes[len - 9] == b'-' && digits(len - 8..len) {
        return &model[..len - 9];
    }
    // -YYYY-MM-DD
    if len > 11
        && bytes[len - 11] == b'-'
        && bytes[len - 6] == b'-'
        && bytes[len - 3] == b'-'
        && digits(len - 10..len - 6)
        && digits(len - 5..len - 3)
        && digits(len - 2..len)
    {
        return &model[..len - 11];
    }
    model
}

const PASSTHROUGH_PREFIXES: [&str; 4] = ["litellm/", "openrouter/", "openai/", "anthropic/"];

fn strip_passthrough_prefixes(model: &str) -> &str {
    let mut model = model;
    while let Some(rest) = PASSTHROUGH_PREFIXES
        .iter()
        .find_map(|prefix| model.strip_prefix(prefix))
    {
        model = rest;
    }
    model
}

fn rates_for_model(model: &str) -> Option<ModelRates> {
    let normalized = model.trim().to_ascii_lowercase();
    // Only known pass-through prefixes are stripped: a `litellm/<alias>` id is
    // the operator's own alias, priced only when it is a listed model's name.
    let normalized = strip_passthrough_prefixes(&normalized);
    let family = strip_snapshot_suffix(normalized);
    MODEL_RATES
        .iter()
        .find(|(id, _)| *id == family)
        .map(|(_, rates)| *rates)
}

/// Cost of one message.
///
/// `model` is the model that actually served it. `counters` is `None` when the
/// runtime only reported a token total.
pub fn message_cost(
    agent_type: &str,
    model: Option<&str>,
    counters: Option<&TokenCounters>,
) -> CostOutcome {
    // Local inference costs nothing whatever the token split, so it needs
    // neither counters nor a rate. An HTTP provider bills its own price: only
    // the cost it returns counts.
    match agent_type {
        "Ollama" => return CostOutcome::Known(0.0),
        "LiteLlm" | "Custom" | "Nvidia" => {
            return CostOutcome::Unknown(UnknownCost::ProviderCostMissing)
        }
        _ => {}
    }
    let Some(counters) = counters else {
        return CostOutcome::Unknown(UnknownCost::NoTokenBreakdown);
    };
    let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) else {
        return CostOutcome::Unknown(UnknownCost::ModelNotReported);
    };
    let Some(rates) = rates_for_model(model) else {
        return CostOutcome::Unknown(UnknownCost::NoRateForModel);
    };
    let Some(cache_read) = counters.cache_read_tokens else {
        return CostOutcome::Unknown(UnknownCost::CacheReadNotReported);
    };
    let cache_write_usd = match (counters.cache_write_tokens, rates.cache_write_per_m) {
        (Some(tokens), Some(rate)) => tokens as f64 * rate,
        (None, Some(_)) => return CostOutcome::Unknown(UnknownCost::CacheWriteNotReported),
        (None | Some(0), None) => 0.0,
        (Some(_), None) => return CostOutcome::Unknown(UnknownCost::CacheWriteUnpriced),
    };
    let usd = (counters.input_tokens as f64 * rates.input_per_m
        + cache_read as f64 * rates.cache_read_per_m
        + cache_write_usd
        + counters.output_tokens as f64 * rates.output_per_m)
        / 1_000_000.0;
    CostOutcome::Known(usd)
}

/// The model a reply is priced at: the one its runtime reported serving, when it
/// reported exactly one, else the requested model. What a discussion stores as
/// its model can be a tier alias (`haiku`) that names no rate; the reported id
/// (`claude-haiku-4-5-20251001`) does. Several reported models leave one
/// aggregate usage that no single rate prices, so there is no model then.
pub fn serving_model_for_pricing<'a>(
    requested: Option<&'a str>,
    observed: &'a [String],
) -> Option<&'a str> {
    match observed {
        [] => requested,
        [only] => Some(only.as_str()),
        _ => None,
    }
}

/// The pricing decision for one finished reply: what to persist as its cost, the
/// counters worth keeping, and why the cost is missing when it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PricedReply {
    /// `None` is unknown — never `0.0`.
    pub cost_usd: Option<f64>,
    pub counters: Option<TokenCounters>,
    /// Set only when the reply consumed tokens and still has no cost.
    pub cost_unknown: Option<UnknownCost>,
}

/// Price a finished reply. The agent's own reported cost wins when it gives one;
/// otherwise the cost is computed from `counters` at the rates of `model`, the
/// model that served the reply. A reply that consumed nothing has no cost to
/// explain.
pub fn price_reply(
    agent_type: &str,
    model: Option<&str>,
    tokens_used: u64,
    agent_reported_cost: Option<f64>,
    counters: Option<TokenCounters>,
) -> PricedReply {
    let outcome = message_cost(agent_type, model, counters.as_ref());
    let cost_usd =
        agent_reported_cost.or_else(|| if tokens_used > 0 { outcome.usd() } else { None });
    let cost_unknown = match outcome {
        CostOutcome::Unknown(reason) if cost_usd.is_none() && tokens_used > 0 => Some(reason),
        _ => None,
    };
    PricedReply {
        cost_usd,
        counters,
        cost_unknown,
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "pricing_test.rs"]
mod pricing_test;

/// A provider-reported USD amount as integer micro-USD, so usage stays `Eq`.
/// Negative or non-finite amounts are not a cost.
pub fn usd_to_micros(usd: f64) -> Option<u64> {
    (usd.is_finite() && usd >= 0.0).then(|| (usd * 1_000_000.0).round() as u64)
}
