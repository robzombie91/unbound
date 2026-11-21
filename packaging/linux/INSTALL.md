# Unbound Launcher for Linux: install and first run

This archive holds a matching pair built from one commit (see `BUILD-INFO.txt`):

| File | What it is |
| --- | --- |
| `gba-launcher` | the graphical launcher |
| `recomp` | the runtime the launcher starts (translates the game, then plays it) |
| `unbound-launcher.sh` | starts the launcher with the bundled runtime |
| `INSTALL.md`, `BUILD-INFO.txt`, `SHA256SUMS` | this file, how it was built, checksums of the files above |
| `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD-PARTY.md` | licenses (MIT OR Apache-2.0) and third-party notices |

The archive contains **no game data**: no ROM, patch, save, BIOS, recorded
labels, snapshots or translated libraries. You supply your own legally
obtained, already patched game image. Translated libraries are generated on
your machine from your ROM and never leave it.

## Verify the download

```sh
sha256sum -c unbound-launcher-VERSION-linux-x86_64.tar.gz.sha256
```

## Install

Extract anywhere (the folder is self-contained; keep both programs together):

```sh
tar -xzf unbound-launcher-VERSION-linux-x86_64.tar.gz
cd unbound-launcher-VERSION-linux-x86_64
./unbound-launcher.sh --check-install     # prints the runtime it will use; exit 0 = ready
./unbound-launcher.sh                     # opens the launcher
```

Nothing is installed system-wide and nothing is written next to the
programs. Settings, saves and the translation cache use the usual per-user
folders (`~/.config/gba-recomp`, `~/.cache/gba-recomp`).

## What the machine needs

- **A C compiler named `cc` on `PATH` (gcc or clang).** Required: the first
  time you play a ROM the runtime translates the game to C and compiles it
  (about 70 seconds on a modern CPU). Without it the game falls back to the
  slow interpreter. Debian/Ubuntu: `sudo apt install build-essential`;
  Arch/CachyOS: `sudo pacman -S gcc`.
- **x86-64 Linux with glibc 2.35 or newer**, the system libraries
  `libasound.so.2` (ALSA) and `libudev.so.1`, plus a desktop session
  (Wayland or X11, via `libwayland-client`/`libX11`/`libxkbcommon`) and a
  working OpenGL or Vulkan driver (Mesa or the vendor driver).
- Controllers are read through `libudev`; no extra setup.

## Platform notes

The launcher's folder buttons use your file manager (`xdg-open`). The
binaries are stripped; if you need symbols, build from source (`BUILDING.md`
in the repository).
