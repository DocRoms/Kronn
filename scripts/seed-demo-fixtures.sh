#!/usr/bin/env bash
# scripts/seed-demo-fixtures.sh
#
# Spawn a sandboxed Kronn instance with curated demo data (projects,
# Quick Prompts, showcase workflow) for README screenshots, marketing GIFs,
# or onboarding tutorials. Reproducible, no real user data ever touched.
#
# # Why this script exists
#
# Screenshots in the README/website should NOT show the maintainer's
# real project names, real Jira tickets, or real MCP secrets. This
# script materializes a parallel "demo universe" :
#   - `acme-blog`, `demo-monorepo`, `sample-rust-cli` projects with
#     public-safe source, manifests and agent documentation
#   - 4 Quick Prompts with marketing-friendly names + descriptions
#   - 1 showcase workflow with deterministic, AI-decision + agent steps (with shadows)
#   - Setup wizard already completed
# in a tmpdir + a non-default port, so it CO-EXISTS with the
# maintainer's prod Kronn on the standard port.
#
# # How to use
#
#   1. Make sure your real Kronn is on :3140 (default), this sandbox
#      uses :3145. Or stop your real Kronn; both will work.
#   2. Run this script. It prints a frontend command to launch.
#   3. Take screenshots. Trash the tmpdir when done (script tells you how).
#   4. Optional, REAL run (about 40-60k tokens, uses the logged-in Claude Code,
#      Codex and OpenCode CLIs and a local Ollama model): trigger the seeded
#      "mini-jeu HTML" workflow with
#        (keep the SSE stream open) POST $API/workflows/<id>/trigger  {"variables":{"jeu":"Un casse-briques avec des bonus qui tombent des briques cassées"}}
#      then, on the run, use "Faire un Artifact" on each of the 4 executions
#      and "Ouvrir en mosaïque" on the run's artifact folder.
#
# # Requirements
#
#   - Kronn backend built (`cargo build --release --bin kronn` OR debug)
#   - `curl` + `git` on PATH (no `jq`, no Python; pure Bash + curl)
#
# # Env vars (all optional, sensible defaults)
#
#   KRONN_SANDBOX_PORT=3145          Where the sandbox backend listens
#   KRONN_SANDBOX_DATA=/tmp/kronn-demo-XXXXXX   Data dir (mktemp by default)
#   KRONN_SANDBOX_REPOS=/tmp/kronn-demo-repos-XXXXXX  Demo repo dir
#   KRONN_BINARY=./target/release/kronn          Path to the backend binary
#
# # Exit codes
#
#   0  success: sandbox running, instructions printed
#   1  setup failure (curl missing, backend not built, port in use, …)

set -euo pipefail

# ── Defaults ───────────────────────────────────────────────────────────
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PORT="${KRONN_SANDBOX_PORT:-3145}"
DATA_DIR="${KRONN_SANDBOX_DATA:-$(mktemp -d -t kronn-demo-data.XXXXXX)}"
REPOS_DIR="${KRONN_SANDBOX_REPOS:-$(mktemp -d -t kronn-demo-repos.XXXXXX)}"
HOST_HOME_DIR="${DATA_DIR}/host-home"
# 0.8.3 — the shared `.cargo/config.toml` at repo root sets
# `target-dir = "target"`, so the binary now lives at `target/release/kronn`
# (NOT `backend/target/...`). Keep a fallback to the old path for
# devs running on an older branch + a final fallback to the debug build.
if [ -n "${KRONN_BINARY:-}" ]; then
  BINARY="$KRONN_BINARY"
elif [ -x "./target/release/kronn" ]; then
  BINARY="./target/release/kronn"
elif [ -x "./backend/target/release/kronn" ]; then
  BINARY="./backend/target/release/kronn"
elif [ -x "./target/debug/kronn" ]; then
  BINARY="./target/debug/kronn"
else
  BINARY="./backend/target/debug/kronn"
fi
API="http://localhost:${PORT}/api"

