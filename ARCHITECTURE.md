# Architecture (fork notes)

The upstream design is in [docs/architecture.md](docs/architecture.md) and
[docs/labels.md](docs/labels.md). This file records what this fork learned and
where future extensions could attach. File and line references are to the
current tree and may drift.

## How native code and the interpreter fit together

1. `recomp-core` analyses the ROM from seed addresses (function boundaries,
   recorded labels, a short profiling boot), splits it into blocks, and emits
   C. Each block is a function `uint32_t b_<addr>_<a|t>(RtApi*, Machine*)`
   returning the next guest address.
2. The system C compiler builds the C into a shared library. `play` caches it
   as `<cache>/gba-recomp/t<TRANSLATION_REV>/<rom sha256>[-l<labels hash>].so`.
3. At run time the dispatch loop (`run_frame_native` in `crates/recomp/src/main.rs`)
   looks the current guest address up in a block table. A hit calls the native
   function; a miss runs one interpreter step (`rt_interp_one`) and continues.
4. Native loads, stores and clock ticks call back into Rust (`rt_read*`,
   `rt_write*`, `rt_tick` in `crates/gba-core/src/capi.rs`), so native code and
   the interpreter share one memory bus and one cycle count.

Code outside ROM (IWRAM, EWRAM) is translated from a snapshot, so each such
block starts with a content guard: it hashes its own bytes and falls back to the
interpreter if they changed. The ROM and BIOS are fixed images and need none.

## What the profile showed (6,000-frame walk, fixed clock)

| Stage | Time |
|---|---|
| Before this work (labels plus region-9 fix) | about 14.9 s |
| Cached `RECOMP_TRACE_IWRAM` lookup | about 11.3 s |
| Word-wise guard hash | about 5.5 s |
| Interpreter only (same script) | about 6.9 s |

Before the fixes, the byte-wise hash of every IWRAM block entry took about
52 percent of the time and a per-block environment lookup about 16 percent;
translated game code itself was under 2 percent. Remaining cost is mostly the
PPU and audio (shared with the interpreter) and about a fifth in the guard.
Numbers are from one machine, one input script, 3 runs per build.
A further option is a per-page write version so unchanged code skips hashing;
all guest writes to IWRAM and EWRAM pass through `Bus::write8/16/32` in
`crates/gba-core/src/mem.rs`, which is where it would hook in.

## Extension points (designs only, nothing built)

- **Function hooks:** replace a block-table slot with a host function. Blocks
  without hooks pay nothing. Only block entries can be hooked (function call
  targets always are). A hook must also be honoured when the interpreter
  reaches the address, as the existing MP2K audio hook does (`hook_match`).
- **Memory interception:** one bus serves native and interpreter code, so an
  address range can be intercepted in one place (the RTC at `0x080000C4`
  already works this way).
- **ROM patches:** data patches are visible to both tiers; code patches are
  not, because native code is generated from the ROM file. A patch set would
  have to join the cache key, as the label hash does now.
- **Excluding a function from translation** does not exist yet and would be
  needed to force a hooked function onto the interpreter.
- **Host UI:** the pause menu (`crates/menu`) draws into the 240x160 picture and
  is the natural home for native settings. Any game-specific feature must be
  gated on the full ROM hash and kept out of the core crates' hot paths.
- Do not add per-block checks: at tens of millions of block entries per
  6,000 frames they are the dominant cost.

## Provenance note: RTC and open bus

The RTC data-byte order and the open-bus prefetch rules were derived from the
S-3511A/GBA behaviour and checked by running the same sequences and the Unbound
Audio Options case on mGBA (MPL-2.0) as a black-box reference, through its
binary and debugger. No mGBA source files were present in the working area (only
its packaged binaries and public headers), and no code was copied. The Rust
code here is structured differently from any emulator's. This cannot prove that
nothing was recalled from reading public sources earlier, so keep the facts-only
rule of the upstream Legal section in mind when extending these parts.
