# Stack

Dependency versions per layer.

Moved out of `docs/AGENTS.md` (KT-191): a reference table with no rule in it —
checked, zero imperative lines — so no session needs it to start a task.

Not a duplicate of `architecture/overview.md`, which documents services, ports
and request flow but carries no version table. Keep it that way: versions here,
architecture there.

Each version cites the manifest it comes from; when a manifest changes, update
the row and its citation together.


| Layer | Technology |
|-------|------------|
| Backend | Rust (axum 0.8, tokio 1.x, serde 1, anyhow 1, rusqlite 0.44, ts-rs 12, reqwest 0.13, calamine 0.40, pdf-extract 0.12) `[src: file: backend/Cargo.toml:29-116]` |
| Frontend | React 19 + stable TypeScript 7 native compiler; TypeScript 6 alias retained for API-dependent lint tooling (Vite 8 / rolldown, Lucide icons 1.x). Node 24 or >= 26 per `engines` (Vitest 5 and ESLint 10 skip 23 and 25); `.node-version`, CI and the frontend image run Node 26 with pnpm 12 `[src: file: frontend/package.json:6-66]` `[src: file: frontend/pnpm-lock.yaml:2407#rolldown]` `[src: file: .github/workflows/ci-build.yml:93#node-version]` |
| Styling | CSS tokens + utility classes + component classes (`src/styles/`). Inline `style={{}}` only for dynamic values. No CSS framework |
| i18n | Custom lightweight system (fr/en/es/zh, one lazy chunk per locale), localStorage, no external lib `[src: file: frontend/src/lib/i18n.ts:6-11#UI_LOCALES]` `[src: file: frontend/src/lib/i18n.ts:13-21#STORAGE_KEY]` `[src: file: frontend/src/lib/i18n.ts:53-58#defaultLocaleLoaders]` |
| Type bridge | ts-rs (Rust → TypeScript) |
| Database | SQLite (`kronn.db`, WAL mode, foreign keys) |
| Streaming | SSE (Server-Sent Events) for agent responses and workflow run updates |
| Container | Docker Compose (backend + frontend + nginx gateway) |
| Agents | Claude Code CLI, OpenAI Codex CLI, **OpenCode CLI (SST, native ACP transport — `opencode acp`)**, Vibe (Mistral), Gemini CLI (Google), Kiro (Amazon), GitHub Copilot CLI, **Ollama (local, v0.4.0)** — HTTP API streaming `/api/chat` with system/user role separation, zero cost. Planned: DeepSeek |
| MCP sync | 7 formats: `.mcp.json` (Claude), `.kiro/settings/mcp.json` (Kiro), `.docs/mcp/mcp.json` (Kiro new), `.gemini/settings.json` (Gemini CLI), `.vibe/config.toml` (Vibe), `~/.codex/config.toml` (Codex), `~/.copilot/mcp-config.json` (Copilot CLI). Also syncs Claude Code's `.claude/settings.local.json` `enabledMcpjsonServers` whitelist |
| Skills sync | Native SKILL.md files written to `.claude/skills/`, `.agents/skills/` (Codex), `.gemini/skills/` for progressive agent discovery. Profiles synced as agent files (`.claude/agents/`, `.gemini/agents/`, `.codex/agents/`, `.copilot/agents/`). Vibe/Kiro: prompt injection fallback |
| API keys | Multi-key per provider (named keys, active selection), stored in `config.toml` as `[[tokens.keys]]` array. Agent auth files synced (e.g. `~/.codex/auth.json`). Override toggle per provider without deleting keys. |
| Token tracking | Per-message `tokens_used` + `auth_mode` (override/local). Codex: parsed from stderr. Claude Code: `--output-format stream-json --verbose --include-partial-messages` (tokens from `result` event and `message_delta`). Ollama: `prompt_eval_count` + `eval_count` from streaming JSON `done` chunk (cost: $0). Gemini CLI: `--output-format stream-json` (reply lines streamed from the `message` events, tokens from the final `result` event's `stats.total_tokens`, summed over models; unpriced). Vibe: `vibe-runner.py` prints `vibe_tokens:<prompt>:<completion>` on stderr when the Mistral API reports usage. `parse_token_usage` returns `None` (unmeasured) when no count exists — never 0; the discussion `messages.tokens_used` column is still `NOT NULL`, so a message stores 0 there. |

---
