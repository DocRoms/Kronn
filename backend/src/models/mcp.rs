// MCP (Model Context Protocol) — server registry, transports, configs,
// + the API capability declaration (REST endpoints) that lets a plugin
// expose curl-based access alongside (or instead of) an MCP transport.
//
// Also hosts the small MCP context-files types — the optional, manually
// editable `<docs>/operations/mcp-servers/<slug>.md` notes managed from the
// MCP page UI. (No longer auto-generated; agents get MCP capabilities via the
// injected `=== AVAILABLE APIs ===` block built from `api_spec`.)

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ─── MCP server registry + transport ──────────────────────────────────────

/// An MCP server type (e.g. "GitHub", "Atlassian", "Context7").
///
/// A plugin can have MCP capability (via `transport`), API capability (via
/// `api_spec`), or BOTH — e.g. Jira exposes both a `@modelcontextprotocol`
/// server and a REST API, and a hybrid plugin lets the agent pick the
/// right tool. API-only plugins use `McpTransport::ApiOnly` as a sentinel.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub description: String,
    pub transport: McpTransport,
    pub source: McpSource,
    /// When present, the plugin exposes a REST API. Emitted into the agent's
    /// `--append-system-prompt` as a secret-free `=== AVAILABLE APIs ===`
    /// block; authenticated execution goes through `api_call`. NULL = MCP only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_spec: Option<ApiSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum McpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
    },
    Sse {
        url: String,
    },
    Streamable {
        url: String,
    },
    /// Plugin has no MCP transport — it's API-only. The sync code MUST skip
    /// these when writing `.mcp.json`; capability metadata lives in
    /// `api_spec` and authenticated execution goes through the API broker.
    ApiOnly,
}

// ─── REST API capability ──────────────────────────────────────────────────

/// REST API capability for a plugin.
///
/// Stored on `McpServer` to let a plugin expose an HTTP API alongside (or
/// instead of) an MCP transport. The value is serialized into the
/// `mcp_servers.api_spec_json` column (migration 035) and reused by the
/// prompt-injection path that emits `=== AVAILABLE APIs ===` blocks.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiSpec {
    pub base_url: String,
    pub auth: ApiAuthKind,
    /// Short list of the most useful endpoints. Not exhaustive — the UI
    /// surfaces `docs_url` for the full reference. Agents may call
    /// undocumented endpoints if they know the path; this list is
    /// primarily a hint + curl example.
    pub endpoints: Vec<ApiEndpoint>,
    /// URL of the vendor's API reference documentation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    /// Additional config keys the user must provide on top of the credential
    /// (e.g. Chartbeat's `host=example.com`). Stored alongside the secret
    /// in the config's encrypted env and surfaced to agents only as
    /// `${ENV.KEY}` broker references — never as literal prompt values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_keys: Vec<ApiConfigKey>,
    /// Headers the broker sends on every call, whatever the auth kind
    /// (e.g. Notion's mandatory `Notion-Version`). A header given on the
    /// call itself overrides the default of the same name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_headers: Vec<ApiDefaultHeader>,
    /// Path of the declared endpoint the "Test" button calls to check the
    /// credentials. Only a `GET` without path parameters qualifies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub test_endpoint: Option<String>,
}

/// Last path segments that answer "who am I" or check the token without side
/// effects: `/me` (Microsoft Graph, Spotify, SCIM `/Me`), `/users/@me`
/// (Discord), `/users/me.json` (Zendesk), `/userinfo` (OpenID Connect),
/// `/myself` (Jira), `/whoami` (Airtable), `/tokens/verify` (Cloudflare),
/// `/validate` (Datadog). `ping`/`health` are left out: often public, they
/// would pass with a wrong token.
const IDENTITY_SEGMENTS: &[&str] = &[
    "me", "whoami", "self", "myself", "user", "userinfo", "viewer", "account", "profile",
    "current", "verify", "validate",
];

/// Last path segment, lower-cased, without a leading `@` or a `.json`/`.xml`.
fn identity_segment(path: &str) -> String {
    let last = path
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let last = last.trim_start_matches('@').to_ascii_lowercase();
    last.strip_suffix(".json")
        .or_else(|| last.strip_suffix(".xml"))
        .unwrap_or(&last)
        .to_string()
}

impl ApiEndpoint {
    /// A `GET` the probe can call as-is: no `{param}` left to fill.
    pub fn is_testable(&self) -> bool {
        self.method.trim().eq_ignore_ascii_case("GET") && !self.path.contains('{')
    }
}

impl ApiSpec {
    /// Endpoint the readiness probe calls: the selected one when it still
    /// qualifies, otherwise the most identity-like testable endpoint, then
    /// the first testable one. Keep in lockstep with the form's default
    /// (`frontend/src/components/plugins/testEndpoint.ts`).
    pub fn probe_endpoint(&self) -> Option<&str> {
        let testable = || self.endpoints.iter().filter(|e| e.is_testable());
        if let Some(chosen) = self.test_endpoint.as_deref() {
            if let Some(endpoint) = testable().find(|e| e.path == chosen) {
                return Some(endpoint.path.as_str());
            }
        }
        let identity =
            |e: &&ApiEndpoint| IDENTITY_SEGMENTS.contains(&identity_segment(&e.path).as_str());
        testable()
            .find(identity)
            .or_else(|| testable().next())
            .map(|e| e.path.as_str())
    }
}

