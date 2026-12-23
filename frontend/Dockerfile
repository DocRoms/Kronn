# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# Build
FROM node:26-alpine@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33 AS builder
WORKDIR /app

# Node 25+ ships without Corepack: install the pnpm that `packageManager` in
# package.json pins (currently pnpm@12.30.1), the version local dev and CI use.
COPY package.json ./
RUN npm install -g "$(node -p "require('./package.json').packageManager")"

# `pnpm-workspace.yaml` is REQUIRED at install time since pnpm 11: it carries
# `allowBuilds` (whitelist of install-script deps) and the `overrides`, when
# there are any. Missing it triggers ERR_PNPM_LOCKFILE_CONFIG_MISMATCH
# on `--frozen-lockfile`. The `*` glob keeps the COPY tolerant if the file
# isn't present in older branches.
COPY package.json pnpm-lock.yaml* pnpm-workspace.yaml* .npmrc* ./
# 0.8.11 — onnxruntime-node's postinstall downloads CUDA GPU binaries from
# api.nuget.org on linux-x64: never used (browser bundle → onnxruntime-web,
# CPU binaries are bundled in the npm package) and the download regularly
# times out. Skip it (documented knob of the package's install script).
ENV ONNXRUNTIME_NODE_INSTALL=skip
RUN --mount=type=cache,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile

COPY . .
RUN pnpm build

# Serve
FROM nginx:alpine@sha256:25a0ee122bb000ec1286aa01f6dd34c8e01fb1a2c730e723398c513093cdc2c8
COPY --from=builder /app/dist /usr/share/nginx/html
COPY nginx.conf /etc/nginx/conf.d/default.conf
EXPOSE 80
