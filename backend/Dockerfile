# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# External images carry a digest and the downloaded tools a sha256, both kept in
# the repository: scripts/ci/image_pins.py checks them in CI and refreshes them.
# ── Build stage ───────────────────────────────────────────────────────────────
# The builder's Debian is the runtime's (trixie): a binary linked against a newer
# glibc than the runtime ships would not start.
FROM rust:1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS builder
WORKDIR /build

# CARGO_PROFILE: "release" for prod (LTO, slow), "fast" for dev (no LTO, ~4x faster)
ARG CARGO_PROFILE=release

# Cache dependencies: copy manifests + dummy build.
# BuildKit cache mounts keep cargo registry & target dir across rebuilds,
# so only changed crates recompile (not the full dep tree every time).
# The backend is a workspace: the `kronn` package and the layer and feature crates under
# `crates/`, whose sources all live in `src/` (one root file per crate).
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN mkdir src && echo "fn main(){}" > src/main.rs && echo "" > src/lib.rs \
    && for manifest in crates/*/Cargo.toml; do \
         : > "src/$(sed -n 's|^path = "../../src/\(.*\)"$|\1|p' "$manifest")"; \
       done

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --profile ${CARGO_PROFILE} -p kronn 2>/dev/null || true

# Build app (only our code recompiles, deps are cached)
COPY src ./src
# Embedded resources read by `include_str!` at compile time (e.g. the Phase 2
# anti-hallu spec in `core::anti_halluc::SPEC_AGENTS_MD_V1`). Anything under
# `backend/` referenced via `include_str!` MUST also be COPIED here, otherwise
# the Docker builder breaks even though `cargo build` works locally. Caught
# 2026-05-26 when shipping the spec doc — see feedback_include_str_docker_context.
COPY docs ./docs
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    # 0.8.6 fix : `cargo clean -p kronn` BEFORE the build nukes the stale
    # `kronn` artifact left over by the dummy-lib first pass (line 17).
    # Without this, cargo's incremental cache keeps the empty-lib `.rlib`
    # metadata and the bin's `kronn::core` / `kronn::db` / … imports fail
    # with E0432. Cleaning only the `kronn` package preserves all deps in
    # the BuildKit cache → no extra dep-rebuild cost. Caught 2026-05-20
    # after adding `agent_api.rs` + `TokenExchange` variant.
    # The layer crates were built from empty roots too: same cleaning.
    { cargo clean -p kronn; \
      for manifest in crates/*/Cargo.toml; do \
        cargo clean -p "$(sed -n 's|^name = "\(kronn-[a-z0-9]*\)"$|\1|p' "$manifest")"; \
      done; } 2>/dev/null || true \
    && touch src/*.rs \
    && cargo build --profile ${CARGO_PROFILE} -p kronn \
    && cp target/${CARGO_PROFILE}/kronn /usr/local/bin/kronn

# ── Lint stage (optional, used by `make lint-backend`) ───────────────────────
FROM builder AS linter
RUN rustup component add clippy
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo clippy --workspace --all-targets -- -D warnings

# ── Images the runtime copies tools from ─────────────────────────────────────
FROM node:26-trixie-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS node-runtime
FROM ghcr.io/astral-sh/uv:0.14.0@sha256:63f073253f2826c7776cfd6072c08003422c4ada0ed87c7edc734ad2358f2c7f AS uv-tools

# ── Runtime stage ─────────────────────────────────────────────────────────────
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

# Create the non-root runtime user. APP_UID/APP_GID are only the ids it is born
# with: the PUBLISHED image (ghcr.io/docroms/kronn-backend, built once for every
# user) keeps 1000:1000, and entrypoint.sh aligns the user with
# KRONN_HOST_UID/KRONN_HOST_GID at container start (KT-1468). A local
# `make start-build` still bakes the host ids in, so there the remap is a no-op.
# On macOS the default GID is 20 which conflicts with 'dialout' in Debian — handle gracefully.
ARG APP_UID=1000
ARG APP_GID=1000
RUN if getent group ${APP_GID} >/dev/null 2>&1; then \
      existing=$(getent group ${APP_GID} | cut -d: -f1); \
      groupmod -n kronn "$existing"; \
    else \
      groupadd -g ${APP_GID} kronn; \
    fi \
    && useradd -u ${APP_UID} -g kronn -m kronn

# Git from trixie-backports (trixie ships 2.47): git 2.48+ reads the relative `gitdir`
# back-reference Kronn writes, so a worktree made here stays usable from the host (KT-2449).
# Only git and git-man are pinned there; apt takes from it what they need and trixie
# cannot give: git's GnuTLS libcurl, ngtcp2, and nghttp3 (which curl loads too). curl and
# its OpenSSL libcurl stay on trixie, with its security updates. The build fails below
# git 2.48.
RUN printf '%s\n' \
      'Types: deb' \
      'URIs: http://deb.debian.org/debian' \
      'Suites: trixie-backports' \
      'Components: main' \
      'Signed-By: /usr/share/keyrings/debian-archive-keyring.pgp' \
      > /etc/apt/sources.list.d/debian-backports.sources \
    && apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl gnupg python3 python3-pip python3-venv \
    make gh openssh-client unzip \
    # Agent sandbox and bridge sockets. The runtime still probes isolation.
    bubblewrap socat \
    # Loaded by the Node.js binary copied below.
    libatomic1 libstdc++6 \
    # `setpriv` (util-linux) drops root to the host user in entrypoint.sh.
    util-linux \
    # kronn-docs sidecar (WeasyPrint) runtime libs. WeasyPrint renders via
    # Pango + HarfBuzz; the older cairo/gdk-pixbuf libs are kept as a harmless
    # superset. fonts-dejavu-core gives WeasyPrint a default font so PDFs
    # aren't glyphless.
    libpango-1.0-0 libpangoft2-1.0-0 libharfbuzz-subset0 \
    libgdk-pixbuf-2.0-0 libcairo2 libffi8 fonts-dejavu-core libfontconfig1 \
    && apt-get install -y --no-install-recommends \
      git/trixie-backports git-man/trixie-backports \
    && dpkg --compare-versions "$(dpkg-query -W -f='${Version}' git)" ge 1:2.48 \
    && rm -rf /var/lib/apt/lists/* \
    # Fail the build, not every container start, if the privilege drop is absent.
    && setpriv --version \
    && bwrap --version \
    && socat -V

# Node.js and npm from the official image, for the agents and the npm MCP
# servers: Debian's Node 20 is out of support.
COPY --from=node-runtime /usr/local/bin/node /usr/local/bin/node
COPY --from=node-runtime /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
    && node --version && npm --version && npx --version

# Microsoft 365's API-only plugin obtains a delegated Graph token from Azure
# CLI. Microsoft supports Bookworm packages (the runtime itself is Trixie), so
# pin that signed repository suite and the exact CLI version for reproducible
# amd64/arm64 images. `/usr/bin/az` is wrapped below to read the host's mounted
# `~/.azure` profile; stdout remains the short-lived token consumed in memory.
ARG AZURE_CLI_VERSION=2.94.1
RUN mkdir -p /etc/apt/keyrings \
    && curl -sLS https://packages.microsoft.com/keys/microsoft.asc \
      | gpg --dearmor > /etc/apt/keyrings/microsoft.gpg \
    && chmod go+r /etc/apt/keyrings/microsoft.gpg \
    && printf '%s\n' \
      'Types: deb' \
      'URIs: https://packages.microsoft.com/repos/azure-cli/' \
      'Suites: bookworm' \
      'Components: main' \
      "Architectures: $(dpkg --print-architecture)" \
      'Signed-by: /etc/apt/keyrings/microsoft.gpg' \
      > /etc/apt/sources.list.d/azure-cli.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
      "azure-cli=${AZURE_CLI_VERSION}-1~bookworm" \
    && mv /usr/bin/az /usr/bin/az-real \
    && rm -rf /var/lib/apt/lists/*
COPY scripts/azure-docker-wrapper.sh /usr/bin/az
RUN chmod 0755 /usr/bin/az

# ── Playwright / Chromium for agent browser tooling ────────────────────────
# Agents drive a REAL browser through the Playwright MCP (inspect prod pages,
# verify runtime behaviour — e.g. is an Adobe opt-in object present). This slim
# runtime image ships none of Chromium's system libs (libnss3, libgbm1, the
# GTK/X11/alsa stack), and the non-root `kronn` agent has no working sudo/apt —
# so `mcp__Playwright__browser_navigate` failed with "missing libraries" and the
# browser could never launch (only the host CLI, with a full desktop, worked).
# Bake the browser AND its deps into the image, in a shared path the kronn-run
# MCP reads from.
ENV PLAYWRIGHT_BROWSERS_PATH=/ms-playwright
# Two distinct things: (1) the apt system libs Chromium needs, and (2) the EXACT
# browser the Playwright MCP drives. The MCP (even invoked as `--browser
# chromium`) uses the **chrome-for-testing** build, a different artifact than
# `playwright install chromium` — so we install THAT one via the MCP's own
# command. Without it, `browser_navigate` returned "Browser chrome-for-testing
# is not installed" and the agent's browser tooling never worked. KT-1975 — the
# version is the catalogue's (`core/registry.rs`, PLAYWRIGHT_MCP_PACKAGE): an
# upstream release must not install a build the pinned server does not drive.
# KT-2597 — both commands run as root, so they come from the lockfile: `npm ci`
# checks each package. The tree is root-owned and read-only to the runtime user:
# Playwright writes there only to install, and the pinned build is here.
COPY image/playwright-mcp /app/image/playwright-mcp
RUN cd /app/image/playwright-mcp \
    && npm ci --ignore-scripts --omit=dev --no-audit --no-fund \
    && node_modules/.bin/playwright install-deps chromium \
    && node_modules/.bin/playwright-mcp install-browser chrome-for-testing \
    && rm -rf node_modules && npm cache clean --force \
    && chown -R root:root /ms-playwright \
    && chmod -R u+rwX,go+rX,go-w /ms-playwright \
    && rm -rf /var/lib/apt/lists/*

# Checked downloads: `fetch.sh` stops the build unless the archive has the sha256
# recorded in `image/downloads.sha256` for that version and architecture.
COPY image /app/image

# Install glab (GitLab CLI) for MR creation and `glab mcp serve`. Held at
# 1.130.0: 1.131.0 removed `glab mcp serve`, which the catalogue's GitLab
# server (`mcp-gitlab` in core/registry.rs) still launches.
ARG GLAB_VERSION=1.130.0
RUN ARCH=$(dpkg --print-architecture) && \
    cd /tmp && \
    /app/image/fetch.sh glab "$GLAB_VERSION" "$ARCH" "https://gitlab.com/gitlab-org/cli/-/releases/v${GLAB_VERSION}/downloads/glab_${GLAB_VERSION}_linux_${ARCH}.deb" && \
    dpkg -i "glab_${GLAB_VERSION}_linux_${ARCH}.deb" && \
    rm -f "glab_${GLAB_VERSION}_linux_${ARCH}.deb"

# Fastly's official MCP server shells out to the Fastly CLI. Bake both pinned
# Go binaries so the registry entry works in Docker without user-side installs.
# The wrapper below points the Linux CLI at the host's read-only Fastly profile;
# the API token never becomes a Docker env var or a Kronn config value.
# The CLI rewrites that profile at start when its `[cli] version` stamp differs,
# and the mount is read-only: every call then fails. So the image's CLI must be
# the host's version, held at 15.4.0 until the profile is decoupled (KT-2584).
# fastly-mcp 0.1.11 is the last Go release; 2.x is a different npm package.
ARG FASTLY_CLI_VERSION=15.4.0
ARG FASTLY_MCP_VERSION=0.1.11
RUN ARCH=$(dpkg --print-architecture) && \
    case "$ARCH" in \
      amd64|arm64) FASTLY_ARCH="$ARCH" ;; \
      *) echo "Unsupported arch for Fastly: $ARCH" && exit 1 ;; \
    esac && \
    cd /tmp && \
    /app/image/fetch.sh fastly "$FASTLY_CLI_VERSION" "$ARCH" "https://github.com/fastly/cli/releases/download/v${FASTLY_CLI_VERSION}/fastly_v${FASTLY_CLI_VERSION}_linux-${FASTLY_ARCH}.tar.gz" && \
    /app/image/fetch.sh fastly-mcp "$FASTLY_MCP_VERSION" "$ARCH" "https://github.com/fastly/mcp/releases/download/v${FASTLY_MCP_VERSION}/fastly-mcp_v${FASTLY_MCP_VERSION}_linux-${FASTLY_ARCH}.tar.gz" && \
    tar -xzf "fastly_v${FASTLY_CLI_VERSION}_linux-${FASTLY_ARCH}.tar.gz" fastly && \
    install -m 0755 fastly /usr/local/bin/fastly-real && \
    tar -xzf "fastly-mcp_v${FASTLY_MCP_VERSION}_linux-${FASTLY_ARCH}.tar.gz" fastly-mcp && \
    install -m 0755 fastly-mcp /usr/local/bin/fastly-mcp && \
    rm -f fastly fastly-mcp fastly_*.tar.gz fastly-mcp_*.tar.gz
COPY scripts/fastly-docker-wrapper.sh /usr/local/bin/fastly
RUN chmod 0755 /usr/local/bin/fastly

# Install Bun for MCP servers and agent tooling that require it.
ARG BUN_VERSION=1.5.0
RUN ARCH=$(dpkg --print-architecture) && \
    BUN_ARCH=$(echo "$ARCH" | sed 's/amd64/x64/; s/arm64/aarch64/') && \
    cd /tmp && \
    /app/image/fetch.sh bun "$BUN_VERSION" "$ARCH" "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/bun-linux-${BUN_ARCH}.zip" && \
    unzip -o "bun-linux-${BUN_ARCH}.zip" -d /tmp/bun && \
    mv "/tmp/bun/bun-linux-${BUN_ARCH}/bun" /usr/local/bin/bun && \
    chmod +x /usr/local/bin/bun && \
    rm -rf /tmp/bun "bun-linux-${BUN_ARCH}.zip"

# Install uv (pinned version) as root, then make available to kronn user
COPY --from=uv-tools /uv /usr/local/bin/uv
COPY --from=uv-tools /uvx /usr/local/bin/uvx

# Install RTK (Rust Token Killer) — compresses shell outputs from agents
# before they reach the LLM context. Pinned: each bump is manual + validated
# against regression fixtures in backend/tests. Since RTK 1.0 the `rtk-<target>`
# download also carries a BUSL-1.1 engine; the image redistributes RTK, so it
# takes the `rtk-oss-<target>` edition (Apache-2.0 only, same `rtk` binary,
# same hooks and filters, no engine). Telemetry stays off without a prompt.
ARG RTK_VERSION=1.4.0
ENV RTK_TELEMETRY_DISABLED=1
# .NET tools such as the Azure MCP server stop at start without ICU (KT-2625).
ENV DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1
RUN ARCH=$(dpkg --print-architecture) && \
    case "$ARCH" in \
      amd64) RTK_TARGET=x86_64-unknown-linux-musl ;; \
      arm64) RTK_TARGET=aarch64-unknown-linux-gnu ;; \
      *) echo "Unsupported arch for RTK: $ARCH" && exit 1 ;; \
    esac && \
    cd /tmp && \
    /app/image/fetch.sh rtk "$RTK_VERSION" "$ARCH" "https://github.com/rtk-ai/rtk/releases/download/v${RTK_VERSION}/rtk-oss-${RTK_TARGET}.tar.gz" && \
    tar -xzf "rtk-oss-${RTK_TARGET}.tar.gz" -C /usr/local/bin rtk && \
    chmod +x /usr/local/bin/rtk && \
    rm -f "rtk-oss-${RTK_TARGET}.tar.gz"

# Install ccusage (agent CLI usage/cost reporter) so `GET /api/usage` can shell
# out to it with zero runtime npx fetch — same "pre-installed, pinned" discipline
# as RTK above. Reads the CLIs' local JSONL logs (Claude / Codex / Gemini …) and
# reports real token + cache breakdown with up-to-date pricing. `npm ci` takes the
# version and the content of the lockfile, native binaries of both architectures
# included. The tree stays root-owned: ccusage's launcher only chmods a binary
# that is not executable yet. The check runs as the kronn user.
RUN cd /app/image/ccusage \
    && npm ci --ignore-scripts --omit=dev --no-audit --no-fund && npm cache clean --force \
    && ln -s /app/image/ccusage/node_modules/.bin/ccusage /usr/local/bin/ccusage \
    && setpriv --reuid=kronn --regid=kronn --clear-groups env HOME=/home/kronn ccusage --version

# ── kronn-docs sidecar (PDF/DOCX/XLSX/PPTX generation) ──────────────────────
# The backend spawns a Python sidecar (FastAPI + WeasyPrint/python-docx/…) from
# `~/.kronn/venv/docs` to generate downloadable documents. Outside Docker that
# venv is created by `make docs-setup`; inside the image we BAKE it so document
# generation works out of the box — no manual step, no "Document sidecar
# unavailable" 503. `~/.kronn/venv` is NOT a mounted volume (compose only mounts
# the `~/.kronn/user-context` subdir), so the baked venv survives at runtime,
# where $HOME=/home/kronn → `venv_python_path()` resolves to it exactly.
COPY sidecars/docs /app/sidecars/docs
RUN python3 -m venv /home/kronn/.kronn/venv/docs \
    && /home/kronn/.kronn/venv/docs/bin/pip install --no-cache-dir --upgrade pip \
    && /home/kronn/.kronn/venv/docs/bin/pip install --no-cache-dir /app/sidecars/docs \
    && chown -R kronn:kronn /home/kronn/.kronn

COPY --from=builder /usr/local/bin/kronn /usr/local/bin/kronn
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod +x /usr/local/bin/entrypoint.sh
COPY scripts/ /app/scripts/

# Data directory owned by kronn. Run artifacts live outside it: the vault
# protection hides /data from every agent (KT-1585).
RUN mkdir -p /data /run-artifacts && chown kronn:kronn /data /run-artifacts

# Pre-create directories that volumes will mount into
# A new named volume copies its mount point's owner: without these, Claude
# Code cannot save a session and every resumed discussion turn fails.
# `.local/lib` is npm's global tree under NPM_CONFIG_PREFIX: `npx` reads it and
# stops on ENOENT, so no npm MCP server started until an `npm install -g` ran.
RUN mkdir -p /home/kronn/.local/bin /home/kronn/.local/lib /home/kronn/.local/share/uv \
    /home/kronn/.npm /home/kronn/.cache/uv /home/kronn/.config \
    /home/kronn/.claude/projects /home/kronn/.claude/sessions \
    && chown -R kronn:kronn /home/kronn/.local /home/kronn/.npm /home/kronn/.cache /home/kronn/.config \
       /home/kronn/.claude

# Allow kronn user to create symlinks in /home (for host-path compatibility).
# Agent configs mounted from the host may contain absolute host paths
# (e.g. Vibe's save_dir = "/home/<user>/.vibe/logs"). The entrypoint creates
# a symlink $KRONN_HOST_HOME → /home/kronn so these paths resolve correctly.
#
# Sticky bit (1777, like /tmp) lets non-root users create entries inside /home
# but prevents them from deleting or renaming entries owned by other users —
# safer than plain 0777 because it stops a compromised process from clobbering
# another user's home directory or symlinking it elsewhere.
RUN chmod 1777 /home

ENV KRONN_DATA_DIR=/data
ENV KRONN_RUN_ARTIFACTS_DIR=/run-artifacts
# Explicit container marker — is_docker() must NOT key on KRONN_DATA_DIR (a
# native user can set that too, and a false "docker" fail-opens the LAN guard).
ENV KRONN_IN_DOCKER=1
ENV PATH="/home/kronn/.local/bin:/usr/local/bin:${PATH}"
# The container runs as the non-root `kronn` user, but npm's default global
# prefix (/usr/local) is root-owned → `npm install -g <agent>` fails with
# EACCES, both at boot (entrypoint) and from the "Install" button. Point the
# global prefix at the user-writable, already-on-PATH ~/.local so every
# `npm install -g` lands in /home/kronn/.local/bin. Declared AFTER the
# build-time installs above, which keep the image's own prefix.
# Container-scoped only — the Tauri/host build never sees this Dockerfile.
ENV NPM_CONFIG_PREFIX=/home/kronn/.local
EXPOSE 3140

# No `USER kronn`: the entrypoint starts as root ONLY to align the kronn user
# with the host's UID/GID and fix volume ownership, then re-executes itself as
# that user through `setpriv`. The backend and every agent run unprivileged.
ENTRYPOINT ["entrypoint.sh"]
CMD ["kronn"]

