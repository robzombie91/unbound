#!/bin/sh
# Starts the Unbound Launcher from the extracted release folder.
# The launcher finds the `recomp` runtime beside itself; this script only
# makes that explicit and works from any current directory.
here=$(cd "$(dirname "$0")" && pwd -P) || exit 1
GBA_RECOMP_BIN="$here/recomp"
export GBA_RECOMP_BIN
exec "$here/gba-launcher" "$@"