/// Fixed request header declared on an API plugin. `value` is a literal
/// or contains `${ENV.KEY}` references to the config's fields, resolved
/// server-side so the value never reaches agent prompts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiDefaultHeader {
    pub name: String,
    pub value: String,
}

crate::debug_without_secrets!(ApiDefaultHeader { name; masked: value });

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ApiAuthKind {
    /// API key passed as a query parameter, e.g. `?apikey=...` (Chartbeat).
    ApiKeyQuery { param_name: String, env_key: String },
    /// API key passed as a header, e.g. `X-API-Key: ...`.
    ApiKeyHeader {
        header_name: String,
        env_key: String,
    },
    /// Bearer token in `Authorization: Bearer ...`.
    Bearer { env_key: String },
    /// HTTP Basic — `Authorization: Basic <base64(user:password)>`. Used by
    /// Jira Cloud (`email:api_token`), Bitbucket Cloud, and any other
    /// vendor that ships a "user + secret" token pair. Both halves come
    /// from the encrypted config env so Kronn never stores them in
    /// plaintext.
    Basic {
        user_env: String,
        password_env: String,
    },
    /// HTTP Basic with the API key as the username and an empty password
    /// — `Authorization: Basic <base64(API_KEY:)>`. The flavor used by
    /// SpeedCurve, Stripe, and a few other API-key-only providers that
    /// chose Basic as the wire format. Reduces the env-key footprint to
    /// 1 (the secret) and avoids forcing operators to type a placeholder
    /// "empty password" in Settings → APIs.
    BasicApiKey { env_key: String },
    /// Resolve a token from a trusted local CLI command at request time, then
    /// inject the command output into the API call without persisting that
    /// output in Kronn or in generated MCP configuration files. A registry
    /// entry may separately declare an encrypted fallback key. Registry
    /// definitions are the only source of this command contract; custom
    /// plugins cannot create one.
    ///
    /// Fastly uses this with `fastly auth token`, allowing the same local CLI
    /// identity to power both the CLI-backed MCP server and deterministic
    /// `ApiCall` steps.
    CliToken {
        command: String,
        args: Vec<String>,
        inject: TokenInjection,
        /// Optional encrypted config key used only if the local CLI cannot
        /// resolve its own credential. Built-in registry entries alone may
        /// declare this fallback.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        fallback_env_key: Option<String>,
    },
    /// OAuth2 client-credentials grant — Kronn exchanges `client_id` +
    /// `client_secret` against `token_url` to get a short-lived
    /// `access_token`, caches it until expiry, and injects a fresh
    /// `Authorization: Bearer <token>` server-side in the API broker.
    ///
    /// `extra_headers` lets the spec declare other headers Kronn should
    /// inject server-side (e.g. Adobe's `x-api-key: <client_id>` +
    /// `x-proxy-global-company-id: <company_id>`). Values can reference
    /// config env keys via `{ENV_KEY}` placeholders, but literal values
    /// never enter agent prompts.
    OAuth2ClientCredentials {
        token_url: String,
        client_id_env: String,
        client_secret_env: String,
        scope: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extra_headers: Vec<OAuth2ExtraHeader>,
    },
    /// 0.8.6 — generic token-exchange auth. Generalises
    /// `OAuth2ClientCredentials` to support APIs that ship a custom
    /// 2-step auth flow with non-standard body shape, field names, or
    /// token JSON path. Use when the vendor doesn't conform to RFC 6749
    /// client-credentials but DOES follow the "POST creds → get
    /// access_token → Authorization: Bearer …" pattern. Reference
    /// implementation: Didomi's `POST /sessions` with JSON body
    /// `{type, key, secret}` and response `{access_token}`. Also fits
    /// many enterprise auth-0/Salesforce-flavored APIs.
    ///
    /// Token cache is reused from `OAuth2ClientCredentials` (same
    /// `AppState.oauth2_cache` Mutex<HashMap<config_id, CachedToken>>)
    /// so refresh / TTL semantics are identical.
    TokenExchange {
        /// Endpoint relative to the plugin's `base_url`. Examples:
        /// `/sessions`, `/oauth/token`, `/v1/auth/exchange`.
        endpoint: String,
        /// HTTP method — typically `POST`, occasionally `PUT`.
        #[serde(default = "default_token_exchange_method")]
        method: String,
        /// Request body template. String leaves support `${ENV.KEY}`
        /// substitution from the decrypted env (e.g. `"${ENV.API_KEY}"`).
        /// Non-string leaves pass through as-is.
        /// Didomi example:
        /// ```json
        /// {"type": "api-key", "key": "${ENV.API_KEY}", "secret": "${ENV.API_SECRET}"}
        /// ```
        body_template: serde_json::Value,
        /// Body serialization format on the wire.
        #[serde(default)]
        body_format: TokenExchangeBodyFormat,
        /// JSONPath to extract the token from the response. Examples:
        /// `$.access_token`, `$.data.token`, `$.session.bearer`.
        token_jsonpath: String,
        /// Cached-token TTL in seconds. Kronn refreshes at T-30s
        /// safety margin. `0` disables caching (re-exchange every call,
        /// only useful for testing).
        #[serde(default = "default_token_exchange_ttl")]
        ttl_seconds: u64,
        /// How to inject the resulting token into subsequent calls on
        /// THIS plugin's endpoints.
        #[serde(default)]
        inject: TokenInjection,
        /// Defensive: env_keys the spec needs the user to fill. Empty
        /// is permitted but the form/validator can use this to flag
        /// missing creds before the exchange fires.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        creds_env_keys: Vec<String>,
    },
    /// No auth (public endpoints).
    #[default]
    None,
}

