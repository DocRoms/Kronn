#!/bin/sh
set -eu

# The container runs a Linux Fastly CLI, so its native config lookup would
# target /home/kronn/.config. Read the profile from the read-only host-home
# mount instead: macOS stores it under Library/Application Support, while Linux
# and WSL use the XDG config directory.
case "${KRONN_HOST_OS:-Linux}" in
  macOS|Darwin) host_config="/host-home/Library/Application Support/fastly/config.toml" ;;
  *) host_config="/host-home/.config/fastly/config.toml" ;;
esac

# The CLI rewrites its profile when another version wrote it, and logs its
# errors beside it: each call works on a private copy, removed when it ends.
umask 077
base=/dev/shm
[ -w "$base" ] || base="${TMPDIR:-/tmp}"
state=$(mktemp -d "$base/kronn-fastly.XXXXXX")
child=
stopped=
stop() {
  stopped=1
  [ -z "$child" ] || kill -TERM "$child" 2>/dev/null || :
}
trap 'rm -rf "$state"' EXIT
trap stop HUP INT TERM

mkdir "$state/fastly"
if [ -f "$host_config" ]; then
  cp "$host_config" "$state/fastly/config.toml"
  chmod 600 "$state/fastly/config.toml"
fi

# Stopped while preparing: the CLI does not start.
[ -z "$stopped" ] || exit 143
# A background command reads /dev/null unless its input is handed over.
exec 3<&0
XDG_CONFIG_HOME="$state" /usr/local/bin/fastly-real "$@" <&3 3<&- &
child=$!
# Stopped between its start and this line.
[ -z "$stopped" ] || stop
status=0
wait "$child" || status=$?
# A signal ends `wait` early: the CLI is still the one that decides its status.
while kill -0 "$child" 2>/dev/null; do
  status=0
  wait "$child" || status=$?
done
exit "$status"