# ── Pre-flight ─────────────────────────────────────────────────────────
command -v curl >/dev/null || { echo "✗ curl is required"; exit 1; }
command -v git  >/dev/null || { echo "✗ git is required"; exit 1; }
[ -r "${SCRIPT_DIR}/seed-demo-repo-content.sh" ] || {
  echo "✗ Missing demo repository content helper"; exit 1;
}
# shellcheck source=seed-demo-repo-content.sh
. "${SCRIPT_DIR}/seed-demo-repo-content.sh"
# Zero external JSON tooling Bash + curl only. Demo data is small,
# hand-typed JSON literals are easier to audit than jq pipelines.
if [ ! -x "$BINARY" ]; then
  echo "✗ Kronn binary not found. Run:  cargo build --release --bin kronn  (in backend/)"
  echo "  Or set KRONN_BINARY=/path/to/kronn"
  exit 1
fi
if curl -fsS "$API/setup/status" >/dev/null 2>&1; then
  echo "✗ Port $PORT already serving HTTP. Refusing to clobber."
  echo "  Pick another with KRONN_SANDBOX_PORT=3146 ./scripts/seed-demo-fixtures.sh"
  exit 1
fi

echo "▸ Sandbox config:"
echo "    PORT      = $PORT"
echo "    DATA_DIR  = $DATA_DIR"
echo "    REPOS_DIR = $REPOS_DIR"
echo "    HOST_HOME = $HOST_HOME_DIR"
echo "    BINARY    = $BINARY"
echo

# MCP host sync is part of normal Kronn startup. Point it at an empty home
# inside the sandbox so screenshot generation can never read or rewrite the
# maintainer's real Claude/Codex/Gemini/Copilot configuration.
mkdir -p "$HOST_HOME_DIR"

# ── Pre-seed config.toml so the backend boots on $PORT ──────────────
# The backend reads port from `config.toml[server].port` only -
# there is no `KRONN_PORT` env var override. Several fields (notably
# `[scan].ignore`) are required at deserialization time, so we mirror
# what `default_config()` produces in core/config.rs with just the
# port + scan paths overridden for the sandbox.
echo "▸ Pre-seeding config.toml with port ${PORT}…"
cat > "$DATA_DIR/config.toml" <<EOF
[server]
host = "127.0.0.1"
port = $PORT
auth_enabled = false
auth_strict_localhost = false
max_concurrent_agents = 5
agent_stall_timeout_min = 5
global_context_mode = "always"
debug_mode = false

[tokens]
keys = []
disabled_overrides = []

[scan]
paths = ["$REPOS_DIR"]
ignore = ["node_modules", ".git", "target", "vendor", "dist", "build", ".cache"]
scan_depth = 4

# agents.claude_code and agents.codex are required at the
# AgentsConfig level (no #[serde(default)] on them). Empty subsections
# satisfy the schema since AgentConfig derives Default.
[agents.claude_code]
[agents.codex]
EOF

# ── Spawn backend in background ───────────────────────────────────────
echo "▸ Starting backend…"
# 8 192 is the portable fallback, not what a local model can hold. A demo
# workflow that hands an agent a few headlines trips the admission gate at
# that size — correctly, which is the point: the gate refuses rather than let
# Ollama truncate the brief. Give the sandbox the window its models really
# have, so the refusal only fires on a genuinely oversized prompt.
KRONN_DATA_DIR="$DATA_DIR" \
KRONN_HOST_HOME="$HOST_HOME_DIR" \
KRONN_OLLAMA_NUM_CTX_CAP="${KRONN_OLLAMA_NUM_CTX_CAP:-24576}" \
  "$BINARY" > /tmp/kronn-demo-backend.log 2>&1 &
BACKEND_PID=$!
echo "$BACKEND_PID" > /tmp/kronn-demo-backend.pid

# Wait for /api/setup/status to respond (max 30s).
for i in $(seq 1 30); do
  if curl -fsS "$API/setup/status" >/dev/null 2>&1; then
    echo "  backend ready after ${i}s (pid $BACKEND_PID)"
    break
  fi
  sleep 1
