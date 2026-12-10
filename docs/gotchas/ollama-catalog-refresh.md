# Ollama catalogue refresh boundaries

`GET /api/model-catalogs` is a durable snapshot read. It includes the
`agent:ollama` target but must not contact Ollama. An explicit catalogue
refresh or `GET /api/ollama/models` performs catalogue discovery; the separate
health probe does not reconcile the catalogue.
[src: file: backend/src/api/model_catalog.rs:103-167#list]
[src: file: backend/src/api/model_catalog.rs:169-208#refresh]
[src: file: backend/src/api/ollama.rs:24-102#health]
[src: file: backend/src/api/ollama.rs:26-115#models]

Both active paths use the same bounded `/api/tags` decoder. A syntactically
valid empty `models` array is authoritative; transport failures, non-success
HTTP status, oversized bodies, invalid JSON/schema, and invalid model IDs are
recorded as refresh failures and do not reconcile a partial or empty result.
The request has a five-second deadline, including streamed body reads, and a
one-MiB response limit checked both before and during streaming. Exact duplicate
IDs collapse to one entry. Diagnostics never echo the upstream response body.
[src: file: backend/src/core/model_catalog/ollama_discovery.rs:13-131]

Successful discovery reconciles rows and its refresh log in one transaction;
the runtime tier cache is refreshed only after commit. Failure provenance and
the diagnostic log are also transactional. A failed database write must not
leave half a catalogue or mark prior live rows cached without its diagnostic.
Successful empty discovery marks missing models unavailable without deleting
their identity or operator settings. Reappearance restores the same identity.
Manual display names become aliases on promotion; existing aliases, tier,
cost and privacy overlays are preserved.
[src: file: backend/src/core/model_catalog/mod.rs:753-804#refresh_ollama_catalog_at]
[src: file: backend/src/db/model_catalog.rs:569-743#reconcile_live]
[src: file: backend/src/db/model_catalog.rs:751-780#record_refresh_failure]

A seeded tier model that a successful Ollama listing does not show is refuted
too, keeping its `migrated` provenance. Ollama lists what is installed, so a
fresh install's `qwen3:8b` that was never pulled makes the tier ask for a
replacement rather than launch. Other runtimes keep their seeds available,
since a listing there is no proof of absence (KT-2318).
[src: file: backend/src/db/model_catalog.rs:694-704#refuted]
A launch that still names a model Ollama lacks is refused as not pulled,
with `ollama pull <model>` and the installed models. Before KT-2318, a failed
`/api/show` left the portable window, and the run was refused as a prompt too long.
[src: file: backend/src/agents/runner.rs:7938-7958#ollama_missing_model_error]

An Ollama Kronn does not run itself (on another machine, in a container, or an
app whose CLI is not on Kronn's PATH) has no binary to detect. Detection then
asks the endpoint the runner uses (`/api/version`): one that answers is
runnable, so its rooms keep their composer. Before KT-2336 such an Ollama was
shown as disabled or uninstalled, with the composer locked, although it served.
Only an answer naming a version counts. The setup wizard reads such an agent as
« server reachable », with nothing to install. A test reaches an Ollama only at
an endpoint it set in `OLLAMA_HOST`, never the machine's own (KT-1189).
[src: file: backend/src/agents/mod.rs:1190-1222#probe_ollama_server]
[src: file: backend/src/core/ollama_endpoint.rs:12-26#ollama_base_url]

The installed-inventory endpoint intentionally retains its compatibility
response of an empty list after discovery failure. That response is not a
successful empty catalogue: the durable refresh log records the normalized
failure while prior identities and availability remain intact (formerly live
rows become cached). If saving that failure fails, the endpoint returns an API
error instead of falsely reporting an empty inventory. Settings displays the
failure even when the last successful refresh is still inside its freshness
window.
[src: file: backend/src/api/ollama.rs:26-115#models]
[src: file: frontend/src/components/settings/__tests__/OllamaCard.catalog.test.tsx:160-169]

## Regression boundary

`backend/tests/ollama_model_catalog.rs` exercises the real router and SQLite
against local HTTP fixtures: snapshot without network, deduplicated inventory,
namespace isolation, overlays and database reopen, disappearance/reappearance,
invalid schemas/IDs, header and body timeouts, bounded bodies, normalized
diagnostics and transaction rollback on injected SQLite failures. It does not
run inference, pull a model, or modify the operator's database.
[src: file: backend/tests/ollama_model_catalog.rs:94-590]