fn default_token_exchange_method() -> String {
    "POST".to_string()
}
fn default_token_exchange_ttl() -> u64 {
    3600
}

/// 0.8.6 — Body serialization format for `TokenExchange`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub enum TokenExchangeBodyFormat {
    /// JSON body (`Content-Type: application/json`). Didomi, Auth0,
    /// most modern API platforms.
    #[default]
    Json,
    /// Form URL-encoded body (`application/x-www-form-urlencoded`).
    /// Matches the canonical OAuth2 RFC 6749 wire format.
    FormUrlEncoded,
}

/// 0.8.6 — How to inject a freshly-exchanged token into the actual API
/// call. The 90% case is Bearer header — but some vendors (Anthropic
/// itself, some legacy SOAP gateways) put it elsewhere.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum TokenInjection {
    /// `Authorization: Bearer <token>` — the default and most common.
    #[default]
    BearerHeader,
    /// Custom header — `<name>: <token>` (no `Bearer ` prefix).
    CustomHeader { name: String },
    /// Query string param — `?<name>=<token>`.
    QueryParam { name: String },
}

/// Static header injected server-side alongside the `Authorization: Bearer`
/// from an OAuth2 exchange. Used for providers (Adobe Analytics, some Salesforce
/// endpoints) that require extra identification headers beyond the
/// bearer token. `value_template` supports `{ENV_KEY}` substitution from
/// the config's env map.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OAuth2ExtraHeader {
    pub name: String,
    pub value_template: String,
}

// KT-2053 — `value_template` may be a literal secret, as
// `ApiDefaultHeader.value`: `Debug` masks it.
crate::debug_without_secrets!(OAuth2ExtraHeader { name; masked: value_template });

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiEndpoint {
    pub path: String,
    /// `"GET"`, `"POST"`, etc. Kept free-form to avoid constraining agents
    /// that want to call a rare verb.
    pub method: String,
    pub description: String,
}

// ─── Agent access policy (KT-1026) ───────────────────────────────────────

/// Who may reach a plugin, or one of its endpoints, through Kronn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ApiAccessRule {
    All,
    /// Only the listed agents, each optionally pinned to one model.
    Agents {
        agents: Vec<ApiAccessSubject>,
    },
    /// Only a model served on this machine, in a conversation or workflow
    /// where every agent is local too.
    LocalOnly,
    Blocked,
}

/// One allowed agent; `model: None` admits every model of that agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiAccessSubject {
    pub agent: super::AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
}

/// A rule for one endpoint (method + path template), overriding the plugin's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiEndpointAccess {
    pub method: String,
    pub path: String,
    pub access: ApiAccessRule,
}

/// A plugin's access policy. Its presence switches the broker to strict mode:
/// only declared endpoints (the spec's and these) may be called.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiAccessPolicy {
    pub access: ApiAccessRule,
    #[serde(default)]
    pub endpoints: Vec<ApiEndpointAccess>,
}

/// A stored policy, as the overview lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiAccessPolicyEntry {
    pub server_id: String,
    pub policy: ApiAccessPolicy,
}

/// `PUT /api/mcps/servers/{id}/access-policy`; `policy: null` removes it.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct SetApiAccessPolicyRequest {
    pub policy: Option<ApiAccessPolicy>,
}

/// A non-secret parameter the plugin instance needs (e.g. host, workspace id).
/// Stored in the same encrypted env blob as the API key, but the UI renders
/// these as plain inputs (no mask). Prompts may reference them symbolically;
/// the broker resolves values server-side when it builds full URLs.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiConfigKey {
    pub env_key: String,
    pub label: String,
    pub placeholder: String,
    pub description: String,
    /// The value is not a credential (a base URL, a workspace id): the call
    /// keeps it intact in the data it hands on instead of masking it as a
    /// secret. Honoured for registry servers only: an imported or custom
    /// definition cannot declare it, see `api_call_executor::is_public_config`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
}

