#!/usr/bin/env bash
# Print the docker-compose volume lines that hide the host's secrets from the
# backend container, and those of the extra repositories folders.
#
# `$HOME` is mounted read-only at /host-home and the container runs with the
# user's UID, so a 0600 file there is readable by every agent Kronn starts.
# Each listed path is covered by an empty read-only mount. Only paths that exist
# are masked: Docker cannot create a mount point inside the read-only
# /host-home, and an absent path has nothing to hide.
#
# An extra folder is mounted at its host path, because the host's Docker daemon
# resolves a bind source on the host, and under /host-home when it is below the
# home. The listed paths below it, or below the primary folder, are masked at
# each place. Folders are compared as the file system sees them, whatever link
# or spelling names them. A folder that is a listed path, or sits in one, is
# refused: its mount would uncover the mask.
#
# Usage: docker-secret-masks.sh [home] [empty-dir] [empty-file] [primary] [extras] [primary-rel]
# `extras` is separated by colons. docker-compose.yml also mounts the primary
# folder at /host-home/<primary-rel>.
set -euo pipefail

home="${1:-$HOME}"
empty_dir="${2:-./.docker/empty}"
empty_file="${3:-./.docker/empty-file}"
primary="${4:-}"
IFS=':' read -r -a extras <<<"${5:-}"
primary_rel="${6:-}"

# Directories holding credentials nothing in the container reads through
# /host-home. SSH keys are mounted separately under /home/kronn, so their copy
# here is masked too. Not masked, because a Kronn feature reads them here:
# `.azure` (Microsoft 365, backend/scripts/azure-docker-wrapper.sh) and the
# Fastly config (backend/scripts/fastly-docker-wrapper.sh). An agent in the
# same container can still read those; only one container per agent fixes it.
secret_dirs=(
    .config/kronn
    .ssh
    .aws
    .config/gcloud
    .config/gh
    .docker
    .kube
    .gnupg
    .password-store
)
secret_files=(
    .netrc
    .git-credentials
    .npmrc
    .pypirc
    .pgpass
    .config/hub
)

refuse() {
    printf 'Repositories folder refused: %s\n' "$1" >&2
    exit 1
}

# The existing path $1 without links, whether a folder, a file, or a folder this
# user cannot enter.
real() {
    local at="$1" link
    if (cd "$at" 2>/dev/null && pwd -P); then return 0; fi
    while [[ -L "$at" ]]; do
        link="$(readlink "$at")"
        case "$link" in
            /*) at="$link" ;;
            *) at="$(dirname "$at")/$link" ;;
        esac
    done
    printf '%s/%s\n' "$(cd "$(dirname "$at")" && pwd -P)" "$(basename "$at")"
}

# What is left of the real path $1 below the folder $2; fails when it is not
# below it.
below() {
    local at="$1" rest=""
    while [[ ! "$at" -ef "$2" ]]; do
        if [[ "$at" == / ]]; then return 1; fi
        rest="/$(basename "$at")$rest"
        at="$(dirname "$at")"
    done
    printf '%s\n' "$rest"
}

# One line per place in the container: Compose refuses two.
targets=$'\n'
volume() {
    case "$targets" in *$'\n'"$2"$'\n'*) return 0 ;; esac
    targets="$targets$2"$'\n'
    printf '      - %s:%s:%s\n' "$1" "$2" "$3"
}

secrets=()
empties=()
hide() {
    volume "$1" "/host-home/$2" ro
    empties+=("$1")
    secrets+=("$(real "$home/$2")")
}
for rel in "${secret_dirs[@]}"; do
    if [[ -d "$home/$rel" ]]; then hide "$empty_dir" "$rel"; fi
done
for rel in "${secret_files[@]}"; do
    if [[ -f "$home/$rel" ]]; then hide "$empty_file" "$rel"; fi
done

# Mask what the folder $1 holds of the listed paths, there and at $2, its place
# under /host-home, when it has one.
hide_below() {
    local folder="$1" second="$2" existing="$1" folder_real rest i
    # Docker creates a missing folder: its nearest parent says where.
    while [[ ! -e "$existing" ]]; do
        if [[ -L "$existing" ]]; then refuse "$folder goes through a broken link."; fi
        existing="$(dirname "$existing")"
    done
    if [[ ! -d "$existing" ]]; then refuse "$folder is not a folder."; fi
    if [[ ${#secrets[@]} -eq 0 ]]; then return 0; fi
    folder_real="$(real "$existing")"
    for i in "${!secrets[@]}"; do
        if below "$folder_real" "${secrets[$i]}" >/dev/null; then
            refuse "$folder holds credentials that Kronn hides from agents."
        fi
        if [[ -d "$folder" ]] && rest="$(below "${secrets[$i]}" "$folder")"; then
            volume "${empties[$i]}" "$folder$rest" ro
            if [[ -n "$second" ]]; then volume "${empties[$i]}" "$second$rest" ro; fi
        fi
    done
}

# Whatever spells it: `/`, `//` or a link. Checked before the last slash goes.
for folder in "$primary" ${extras[@]+"${extras[@]}"}; do
    if [[ "$folder" -ef / ]]; then refuse "the whole disk cannot be mounted."; fi
done

# docker-compose.yml mounts the primary folder itself, at both places.
primary="${primary%/}"
if [[ -n "$primary" ]]; then
    hide_below "$primary" "${primary_rel:+/host-home/$primary_rel}"
fi

for folder in ${extras[@]+"${extras[@]}"}; do
    if [[ -z "$folder" ]]; then continue; fi
    case "$folder/" in
        */../* | */./*) refuse "$folder must be written without '.' or '..'." ;;
        /*) ;;
        *) refuse "$folder must be a full path." ;;
    esac
    folder="${folder%/}"
    if [[ "$folder" == "$primary" ]]; then continue; fi
    second=""
    case "$folder" in
        "$home"/*) second="/host-home/${folder#"$home"/}" ;;
    esac
    hide_below "$folder" "$second"
    if [[ -n "$second" ]]; then volume "$folder" "$second" rw; fi
    volume "$folder" "$folder" rw
done
