# Unbound-Recomp (a Linux-focused fork of GBA-Recomp)

A hybrid native-recompilation runtime for the Game Boy Advance, being developed
to play **Pokémon Unbound** natively on Linux, with room for optional,
Unbound-specific enhancements later.

This is a fork of [JRickey/gba-recomp](https://github.com/JRickey/gba-recomp).
The recompiler, the hardware model (PPU, APU, DMA, timers, IRQs, saves, input,
RTC), the launcher and the packager are upstream's work; see
[Attribution](#attribution). The upstream README is kept as
[docs/UPSTREAM_README.md](docs/UPSTREAM_README.md).

> Status: a private, personal-use development project. It is **not** a fully
> native build of any game, and only a small part of it has been tested (see
> [Tested so far](#tested-so-far) and [Known limitations](#known-limitations)).

## What it does

- **Hybrid execution.** The ROM's ARM/Thumb code is translated ahead of time to
  C, compiled by the system C compiler into a shared library, and loaded at
  run time. Code that was not translated runs on a built-in ARM7TDMI
  interpreter instead. Both use the same memory bus and hardware model.
- **Interpreter fallback stays on.** Unknown code addresses, code that changed
  in RAM, and anything untranslatable fall back to the interpreter. It is
  also the reference used to check the native build (`recomp verify`).
- **You supply the ROM.** Nothing in this repository contains a ROM, patch,
  BIOS, save, translated library or recorded label file. Unbound is a patch
  for a different game's ROM; you must obtain and patch it yourself, legally.
- **Learned coverage.** A recording mode (`--record-labels`) notes which code
  addresses fell back to the interpreter while you played, so the next
  translation can include them. The records are local to your machine.

## Changes in this fork (on top of upstream)

Correctness: open-bus reads return the executing code's prefetch (this fixed
Unbound's Audio Options freeze); the RTC data bytes are shifted
least-significant-bit first and `RECOMP_RTC_FORCE=1` attaches the clock to ROMs
without the Seiko signature; a Wayland shutdown crash was fixed.
Analysis: ROM mirror `0x09` is analysed and translated like `0x08` (Unbound's
code lives in the upper half of its 32 MB ROM).
Performance: the RAM-code guard hash works eight bytes at a time and a
per-block environment lookup was removed (about 2.7x faster on one 6,000-frame
walk, see [ARCHITECTURE.md](ARCHITECTURE.md)).
Presentation: emulation is paced on the 59.7275 Hz wall clock, and audio
priming no longer runs extra emulated frames.
Diagnostics (all off by default): `RECOMP_TRACE_PACING`,
`RECOMP_PROFILE_SAMPLES`, `recomp runc --sav`.

## Tested so far

Observed on one machine (CachyOS, Wayland, NVIDIA, PipeWire), with one Unbound
build, by one person:

- Translation of about 165,000 blocks (about 679,000 instructions); the library
  loads and runs.
- `recomp verify` (interpreter vs native frame hashes) matches over 600 frames,
  with and without the forced clock; scripted 6,000-frame walks match.
- Interactive play of the overworld, menus, dialogue, Audio Options, a wild
  encounter, saving, pause/resume and clean shutdown; steady 59.7 fps.
- Native share of executed steps was typically about 95 to 99 percent.

## Known limitations

- Not fully native: the interpreter still runs some code, and the native share
  was seen to dip in some areas.
- Only Linux (Wayland, Vulkan, PipeWire) was tried. Upstream's macOS and
  Windows paths are untested here.
- A complete battle, every battle effect and long play sessions are untested.
- Translated code is generated from the ROM file at build time, so patching
  code in the ROM changes only the interpreter until the library is rebuilt.
- Translation needs a C compiler, about 2 GB of memory and about 70 s for the
  full library.
- No Unbound-specific features exist yet.

## Planned (not implemented)

Optional game-specific hooks at known native block entries, host-side
settings through the pause menu, and custom features, kept apart from the
core correctness work. See [ARCHITECTURE.md](ARCHITECTURE.md).

## Building and contributing

[BUILDING.md](BUILDING.md), [ARCHITECTURE.md](ARCHITECTURE.md),
[CONTRIBUTING.md](CONTRIBUTING.md).

## Attribution

Upstream: [JRickey/gba-recomp](https://github.com/JRickey/gba-recomp),
licensed `MIT OR Apache-2.0` (code) with `gamedb.sqlite` under CC0; the
license files `LICENSE-MIT`, `LICENSE-APACHE` and `LICENSE-CC0` and
[THIRD-PARTY.md](THIRD-PARTY.md) are kept unchanged. This fork's additions are
offered under the same terms. Pokémon is a trademark of its owners; this
project is not affiliated with or endorsed by them or by the Unbound authors.