// ─── Source / scope / config ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum McpSource {
    Registry,
    /// Surfaced from a project's `.mcp.json` (existing path).
    Detected,
    Manual,
    /// Adopted from a host CLI config file (`~/.claude.json`,
    /// `~/.gemini/settings.json`, etc.) via Phase-2 host-discovery import.
    HostImported,
}

/// How a config should be surfaced to the local CLIs (Claude Code, Gemini,
/// Codex, Copilot) when they run *outside* a Kronn-managed project.
///
/// Separated from `is_global` (which is Kronn-internal: "applied across all
/// Kronn projects") because the two concepts answer different questions:
/// `is_global` decides Kronn project visibility; `host_sync` decides
/// whether Kronn writes the entry into `~/.claude.json` & friends.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum HostSyncMode {
    /// Kronn-only. Never written to a host CLI config file.
    #[default]
    None,
    /// Written to host config files. Not auto-applied to Kronn projects.
    GlobalOnly,
    /// Written to host config files AND auto-applied to all projects
    /// (preserves the pre-0.5.2 Codex/Copilot "everything global" UX).
    MirrorAll,
}

/// A configured instance of an MCP server — with label, env secrets, etc.
/// Multiple projects can share the same config.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpConfig {
    pub id: String,
    pub server_id: String,
    pub label: String,
    pub env_keys: Vec<String>,
    pub env_encrypted: String,
    pub args_override: Option<Vec<String>>,
    pub is_global: bool,
    pub include_general: bool,
    /// A keyed digest of the env: never serialized, so no backup carries it
    /// (KT-2333). An import recomputes it.
    #[serde(skip)]
    #[ts(skip)]
    pub config_hash: String,
    pub project_ids: Vec<String>,
    /// Migration 036 — opt-in outbound sync to host CLI files.
    /// Defaults to `None` for safety; existing rows get `None` from the
    /// SQL migration's `DEFAULT 'None'` clause.
    #[serde(default = "default_host_sync")]
    pub host_sync: HostSyncMode,
}

fn default_host_sync() -> HostSyncMode {
    HostSyncMode::None
}

/// Preferred way for agents to invoke a configured plugin.
///
/// Availability is derived from the server definition; this value only stores
/// the operator's choice among those capabilities.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PluginInterface {
    Api,
    #[default]
    Mcp,
    Cli,
}

/// Canonical classification of a plugin's invocation surface — the badge
/// shown on its config card, computed once server-side (`registry::
/// effective_plugin_kind`) from `transport` + `api_spec` + the registry's
/// `cli` tag. Mirrors the bucketing order previously duplicated in the
/// frontend: a CLI wrapper is `Cli` even when it also exposes MCP/API,
/// because the CLI prerequisite is what the user needs to satisfy first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PluginKind {
    #[default]
    Mcp,
    Api,
    Hybrid,
    Cli,
}

/// Where a plugin's outbound API credential actually comes from, computed
/// once server-side (`registry::credential_source`) from `ApiAuthKind`.
/// Independent of the registry's `cli` tag: Microsoft 365 uses `CliToken`
/// (no stored env keys at all) but has no `cli` tag, so the old
/// tag-based frontend guess mislabelled it as "credentials used by the
/// API" (KT-821) — this field lets the badge say "no token stored"
/// whenever the auth kind is actually `CliToken`, Fastly included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CredentialSource {
    #[default]
    Stored,
    CliToken,
    None,
}

/// KT-2355 — a launch no human approved yet, as its approval shows it: the
/// command and arguments masked as any argument list is (KT-2343), and each
/// env key with what of its value the approval may show.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpLaunchReview {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<McpLaunchEnvEntry>,
    /// What an approval names: a launch changed since it was shown is refused.
    pub digest: String,
}

/// One env key of a launch to approve. `GET /api/mcps` is readable by agents:
/// only the value of a key that steers a loader or an interpreter is sent,
/// each segment masked as an argument is; any other value stays on the server.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpLaunchEnvEntry {
    pub key: String,
    /// The catalogue declares it: a credential, part of the launch only where
    /// the CLI files get it (its value is never sent).
    pub credential: bool,
    /// The value, masked, for a key that steers the launch; `None` otherwise.
    pub value: Option<String>,
    /// A segment of `value` is masked: what is approved holds more than is shown.
    pub masked: bool,
}

