#!/usr/bin/env bash
# Stage and archive the Linux launcher release.
#
# Env in:  VERSION  (tag without the leading v, e.g. 0.1.0-alpha)
#          BINDIR   (directory holding the built gba-launcher and recomp)
#          OUTDIR   (where the .tar.gz and .sha256 are written)
# Optional: SOURCE_DATE_EPOCH (file times; default: commit time)
# Prints the archive path on stdout.
set -euo pipefail

: "${VERSION:?}" "${BINDIR:?}" "${OUTDIR:?}"
case "$VERSION" in *[!A-Za-z0-9._+-]*|"") echo "package: bad version '$VERSION'" >&2; exit 1;; esac

NAME="unbound-launcher-${VERSION}-linux-x86_64"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
D="$STAGE/$NAME"
mkdir -p "$D" "$OUTDIR"
OUTDIR="$(cd "$OUTDIR" && pwd -P)"

for b in gba-launcher recomp; do
  [ -x "$BINDIR/$b" ] || { echo "package: $BINDIR/$b missing or not executable" >&2; exit 1; }
  cp "$BINDIR/$b" "$D/$b"
  # Release binaries keep debug info for profiling; the shipped copies drop
  # it (smaller, and no build-machine paths inside).
  strip --strip-unneeded "$D/$b"
  chmod 0755 "$D/$b"
done
install -m 0755 packaging/linux/unbound-launcher.sh "$D/unbound-launcher.sh"
install -m 0644 packaging/linux/INSTALL.md "$D/INSTALL.md"
install -m 0644 LICENSE-MIT LICENSE-APACHE THIRD-PARTY.md "$D/"

commit="$(git rev-parse HEAD 2>/dev/null || echo unknown)"
{
  echo "release:   v${VERSION}"
  echo "commit:    ${commit}"
  echo "crate:     $(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/') (workspace version; the binaries report this)"
  echo "rustc:     $(rustc --version 2>/dev/null || echo unknown)"
  echo "target:    x86_64-unknown-linux-gnu"
  echo "built by:  ${GITHUB_WORKFLOW:-local} ${GITHUB_RUN_ID:+run $GITHUB_RUN_ID}"
  echo "libraries needed by the binaries (ldd):"
  for b in gba-launcher recomp; do
    echo "  $b: $(ldd "$D/$b" | awk '$1 ~ /^lib/ {print $1}' | sort | tr '\n' ' ')"
  done
} > "$D/BUILD-INFO.txt"

(cd "$D" && find . -type f ! -name SHA256SUMS | sed 's|^\./||' | LC_ALL=C sort | xargs sha256sum > SHA256SUMS)

epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || echo 0)}"
ARCHIVE="$OUTDIR/$NAME.tar.gz"
tar -C "$STAGE" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$epoch" -cf - "$NAME" | gzip -9n > "$ARCHIVE"
(cd "$OUTDIR" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
echo "$ARCHIVE"
