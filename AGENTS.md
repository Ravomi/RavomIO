# AGENTS.md — RavomIO

Guidelines for AI coding agents working in this repository.

## Repository Layout

- **Workspace crates** (`Cargo.toml`, Rust 2024 edition, MSRV `1.89`):
  - `crates/cli` (`ravomio-cli`, binary `mio`): CLI entrypoints (`new`, `init`, `build`/`b`, `run`/`r`, `flash`/`f`, `monitor`/`m`, `clean`/`c`, `doctor`, `preview`, `sim`).
  - `crates/core` (`ravomio-core`): project templates, board definitions, build/flash orchestration.
  - `crates/ui` (`ravomio-ui`): `no_std` 2D UI, layout, widgets, motion/damage/surface primitives.
  - `crates/hal` (`ravomio-hal`): hardware traits and display drivers (e.g., ST7789).
  - `crates/host` (`ravomio-host`): desktop simulator, preview window, and Linux framebuffer host.
  - `tools/fontconv` (`ravomio-fontconv`, binary `fontconv`): font asset conversion tool.
- **Standalone board crates** (excluded from root workspace; use their own `.cargo/config.toml`):
  - `boards/stm32c532-oled`, `boards/qemu-rv32`.
- **Docs & benchmarks**:
  - `PRD.md`: architecture and acceptance specification (keep as the source of truth for design).
  - `TODO.md`: high-level roadmap index pointing to GitHub Issues.
  - `bench/`: local cross-link and build-timing scripts (`compat.sh`, `cache.sh`, `chain.py`, `incremental.py`, `loop.py`).

## Build, Lint & Test Commands

Run from the repository root unless noted:

```sh
# Build the mio CLI
cargo build --locked

# Run all workspace unit & integration tests
cargo test --workspace --locked

# Run tests for a single crate (e.g. ravomio-ui, ravomio-cli, ravomio-core)
cargo test -p ravomio-ui --locked

# Lint all workspace targets (warnings are errors)
cargo clippy --workspace --all-targets --locked -- -D warnings

# Check diff formatting / trailing whitespace
git diff --check
```

Target/hardware-adjacent checks (no physical board required):

```sh
# Cross-link HAL & bootloader template matrix (requires riscv32imc-unknown-none-elf)
bash bench/compat.sh

# Run desktop host examples
cargo run -p ravomio-host --example simulator
cargo run -p ravomio-host --example designer

# Build standalone STM32 board example (requires thumbv8m.main-none-eabi)
(cd boards/stm32c532-oled && cargo build --release --locked)
```

- Always verify changes by running the relevant `cargo test` / `cargo clippy` / `bench/compat.sh` commands after your final edit. Never claim completion from build or lint alone when runtime tests exist.

## Issue & GitHub PR Flow (`github-pr-flow`)

1. **Track work in GitHub Issues**: Concrete tasks, bugs, and deliverables live in GitHub Issues (`gh issue list`), not in `TODO.md`.
2. **Inspect before starting**: Read the target issue (`gh issue view <n>`) and check for existing/overlapping PRs (`gh pr list --state open`).
3. **Isolate changes**: Work on a dedicated branch or git worktree per issue/task. Do not mix unrelated dirty files or temporary artifacts into commits.
4. **Atomic local commits**: Stage only the files you changed (`git add <paths>`) and commit with a clear conventional prefix (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`).
5. **Do not push unrequested**: Only run `git push` or create a PR (`gh pr create`) when explicitly asked by the user.
6. **PR references**: Use `Closes #<n>` only when the PR completely satisfies the issue's acceptance criteria and has no conflicting open PRs; otherwise use `Refs #<n>`.
7. **Facts match source**: Only state file paths, symbol names, behaviors, and test outputs directly observed in this session.