/// Display-safe version of McpConfig (secrets masked)
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpConfigDisplay {
    pub id: String,
    pub server_id: String,
    pub server_name: String,
    pub label: String,
    pub env_keys: Vec<String>,
    pub env_masked: Vec<McpEnvEntry>,
    pub args_override: Option<Vec<String>>,
    pub is_global: bool,
    pub include_general: bool,
    pub project_ids: Vec<String>,
    pub project_names: Vec<String>,
    /// True when env_keys exist but decryption fails (secrets need re-entry).
    #[serde(default)]
    pub secrets_broken: bool,
    /// See `McpConfig::host_sync`.
    #[serde(default = "default_host_sync")]
    pub host_sync: HostSyncMode,
    /// Favourite on the Plugins page (KT-1896), like `Discussion::pinned`.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub preferred_interface: PluginInterface,
    /// Display-safe warning when a persisted registry config no longer matches
    /// the built-in registry. Key *names* are exposed, never decrypted values.
    /// `None` means the config still matches, or belongs to a user-managed
    /// (manual/detected/imported) server for which no registry contract exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub registry_drift: Option<McpConfigRegistryDrift>,
    /// Interfaces this plugin's server actually exposes (`registry::
    /// available_plugin_interfaces`). Empty when the server row is missing
    /// (orphaned config). The frontend reads this instead of rebuilding the
    /// list from transport/api_spec/tags itself.
    #[serde(default)]
    pub interfaces: Vec<PluginInterface>,
    /// Canonical badge classification — see `PluginKind`.
    #[serde(default)]
    pub effective_kind: PluginKind,
    /// `preferred_interface` clamped to `interfaces`: falls back to the
    /// first available interface (or `Mcp`) when a registry change made the
    /// stored preference stale. What the agent will actually use.
    #[serde(default)]
    pub effective_preferred_interface: PluginInterface,
    /// See `CredentialSource`.
    #[serde(default)]
    pub credential_source: CredentialSource,
    /// Set to the pre-existing config's id when this response is the result
    /// of re-adding an identical plugin: creation merged project scope into
    /// that config instead of silently dropping the new request's label,
    /// scope and CLI-exposure choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub merged_into_existing: Option<String>,
    /// KT-829 — the last persisted probe result for each access this config
    /// exposes (`"api"` / `"mcp"` / `"cli"`), so the list can show health
    /// without re-running a probe on every page load. Empty when this
    /// config was never tested.
    #[serde(default)]
    pub last_probes: Vec<McpLastProbe>,
    /// KT-2355 — set while the config's launch waits for a human's approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub launch_review: Option<McpLaunchReview>,
    /// KT-2355 — the first env variable no launch may carry (an empty name, or
    /// one with `=` or a NUL byte, or a NUL in its value): nothing starts or
    /// approves this config until it is corrected. Set in place of a review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub env_invalid: Option<String>,
    /// KT-2355 — the env keys whose values are credentials its catalogue entry
    /// declares (names only), so the code dialog names a credential change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub credential_keys: Option<Vec<String>>,
    /// KT-1524 — set while the provider refuses this connection's credentials
    /// (401/403 auth error, failed token refresh); cleared by the next
    /// successful call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth_failure: Option<McpAuthFailure>,
    /// KT-1692 — true when Kronn can probe this connection's token (a declared
    /// or selected test endpoint). Without one the card shows the last good
    /// call instead of a check.
    #[serde(default)]
    pub token_probe: bool,
    /// KT-1692 — the last proactive check and the last time the token worked.
    /// `None` when the connection was never probed and never called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token_check: Option<McpTokenCheck>,
}

/// What a proactive token probe found (KT-1692).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpTokenCheckOutcome {
    /// The provider accepted the token.
    Ok,
    /// The provider refused the token: the connection is flagged (KT-1524).
    Refused,
    /// The probe could not tell (network, 5xx, missing scope, bad config): the
    /// token is neither cleared nor flagged.
    Inconclusive,
}

/// The proactive check of one connection (KT-1692).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpTokenCheck {
    /// RFC3339 time of the last probe; `None` when never probed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checked_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome: Option<McpTokenCheckOutcome>,
    /// What the probe said, redacted and truncated.
    pub detail: String,
    /// RFC3339 time of the last good probe or real call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_good_at: Option<String>,
}

/// `POST /api/mcps/configs/{id}/check-token` and `POST /api/mcps/check-tokens`
/// (KT-1692): one connection's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpTokenCheckResult {
    pub config_id: String,
    /// The stored check after this request.
    pub check: McpTokenCheck,
    /// True when the probe was skipped because the connection was probed a
    /// moment ago: `check` is then the previous answer.
    pub rate_limited: bool,
}

/// `POST /api/mcps/check-tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpTokenCheckAllResponse {
    pub results: Vec<McpTokenCheckResult>,
}

/// Why an API connection's credentials are refused (KT-1524).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpAuthFailureKind {
    /// HTTP 401: the token is revoked, expired or wrong.
    Refused,
    /// HTTP 403 whose answer names a credential problem (not a missing scope
    /// or a rate limit).
    Forbidden,
    /// The OAuth2 / token-exchange call that mints the bearer was refused.
    RefreshFailed,
}

/// The last authentication refusal recorded on one API connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpAuthFailure {
    pub kind: McpAuthFailureKind,
    /// HTTP status of the refusal; `None` for a failed token refresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub http_status: Option<u16>,
    /// The provider's own message, scrubbed of credentials and truncated.
    pub message: String,
    /// RFC3339 timestamp of the refused call.
    pub failed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpConfigRegistryDrift {
    /// True when the config still targets a registry-owned DB server whose id
    /// no longer exists in the current built-in registry.
    pub orphaned: bool,
    pub stored_env_keys: Vec<String>,
    pub expected_env_keys: Vec<String>,
    pub unexpected_env_keys: Vec<String>,
    pub missing_env_keys: Vec<String>,
    /// Explicit migration hint for a known registry rename. Kronn never
    /// applies it automatically because the auth contract may also differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replacement_server_id: Option<String>,
}