done
if ! curl -fsS "$API/setup/status" >/dev/null 2>&1; then
  echo "✗ Backend did not start. Tail of /tmp/kronn-demo-backend.log:"
  tail -30 /tmp/kronn-demo-backend.log
  kill "$BACKEND_PID" 2>/dev/null || true
  exit 1
fi

# ── Finalize setup ────────────────────────────────────────────────────
# The pre-seeded config.toml already has `scan.paths` set, which makes
# `setup_status` return Complete on the fast path. We still call
# /setup/complete explicitly to force a full config save with all
# default fields materialised keeps the runtime in a predictable
# state for the screenshot session.
echo
echo "▸ Finalizing setup…"
curl -fsS -X POST "$API/setup/complete" >/dev/null

# ── Create 3 demo projects ─────────────────────────────────────────────
echo "▸ Creating 3 demo project repos under ${REPOS_DIR}…"
DEMO_PROJECTS=(
  "acme-blog"
  "demo-monorepo"
  "sample-rust-cli"
)
for name in "${DEMO_PROJECTS[@]}"; do
  path="$REPOS_DIR/$name"
  mkdir -p "$path"
  seed_demo_repo_content "$path" "$name"
  ( cd "$path" && git init -q . && \
    git config user.email "demo@kronn.local" && \
    git config user.name "Kronn Demo" && \
    git add . && git commit -q -m "init" )
  # Inline JSON `path` is a /tmp/* absolute path we control, no
  # special characters to escape; same for `name` (kebab-case slug).
  curl -fsS -X POST -H "Content-Type: application/json" \
    -d "{\"path\":\"$path\",\"name\":\"$name\"}" \
    "$API/projects/add-folder" >/dev/null
  echo "  ✓ $name"
done

# ── Seed 4 Quick Prompts ───────────────────────────────────────────────
# Names + descriptions chosen for marketing-friendly screenshots -
# nothing references real customer/issue tracker data. Keep them
# generic and obviously demonstrative.
echo
echo "▸ Seeding 4 demo Quick Prompts…"

# Each QP is a single-line JSON literal POSTed individually no jq
# pipeline needed. POST_QP "<display name>" '<json>' for clarity.
post_qp() {
  local label="$1"; local body="$2"
  curl -fsS -X POST -H "Content-Type: application/json" -d "$body" \
    "$API/quick-prompts" >/dev/null && echo "  ✓ $label"
}

post_qp "Analyse Jira ticket" '{
  "name":"Analyse Jira ticket",
  "icon":"🎯",
  "prompt_template":"Analyse Jira ticket {{ticket}}. Identify the user story, list any technical risks, propose an implementation plan in 3-5 steps.",
  "variables":[{"name":"ticket","label":"Ticket key","placeholder":"PROJ-123","required":true}],
  "agent":"ClaudeCode","tier":"default","skill_ids":[],
  "description":"One-shot ticket triage drop a Jira key, get a structured plan back."
}'

post_qp "Generate changelog" '{
  "name":"Generate changelog",
  "icon":"📝",
  "prompt_template":"Generate a CHANGELOG.md entry for the commits between {{from_tag}} and HEAD. Group by Added/Changed/Fixed/Removed.",
  "variables":[{"name":"from_tag","label":"Previous tag","placeholder":"v1.2.0","required":true}],
  "agent":"ClaudeCode","tier":"default","skill_ids":[],
  "description":"Auto-format CHANGELOG sections from git history."
}'

post_qp "Audit module security" '{
  "name":"Audit module security",
  "icon":"🛡️",
  "prompt_template":"Audit module {{module}} for security risks: SQL injection, XSS, SSRF, secrets in code, weak crypto. Return findings as a numbered list with severity.",
  "variables":[{"name":"module","label":"Module path","placeholder":"src/api/auth","required":true}],
  "agent":"Codex","tier":"reasoning","skill_ids":[],
  "description":"Security pass over a single module. Pair with Compare-agents for second opinion."
}'

