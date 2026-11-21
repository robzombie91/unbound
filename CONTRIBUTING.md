# Contributing

This is currently a private, personal-use fork. These notes keep it tidy.

## Ground rules

- **No game content, ever.** Never commit ROMs, UPS/IPS patches, BIOS images,
  save files, translated libraries (`*.so`), recorded label or IWRAM snapshot
  files, frame dumps, or anything derived from a game's code or data. They stay
  local; `.gitignore` lists the usual extensions but is not a safety net, so
  check `git status` and `git diff --cached --stat` before every commit.
- **Clean-room.** Follow the Legal section of
  [docs/UPSTREAM_README.md](docs/UPSTREAM_README.md): other emulators are fact
  references only, and no code is copied from them or from any game.
- **Licensing.** Contributions are under `MIT OR Apache-2.0`. Keep the upstream
  license files and `THIRD-PARTY.md` intact and credit upstream.

## Workflow

- Keep core correctness fixes, performance work and Unbound-specific features in
  separate commits, ideally separate branches. A correctness fix needs a
  regression test or a recorded `verify` result.
- Changing the generated code or the runtime ABI means bumping
  `TRANSLATION_REV` (`crates/recomp/src/main.rs`) so old libraries cannot load.
- Build in release mode. Gate: `cargo test --release -p gba-core -p recomp-core
  -p armv4t`, then `recomp verify <rom> --frames 600` must print `MATCH`.
  Compare native and interpreter runs only with a frozen clock
  (`RECOMP_RTC_FORCE=1 RECOMP_RTC_EPOCH=<fixed>`), or results drift with the
  wall clock.
- Measure before optimizing; new diagnostics must be off by default and cost
  nothing per block when off.
- One-line imperative commit messages. Do not rewrite published history.