/// Result of a real plugin readiness probe. Checks are deliberately
/// display-safe: command stdout/stderr and credentials never cross the API.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpProbeResponse {
    pub server_id: String,
    pub ready: bool,
    pub checks: Vec<McpProbeCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpProbeCheck {
    pub id: String,
    pub label: String,
    pub ok: bool,
    /// Whether this capability is required for the plugin's primary supported
    /// path. Optional capabilities remain visible without making the whole
    /// plugin appear broken.
    pub required: bool,
    pub detail: String,
    /// KT-829 — stable machine-readable classification of `detail`, so the
    /// frontend can translate it instead of showing raw English.
    pub code: ProbeDiagnosticCode,
    /// With `CliMissing`: the program that could not be started, so the
    /// screen can name it and say how to install it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub missing_tool: Option<String>,
}

/// KT-829 — stable diagnostic bucket for a failed (or passing) probe check,
/// shared by the API-call probe, the MCP handshake probe and the CLI access
/// probe. Stable across releases so the frontend can translate it instead of
/// pattern-matching `detail` (free English text meant for logs, not i18n).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProbeDiagnosticCode {
    Ok,
    /// HTTP 401 — credentials rejected outright.
    Unauthorized,
    /// HTTP 403 — credentials accepted but scope/permission refused.
    Forbidden,
    /// HTTP 404 — the declared endpoint does not exist (server-side or a
    /// registry drift, not a credentials problem).
    NotFound,
    /// A header name/value built from the config could not be sent as-is
    /// (malformed auth value, non-ASCII header name, …).
    InvalidHeader,
    /// A local CLI produced output Kronn could not parse as the credential
    /// or version it expected (banner text mixed with the token, unexpected
    /// format, non-UTF-8 bytes, …).
    UnexpectedOutput,
    /// Connection/DNS/timeout failure — never reached the server.
    Network,
    /// The declared CLI binary is not present on this host.
    CliMissing,
    /// The CLI binary is present but below the version this plugin requires.
    CliVersionTooOld,
    /// The CLI binary is present and current, but not logged in.
    CliNotAuthenticated,
    /// The installed glab cannot start its legacy MCP server.
    GitlabMcpUnavailable,
    /// No usable glab session in the environment Kronn checked.
    GitlabCliAuth,
    /// The remote server needs an OAuth session held by the client.
    GitlabClientAuth,
    /// KT-2355 — the launch waits for a human's approval: nothing was started.
    LaunchUnapproved,
    /// KT-2355 — an env variable no launch may carry: nothing was started.
    EnvInvalid,
    /// Anything else — a 5xx, an unclassified failure, or no probe declared.
    #[default]
    Other,
}

/// One access's last recorded probe result for a config — KT-829. Persisted
/// so the config list can show health without re-running the probe on every
/// page load.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpLastProbe {
    /// Matches `McpProbeCheck.id` — `"api"`, `"mcp"` or `"cli"`.
    pub access: String,
    pub ok: bool,
    pub code: ProbeDiagnosticCode,
    pub summary: String,
    /// RFC3339 timestamp of the probe that produced this result.
    pub tested_at: String,
    /// Same as `McpProbeCheck::missing_tool`, read back from the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub missing_tool: Option<String>,
}

/// A catalogue plugin whose programs are not on this machine (`npx`, `uvx`…).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpMissingRuntime {
    pub server_id: String,
    pub tools: Vec<String>,
}

/// What a reader is shown in place of a stored secret: an env value, or a
/// launch argument that holds one (KT-2343). No real argument is written so.
pub const MASKED_VALUE: &str = "••••••";

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpEnvEntry {
    pub key: String,
    pub masked_value: String,
}

/// Registry entry — an MCP available for installation
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub transport: McpTransport,
    pub env_keys: Vec<String>,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_help: Option<String>,
    /// Who built this MCP server (e.g. "Anthropic", "Redis Labs", "Fastly").
    pub publisher: String,
    /// True when the MCP is built by the vendor of the service it connects to
    /// (e.g. Fastly MCP by Fastly = official, GitHub MCP by Anthropic = not official by vendor).
    pub official: bool,
    /// Alternative package names that map to this same MCP server.
    /// Used during scan to match detected .mcp.json entries that use a different
    /// runtime (e.g. npm package vs a vendor CLI) to the canonical registry entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(skip)]
    pub alt_packages: Vec<String>,
    /// Pre-filled MCP context content (best practices, token-saving tips).
    /// NOTE: no longer auto-materialised to disk (the per-MCP doc auto-gen was
    /// removed — agents get capabilities via the injected `api_spec` block).
    /// Currently unused; kept as reference data / potential manual-edit seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub default_context: Option<String>,
    /// API capability declaration when the plugin exposes a REST API
    /// (pure-API like Chartbeat, or hybrid like Jira which has both an MCP
    /// and a REST API). Mirrored onto the corresponding `McpServer.api_spec`
    /// at seed time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_spec: Option<ApiSpec>,
}