post_qp "Refactor for testability" '{
  "name":"Refactor for testability",
  "icon":"🔧",
  "prompt_template":"Refactor {{function}} to be unit-testable: extract pure functions, remove I/O from the core logic, document the contract.",
  "variables":[{"name":"function","label":"Function name","placeholder":"processOrder","required":true}],
  "agent":"ClaudeCode","tier":"default","skill_ids":[],
  "description":"Split a tangled function into testable bits."
}'

# ── Seed 1 showcase workflow (the "vedette" Automation capture) ─────────
# A neutral, project-less multi-step pipeline that exercises every badge
# the Automation detail view can render: Exec (deterministic), ApiCall
# (blue API), Agent (the one-click model-tier picker), Gate (human-in-
# the-loop) and Notify (webhook). `on_result` Gotos draw the coloured
# branch map — including one backward loop (rendered dashed). No step is
# ever RUN here, so ApiCall slugs/paths only need to be well-formed for
# the create-time validators — no real credential or MCP config needed.
echo
echo "▸ Seeding 2 review skills (the showcase review step loads one, a shadow swaps it)…"
for SK in \
  '{"name":"review-standard","description":"Balanced pull request review: correctness first, then risks, nits last.","icon":"🔍","category":"Domain","content":"Review like a pragmatic maintainer. Flag correctness bugs and risky changes first, then nits. Be concise."}' \
  '{"name":"review-strict","description":"Strict pull request review: every public change needs a test and a migration note.","icon":"🛡️","category":"Domain","content":"Review like a release gatekeeper. Block any public change without a test, a migration note and a rollback path."}'; do
  curl -fsS -X POST -H "Content-Type: application/json" -d "$SK" "$API/skills" >/dev/null \
    && echo "  ✓ skill seeded" || echo "  ✗ skill seed FAILED"
done

