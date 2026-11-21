#!/usr/bin/env bash
# Validate a packaged Linux release the way a user would meet it: verify the
# checksum, extract into a clean directory, and run it with an empty
# environment. Fails on the first problem.
#   usage: validate-release.sh <archive.tar.gz>   (expects <archive>.sha256 beside it)
set -euo pipefail
ARCHIVE="$(cd "$(dirname "${1:?usage: validate-release.sh <archive.tar.gz>}")" && pwd -P)/$(basename "$1")"
step() { echo "validate: $*"; }
die() { echo "VALIDATE FAIL: $*" >&2; exit 1; }

step "checksum file matches the archive"
(cd "$(dirname "$ARCHIVE")" && sha256sum -c "$(basename "$ARCHIVE").sha256") || die "archive checksum"

W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT
mkdir -p "$W/x" "$W/home"
tar -xzf "$ARCHIVE" -C "$W/x"
D="$(echo "$W"/x/*)"; [ -d "$D" ] || die "no extracted folder"

step "inner checksums"
(cd "$D" && sha256sum -c SHA256SUMS >/dev/null) || die "SHA256SUMS inside the archive"

step "both programs present and executable"
for b in gba-launcher recomp unbound-launcher.sh; do [ -x "$D/$b" ] || die "$b missing or not executable"; done

step "no unresolved shared libraries"
for b in gba-launcher recomp; do
  if ldd "$D/$b" 2>&1 | grep -q "not found"; then ldd "$D/$b" | grep "not found" >&2; die "$b needs libraries this machine lacks"; fi
done

# Empty environment: no PATH entry for recomp, no GBA_* variables, a fresh HOME.
clean() { env -i PATH=/usr/bin:/bin HOME="$W/home" XDG_CONFIG_HOME="$W/home/.config" XDG_CACHE_HOME="$W/home/.cache" "$@"; }

step "runtime answers --version"
clean "$D/recomp" --version | grep -q '^recomp ' || die "recomp --version"

step "launcher finds the bundled runtime (direct)"
out="$(cd / && clean "$D/gba-launcher" --check-install)" || die "launcher --check-install failed: $out"
echo "$out" | sed 's/^/  /'
echo "$out" | grep -qF "runtime: $D/recomp" || die "launcher did not pick the runtime beside it"

step "launcher finds the bundled runtime (through unbound-launcher.sh, from another directory)"
out="$(cd / && clean "$D/unbound-launcher.sh" --check-install)" || die "script --check-install failed: $out"
echo "$out" | grep -qF "runtime: $D/recomp" || die "script did not use the bundled runtime"

step "runtime reports its status with no ROM (doctor)"
clean "$D/recomp" doctor --json | grep -q '"schema":1' || die "recomp doctor --json"

step "nothing was written next to the programs"
[ "$(ls "$D" | wc -l)" = 9 ] || die "extracted folder changed while running: $(ls "$D")"

echo "validate ok"