// ─── MCP context files ────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpContextEntry {
    pub slug: String,
    pub label: String,
    pub content: String,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct UpdateMcpContextRequest {
    pub content: String,
}

// ─── MCP API requests ────────────────────────────────────────────────────

#[derive(Deserialize, TS)]
#[ts(export)]
pub struct CreateMcpConfigRequest {
    pub server_id: String,
    pub label: String,
    #[ts(type = "Record<string, string>")]
    pub env: std::collections::HashMap<String, String>,
    pub args_override: Option<Vec<String>>,
    pub is_global: bool,
    pub project_ids: Vec<String>,
    /// Also active in discussions without a project. Omitted => `false`: a new
    /// config is never wider than the scope its creator ticked.
    #[serde(default)]
    pub include_general: bool,
    /// Explicit creation-time host scope. Omitted by older clients => the
    /// safe existing default (`None`, Kronn-only).
    #[serde(default)]
    pub host_sync: HostSyncMode,
    /// Custom API plugin payload. Only honoured when `server_id == "api-custom"`.
    /// The backend materializes a new `McpServer` (API-only, `source = Manual`)
    /// from these fields, then proceeds with the normal config-creation path.
    /// Auth type is always `None` for custom plugins; the agent reads the
    /// description + docs_url + fields and figures out auth itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_spec: Option<CustomApiPayload>,
}

crate::debug_without_secrets!(CreateMcpConfigRequest { server_id, label, args_override, is_global, project_ids, include_general, host_sync, custom_spec; masked: env });

/// Free-form spec for a user-defined API plugin (the "Custom API" flow).
/// Captured from the frontend form; the backend turns it into an
/// `ApiSpec` + `McpServer` pair on submit.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CustomApiPayload {
    pub name: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    /// 0.8.6 — auth scheme. `ApiAuthKind: Default = None`, so the field
    /// is back-compat for any payload that omits it (pre-0.8.6 Custom
    /// plugins keep working unchanged). When set, the materialized
    /// `ApiSpec.auth` carries it instead of hardcoding `None` — which
    /// is what made Custom plugins muets côté auth pre-fix (caught
    /// 2026-05-19 on Didomi audit).
    #[serde(default)]
    pub auth: ApiAuthKind,
    /// List of `{label, value}` pairs. The backend slugifies each label
    /// into an `env_key` (UPPER_SNAKE_CASE) and stores the value in the
    /// encrypted env blob alongside the rest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<CustomApiField>,
    /// 0.8.6 — endpoints the user (often via the `CustomApiAiHelper`
    /// fetching the docs) wants declared on this plugin. Without these,
    /// the executor's allowlist refuses any agent-driven ApiCall — so
    /// declaring them at create time is what flips `mcp_list`'s hint
    /// from `NEEDS_RESEARCH` to `READY`. Blank-path entries are
    /// silently dropped at materialize time. Each entry: `{path,
    /// method, description}` (matches the existing `ApiEndpoint`
    /// shape).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<ApiEndpoint>,
    /// Headers sent on every call (see `ApiSpec::default_headers`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_headers: Vec<ApiDefaultHeader>,
    /// Endpoint the "Test" button calls (see `ApiSpec::test_endpoint`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub test_endpoint: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CustomApiField {
    pub label: String,
    pub value: String,
}

crate::debug_without_secrets!(CustomApiField { label; masked: value });

#[derive(Deserialize, TS)]
#[ts(export)]
pub struct UpdateMcpConfigRequest {
    pub label: Option<String>,
    #[ts(type = "Record<string, string> | null")]
    pub env: Option<std::collections::HashMap<String, String>>,
    pub args_override: Option<Vec<String>>,
    pub is_global: Option<bool>,
    pub include_general: Option<bool>,
    pub host_sync: Option<HostSyncMode>,
    pub preferred_interface: Option<PluginInterface>,
    /// Pin/unpin as favourite; omit to leave untouched. Alone in a request, it
    /// changes nothing else (no host sync, no secret needed).
    #[serde(default)]
    pub pinned: Option<bool>,
    /// The project links, replaced as a whole; omit to leave them. Judged with
    /// the scope above, so one save asks for one code (KT-2342).
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
}