echo
echo "▸ Seeding 1 showcase workflow…"
WF_BODY='{
  "name":"Auto-review a pull request",
  "trigger":{"type":"Manual"},
  "concurrency_limit":1,
  "exec_allowlist":["bash"],
  "steps":[
    {"name":"preflight","step_type":{"type":"Exec"},
     "description":"0/10 — Network guard: retry until GitHub is reachable. Deterministic, zero tokens.",
     "exec_command":"bash","exec_args":["-c","curl -sf -m 10 -o /dev/null https://api.github.com/zen && echo READY"],
     "exec_timeout_secs":60},
    {"name":"fetch_pr","step_type":{"type":"ApiCall"},
     "description":"1/10 — GitHub API: load the pull request metadata (title, base, author).",
     "api_plugin_slug":"mcp-github","api_endpoint_path":"/repos/{{owner}}/{{repo}}/pulls/{{pr}}","api_method":"GET"},
    {"name":"fetch_diff","step_type":{"type":"ApiCall"},
     "description":"2/10 — GitHub API: fetch the changed files + patch to review.",
     "api_plugin_slug":"mcp-github","api_endpoint_path":"/repos/{{owner}}/{{repo}}/pulls/{{pr}}/files","api_method":"GET",
     "api_query":{"per_page":"100"}},
    {"name":"size_guard","step_type":{"type":"Exec"},
     "description":"3/10 — Deterministic gate: skip oversized PRs (> 800 lines) so no agent tokens are spent on noise.",
     "exec_command":"bash","exec_args":["-c","lines=$(wc -l 2>/dev/null || echo 0); if [ \"$lines\" -gt 800 ]; then echo TOO_BIG; else echo OK; fi"],
     "exec_timeout_secs":60,
     "on_result":[{"contains":"TOO_BIG","action":{"type":"Goto","step_name":"notify_skipped"}}]},
    {"name":"triage","step_type":{"type":"Decide"},"agent":"ClaudeCode",
     "description":"4/10 — AI decision: a small local model decides whether the PR needs an agent review at all. Docs-only PRs skip it.",
     "decide":{"state":"Size guard result: {{steps.size_guard.data.stdout}}\nChanged files: {{steps.fetch_diff.data.stdout}}",
       "questions":[{"id":"needs_review","kind":"noul",
         "instructions":"Does this pull request need an agent review? Answer yes if it changes code (not only docs or lock files).",
         "options":{"true":"The PR changes code and deserves a review","false":"Docs, lock files or formatting only"}}],
       "min_confidence":0.7,"model":"clef-flash:9b"},
     "on_result":[{"contains":"needs_review_no","action":{"type":"Goto","step_name":"apply_labels"}}]},
    {"name":"review","step_type":{"type":"Agent"},
     "description":"5/10 — The only agent step: reads the diff and writes a structured review. Three shadows re-run it beside the main run (other skill, local model, other agent) to compare.",
     "agent":"ClaudeCode","agent_settings":{"tier":"reasoning"},
     "skill_ids":["custom-review-standard"],
     "prompt_template":"Review the pull request diff. List blockers, risks and nits as a numbered list with severity. End with APPROVE or NEEDS_HUMAN.",
     "shadows":[
       {"id":"strict-skill","label":"Strict skill","enabled":true,
        "agent":{"agent":"ClaudeCode"},
        "skills":{"custom-review-standard":"custom-review-strict"}},
       {"id":"local-qwen","label":"Local · Qwen 3.8","enabled":true,
        "agent":{"agent":"Ollama","model":"qwen3.8:27b-mlx"}},
       {"id":"codex","label":"Codex · GPT-6.1","enabled":true,
        "agent":{"agent":"Codex","model":"gpt-6.1-sol"}}],
     "on_result":[{"contains":"NEEDS_HUMAN","action":{"type":"Goto","step_name":"human_gate"}}]},
    {"name":"human_gate","step_type":{"type":"Gate"},
     "description":"6/10 — Human-in-the-loop: an operator approves before anything is posted. Zero tokens.",
     "gate_message":"Approve posting this review on the pull request?"},
    {"name":"post_review","step_type":{"type":"ApiCall"},
     "description":"7/10 — GitHub API: publish the review as inline comments on the PR.",
     "api_plugin_slug":"mcp-github","api_endpoint_path":"/repos/{{owner}}/{{repo}}/pulls/{{pr}}/reviews","api_method":"POST",
     "on_result":[{"contains":"RATE_LIMITED","action":{"type":"Goto","step_name":"fetch_pr","max_iterations":3}}]},
    {"name":"apply_labels","step_type":{"type":"ApiCall"},
     "description":"8/10 — GitHub API: label the PR (reviewed / needs-changes) deterministically.",
     "api_plugin_slug":"mcp-github","api_endpoint_path":"/repos/{{owner}}/{{repo}}/issues/{{pr}}/labels","api_method":"POST"},
    {"name":"notify_done","step_type":{"type":"Notify"},
     "description":"9/10 — Webhook: ping the team channel that the review shipped. Zero tokens.",
     "notify_config":{"url":"https://hooks.example.com/kronn/review-done","method":"POST","body_template":"{\"pr\":\"{{pr}}\",\"status\":\"reviewed\"}"}},
    {"name":"notify_skipped","step_type":{"type":"Notify"},
     "description":"10/10 — Webhook: report the PR was skipped (too large) so nothing is silently dropped.",
     "notify_config":{"url":"https://hooks.example.com/kronn/review-skipped","method":"POST","body_template":"{\"pr\":\"{{pr}}\",\"status\":\"skipped\"}"}}
  ]
}'
WF_RESP=$(curl -fsS -X POST -H "Content-Type: application/json" -d "$WF_BODY" "$API/workflows" 2>&1 || true)
case "$WF_RESP" in
  *'"success":true'*) echo "  ✓ Auto-review a pull request (11 steps, 1 agent, 1 AI decision, 3 shadows)";;
  *)                  echo "  ✗ workflow seed FAILED: $WF_RESP";;
esac

