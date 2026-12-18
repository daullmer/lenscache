#!/bin/sh
# Starts a mount helper holding only CAP_SYS_ADMIN and the web service with no capabilities.
set -eu
[ "$(id -u)" = 0 ] || { echo "The automount entrypoint must start as root" >&2; exit 1; }
uid="${IMPORTER_UID:-10001}"
gid="${IMPORTER_GID:-10001}"
drop="--reuid=$uid --regid=$gid --clear-groups"
# shellcheck disable=SC2086
setpriv $drop --inh-caps=-all,+sys_admin --ambient-caps=-all,+sys_admin \
  --bounding-set=-all,+sys_admin /usr/local/bin/importer mount-helper &
# shellcheck disable=SC2086
exec setpriv $drop --inh-caps=-all --ambient-caps=-all --bounding-set=-all \
  /usr/local/bin/importer