crate::debug_without_secrets!(UpdateMcpConfigRequest { label, args_override, is_global, include_general, host_sync, preferred_interface, pinned, project_ids; masked: env });

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct LinkMcpConfigRequest {
    pub project_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpOverview {
    pub servers: Vec<McpServer>,
    pub configs: Vec<McpConfigDisplay>,
    /// Set of "slug:projectId" pairs where the context file has been customized (not default template).
    #[serde(default)]
    pub customized_contexts: Vec<String>,
    /// Known incompatibilities between MCP servers and agents.
    #[serde(default)]
    pub incompatibilities: Vec<McpIncompatibility>,
    /// Configs that declare `env_keys` but have empty/missing values for
    /// at least one of them — those would fail handshake at agent boot
    /// (Connection closed, OAuth invalid_client, etc.) AND poison the
    /// per-agent startup latency. Kronn skips them at sync time and the
    /// UI surfaces them as warnings so the operator can complete the
    /// config or remove the entry.
    #[serde(default)]
    pub incomplete_configs: Vec<McpIncompleteConfig>,
    /// Plugins under an agent access policy (KT-1026).
    #[serde(default)]
    pub access_policies: Vec<ApiAccessPolicyEntry>,
    /// KT-2257 — the L0 security status of each MCP connection: its launch
    /// configuration and the `tools/list` answer Kronn pinned. Read-only.
    #[serde(default)]
    pub security: Vec<super::McpSecurityStatus>,
    /// Docker cannot add kronn-internal to project files shared with host CLIs.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub internal_bridge_missing: bool,
    /// KT-2333 — names two plugins share in one file, left out of it.
    #[serde(default)]
    #[ts(as = "Option<Vec<McpNameClash>>", optional)]
    pub name_clashes: Vec<McpNameClash>,
    /// KT-2343 — the plugins whose description this reader is not shown (sent
    /// empty): a stored config could not be decrypted, so the values the
    /// description may repeat could not be masked.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub withheld_descriptions: Vec<String>,
}

/// KT-2333 — a name two plugins share in a file: neither is written there,
/// every other plugin is. Renaming or unlinking one ends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpNameClash {
    pub label: String,
    /// The configs named so.
    pub config_ids: Vec<String>,
    /// The projects whose files leave it out.
    pub project_names: Vec<String>,
    /// Left out of the files of discussions without a project.
    pub general: bool,
    /// Left out of a local CLI's own config.
    pub local_clis: bool,
}

/// A known incompatibility between an MCP server and a specific agent.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpIncompatibility {
    /// The MCP server ID (e.g. "mcp-gitlab", "detected:data-gouv-fr")
    pub server_id: String,
    /// The agent that is incompatible
    pub agent: super::AgentType,
    /// Human-readable explanation
    pub reason: String,
}

/// An MCP config whose declared env keys aren't all populated. The
/// scanner skips writing this entry into project-level config files
/// (`.mcp.json`, `.kiro/settings/mcp.json`, `.gemini/settings.json`,
/// `~/.codex/config.toml`) so the agent doesn't choke on a broken
/// MCP at startup. The UI surfaces this so the operator knows which
/// plugin to fix.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpIncompleteConfig {
    /// MCP config DB id.
    pub config_id: String,
    /// User-facing label of the config (e.g. "Adobe Analytics", "GitLab Acme").
    pub label: String,
    /// Server name behind this config (helps the user remember which plugin).
    pub server_name: String,
    /// The declared env_keys whose decrypted value is missing or empty.
    /// Empty when the issue is decryption failure (the cipher itself is
    /// gone, e.g. after a key rotation) — the UI shows a generic
    /// "secrets unreadable" hint in that case.
    pub missing_keys: Vec<String>,
    /// Free-form reason — `missing_keys` for a key-by-key gap, or a
    /// short error message for decryption failures.
    pub reason: String,
}

/// KT-829 — typed outcome of a `POST /api/mcps/refresh` rescan, so the
/// caller can see (and, with `dry_run`, preview) exactly what changed
/// instead of only getting back the post-scan `McpOverview`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpRescanReport {
    /// Echoes the request. `true` means every count below reflects what
    /// WOULD have happened — the transaction was rolled back and nothing
    /// was written to disk or to the database.
    pub dry_run: bool,
    /// Brand-new `McpConfig` rows created from a `.mcp.json` entry that
    /// matched no existing config.
    pub configs_created: usize,
    /// Existing configs found by hash and linked to a newly-scanned project
    /// instead of being duplicated.
    pub configs_merged: usize,
    /// Duplicate config rows removed by deduplication.
    pub configs_deleted: usize,
    /// Labels shared by configs whose credentials differ: kept apart, not merged.
    pub label_clashes: Vec<String>,
    /// Projects that gained a configuration in this scan (created or merged),
    /// so a preview can name the blast radius a dry run cannot measure in files.
    pub projects_affected: usize,
    /// Projects whose `.mcp.json` (or equivalent host file) was actually
    /// rewritten. `None` for a `dry_run` — it never touches the filesystem,
    /// so this count cannot be established without side effects.
    #[ts(optional)]
    pub projects_rewritten: Option<usize>,
    /// `.mcp.json` entries skipped for an env no launch may carry
    /// (`project/name`): nothing was stored for them (KT-2355).
    #[serde(default)]
    pub env_invalid: Vec<String>,
    pub overview: McpOverview,
}

/// KT-829 — one config's probe outcome inside a `POST /api/mcps/test-all` run.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpConfigProbeResult {
    pub config_id: String,
    pub probe: McpProbeResponse,
}

/// KT-829 — `POST /api/mcps/test-all` response: every visible config probed
/// with a bounded concurrency, one result each.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpTestAllResponse {
    pub results: Vec<McpConfigProbeResult>,
}
