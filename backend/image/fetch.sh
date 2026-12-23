#!/bin/sh
# fetch.sh <tool> <version> <arch> <url> — download the archive named by <url>
# into the current directory and check it against downloads.sha256, beside this
# script. No entry, or another content: the archive is removed and the build stops.
set -eu
tool="$1" version="$2" arch="$3" url="$4"
archive="${url##*/}"
table="$(dirname "$0")/downloads.sha256"
expected="$(awk -v t="$tool" -v v="$version" -v a="$arch" -v f="$archive" \
  '$1 == t && $2 == v && $3 == a && $4 == f { print $5 }' "$table")"
if ! printf '%s\n' "$expected" | grep -Eqx '[0-9a-f]{64}'; then
  echo "$tool $version for $arch: no single sha256 for $archive in downloads.sha256" >&2
  exit 1
fi
curl -fsSL --retry 3 -o "$archive" "$url"
if ! printf '%s  %s\n' "$expected" "$archive" | sha256sum -c -; then
  rm -f "$archive"
  echo "$archive is not the content downloads.sha256 expects" >&2
  exit 1
fi
