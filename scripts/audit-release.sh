#!/usr/bin/env bash
# Release-content audit. Fails if the archive holds anything that is not on
# the allowlist, anything game-specific or personal, or anything unsafe.
#   usage: audit-release.sh <archive.tar.gz>
set -euo pipefail
ARCHIVE="${1:?usage: audit-release.sh <archive.tar.gz>}"
fail=0
bad() { echo "AUDIT FAIL: $*" >&2; fail=1; }

top="$(tar -tzf "$ARCHIVE" | sed -n 1p | cut -d/ -f1)"
[ -n "$top" ] || { echo "AUDIT FAIL: empty archive" >&2; exit 1; }

# 1. Entry names: one top folder, no absolute or parent paths.
while IFS= read -r e; do
  case "$e" in /*|*..*) bad "unsafe path in archive: $e";; esac
  [ "${e%%/*}" = "$top" ] || bad "entry outside the single top folder: $e"
done < <(tar -tzf "$ARCHIVE")

# 2. Only regular files and the folder itself (no links, devices, setuid).
while IFS= read -r l; do
  case "${l:0:1}" in -|d) ;; *) bad "not a regular file or folder: $l";; esac
  case "${l:0:10}" in *s*|*t*) bad "setuid/setgid/sticky entry: $l";; esac
done < <(tar -tvzf "$ARCHIVE")

# 3. Exact allowlist: nothing else may ship.
allowed="BUILD-INFO.txt INSTALL.md LICENSE-APACHE LICENSE-MIT SHA256SUMS THIRD-PARTY.md gba-launcher recomp unbound-launcher.sh"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
tar -xzf "$ARCHIVE" -C "$tmp"
while IFS= read -r f; do
  n="${f#"$tmp/$top/"}"
  case " $allowed " in *" $n "*) ;; *) bad "file not on the allowlist: $n";; esac
done < <(find "$tmp/$top" -mindepth 1 -type f -o -mindepth 1 -type l)
for n in $allowed; do [ -f "$tmp/$top/$n" ] || bad "expected file missing: $n"; done

# 4. Explicitly prohibited kinds, for a clear message even if the allowlist changes.
while IFS= read -r f; do
  n="$(basename "$f")"; lc="$(printf '%s' "$n" | tr 'A-Z' 'a-z')"
  case "$lc" in
    *.gba|*.gbc|*.gb|*.agb|*.nds|*.zip|*.7z|*.rar) bad "game image or archive: $n";;
    *.ups|*.ips|*.bps|*.xdelta|*.vcdiff) bad "patch file: $n";;
    *.sav|*.srm|*.sa1|*.fla|*.eep|*.state|*.ss[0-9]) bad "save or save state: $n";;
    *bios*|*.rom) bad "BIOS or ROM-like file: $n";;
    *.labels|*labels*|*iwram*|*.snap|*snapshot*) bad "recorded labels or snapshot: $n";;
    *.so|*.so.*|*.dylib|*.dll|*.o|*.c|*.a) bad "library or build artifact (could be a game-specific translation): $n";;
    *.sqlite|*.db) bad "database (game identification data): $n";;
  esac
  # A 16 or 32 MiB file is cartridge-sized whatever its name.
  sz="$(stat -c %s "$f")"
  if [ "$sz" = 16777216 ] || [ "$sz" = 33554432 ]; then bad "cartridge-sized file: $n ($sz bytes)"; fi
done < <(find "$tmp/$top" -type f)

# 5. No personal development paths or user names anywhere (binaries included).
#    Pass extra markers (one per line) in AUDIT_FORBIDDEN, e.g. the build
#    machine's home folder.
markers=(-e "/home/rob" -e "PokemonUnboundRecomp" -e "robzombie91@")
while IFS= read -r m; do [ -n "$m" ] && markers+=(-e "$m"); done <<< "${AUDIT_FORBIDDEN:-}"
if hits="$(grep -raFl "${markers[@]}" "$tmp/$top" || true)" && [ -n "$hits" ]; then
  while IFS= read -r h; do bad "personal or build-machine path inside: ${h#"$tmp/"}"; done <<< "$hits"
fi

# 6. Binaries are real ELF executables; scripts are not binaries.
for b in gba-launcher recomp; do
  [ -x "$tmp/$top/$b" ] || bad "$b is not executable"
  head -c4 "$tmp/$top/$b" | grep -q $'\x7fELF' || bad "$b is not an ELF binary"
done

if [ "$fail" = 0 ]; then echo "audit ok: $(basename "$ARCHIVE") ($(find "$tmp/$top" -type f | wc -l) files, allowlist only)"; fi
exit "$fail"