# ── Seed the "four agents write the same game" workflow ────────────────
# One Agent step plus three shadows: the principal (Claude Code) and the
# shadows (a local Ollama model, Codex, OpenCode) each write the same mini
# game. Seeding only creates it: the RUN is a manual step, see the header.
echo
echo "▸ Seeding the model-comparison workflow (4 agents, 1 game)…"
GAME_SKILL='{"name":"mini-game-html","description":"Write one complete playable HTML game in a single html block: no file written, no tool used.","icon":"🎮","category":"Domain","content":"Answer with ONE complete HTML document in a single ```html block. Do not write any file and do not use any tool. All texts shown to the player are in French. The game must be playable with the keyboard and by touch."}'
curl -fsS -X POST -H "Content-Type: application/json" -d "$GAME_SKILL" "$API/skills" >/dev/null \
  && echo "  ✓ skill mini-game-html" || echo "  ✗ skill mini-game-html FAILED"
# The agents run in a project checkout outside the data dir: a full-access agent
# refuses a cwd that contains it, and Codex wants a git repository.
ACME_ID=$(curl -fsS "$API/projects" | tr '{' '\n' | grep '"name":"acme-blog"' | grep -o '"id":"[^"]*"' | head -1 | cut -d'"' -f4)
GAME_WF='{
  "project_id":"'"$ACME_ID"'",
  "name":"Test d'"'"'agent — mini-jeu HTML (comparaison de modèles par shadows)",
  "trigger":{"type":"Manual"},
  "concurrency_limit":1,
  "variables":[{"name":"jeu","label":"Jeu","placeholder":"Un casse-briques avec des bonus","required":true}],
  "steps":[
    {"name":"jeu","step_type":{"type":"Agent"},
     "description":"Le même jeu écrit par quatre agents : le principal et trois shadows, comparés côte à côte.",
     "agent":"ClaudeCode",
     "agent_settings":{"tier":"default","tools":{"cli":[],"kronn_internal":[]}},
     "stall_timeout_secs":900,
     "skill_ids":["custom-mini-game-html"],
     "prompt_template":"Crée ce jeu vidéo : {{jeu}}\n\nLes textes affichés au joueur sont en français.\n\nSuis le skill « mini-game-html » : un seul document HTML complet, dans un seul bloc ```html, sans écrire de fichier et sans utiliser d'"'"'outil.",
     "shadows":[
       {"id":"qwen-local","label":"Qwen 3.8 27B (local)","enabled":true,
        "agent":{"agent":"Ollama","model":"qwen3.8:27b-mlx"},"budget":{"max_duration_secs":1500}},
       {"id":"codex","label":"GPT-6.1 (Codex)","enabled":true,
        "agent":{"agent":"Codex","model":"gpt-6.1-sol"},"budget":{"max_duration_secs":900}},
       {"id":"kimi","label":"Kimi K3.1 Pro (OpenCode)","enabled":true,
        "agent":{"agent":"OpenCode","model":"opencode-go/kimi-k3.1-pro"},"budget":{"max_duration_secs":900}}]}
  ]
}'
GAME_RESP=$(curl -fsS -X POST -H "Content-Type: application/json" -d "$GAME_WF" "$API/workflows" 2>&1 || true)
case "$GAME_RESP" in
  *'"success":true'*) echo "  ✓ mini-game comparison (1 step, 3 shadows = 4 agents)";;
  *)                  echo "  ✗ mini-game workflow seed FAILED: $GAME_RESP";;
esac

# ── Print next steps ───────────────────────────────────────────────────
cat <<EOF

✓ Sandbox ready

Backend running on  http://localhost:$PORT
Frontend launch (from frontend/ dir, on port 5174 to avoid colliding
with a default Vite session pointed at your prod backend):

    cd frontend && KRONN_BACKEND_URL=http://localhost:$PORT VITE_DEV_PORT=5174 pnpm dev

(then open http://localhost:5174 in your browser)

Take your screenshots, then teardown with:

    kill \$(cat /tmp/kronn-demo-backend.pid) && \\
    rm -rf "$DATA_DIR" "$REPOS_DIR" /tmp/kronn-demo-backend.{log,pid}

EOF
