# Contributing to Sage

Read [AGENTS.md](AGENTS.md) first. It lists the product rules a change must
keep, and it applies to people and coding agents alike.

## Setup

Install the prerequisites from the [README](README.md#prerequisites), then:

```sh
cargo run -p sage-gpui --bin sage-gpui
```

Set `SAGE_PROFILE_DIR` to a throwaway folder when experimenting so your real
Sage profile stays untouched, and `SAGE_OPEN_PROJECT` to open a repository on
startup.

To try Sage with a full sidebar, build a sample profile with 108 threads, long
names and empty projects, then start Sage on it:

```sh
cargo run -p sage-workbench-store --example sample_profile -- create <new folder>
SAGE_PROFILE_DIR=<new folder>/sample cargo run -p sage-gpui --bin sage-gpui
cargo run -p sage-workbench-store --example sample_profile -- ask <new folder>
```

In PowerShell, start Sage with:

```powershell
$env:SAGE_PROFILE_DIR = "<new folder>\sample"
cargo run -p sage-gpui --bin sage-gpui
```

Without `SAGE_PROFILE_DIR`, Sage opens your real profile. If it is set but empty, or
names something that cannot be a folder, Sage refuses to start. PowerShell before
7.5 removes a variable that you set to an empty text, so check the path in scripts.

Run the `ask` command while Sage is open. It adds running turns and open requests
with no agent behind them, so answering one reaches nobody. They hold 6 of the 8
live agent slots until Sage restarts. Sage ends them at its next start, so run
`ask` again after each restart.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo machete
npm run check:policy
node scripts/rust-module-cycles.mjs
```

While working, check only what you changed:

```sh
node scripts/gate.mjs focused --base origin/main --stop-on-fail
node scripts/gate.mjs touched --base origin/main
```

`focused` runs changed integration test targets (`--test <name>` / `--test contracts <mod>::`)
and touched-crate tests before downstream `cargo check`, narrowing purely test-only edits
and falling back conservatively to full crate tests on `src/`, helper modules, manifests,
fixtures, scripts, renames, or deletions. Add `--list` to inspect the selected targets,
feature flags, skipped work, and fallback reasons without running Cargo. Use `touched`,
`changed`, or `full` to opt out of narrowing; neither `focused` nor `touched` replaces
the complete pre-merge checks above or live desktop verification.

`touched` compiles the crates that differ from the base and every crate built on them,
then runs the changed crates' own tests. Use it (or `focused`) instead of `cargo test -p <crate>`,
which silently leaves out tests behind features such as `test-support`.

The Cargo target directory is your choice and is never tracked: set
`CARGO_TARGET_DIR`, or create an untracked `.cargo/config.toml`.

### Faster local builds and tests

Integration contract suites under `apps/sage-gpui/tests/contracts/`,
`crates/sage-gpui-{core,diagrams,chat,shell}/tests/contracts/`,
`crates/sage-git/tests/contracts/`, and
`crates/sage-workbench-store/tests/contracts/` compile into a single test
binary per crate (`--test contracts`), avoiding dozens of separate link steps.
Run a single suite by module filter:

```sh
cargo test -p sage-gpui --test contracts <suite>::
cargo test -p sage-gpui-shell --test contracts <suite>::
cargo test -p sage-workbench-store --test contracts <suite>::
```

A suite with `harness = false`, or one that reads or mutates process-wide state
(such as shared Chromium, downloads, shortcuts, pending editor writes, proxy
state, daemon headless mode, cache totals, UI font size, or `PATH`), gets its
own file directly in `tests/` instead of `tests/contracts/`.

To check module cycles only for crates touched since a base ref (including
staged, unstaged, untracked, and renamed files) while keeping the default full
workspace scan unchanged for CI and release gates:

```sh
node scripts/rust-module-cycles.mjs --changed-since origin/main
SAGE_CYCLES_CHANGED_BASE=origin/main node scripts/rust-module-cycles.mjs
```

Changes to `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, any member
`Cargo.toml`, `scripts/rust-module-cycles.mjs`, or
`scripts/rust-module-cycles-baseline.json` automatically fall back to the full
workspace scan. Passing `--require-tool` ignores `SAGE_CYCLES_CHANGED_BASE` so
enforcing CI lanes always scan the full workspace. The scan defaults to 2
concurrent workers; pass `--jobs 1` (or `SAGE_CYCLES_JOBS=1`) for serial
execution on memory-constrained machines.

`[profile.dev]` already enables `incremental = true` and
`debug = "line-tables-only"`. For faster local links and rebuilds on your
machine without requiring those tools for other contributors, configure them
in your untracked `.cargo/config.toml` or environment:

- **Windows (`lld-link`):** install LLVM `lld-link`, then set
  `[target.x86_64-pc-windows-msvc]` `linker = "lld-link"`.
- **Shared compilation cache (`sccache`):** install `sccache`, then set
  `RUSTC_WRAPPER=sccache` (or `[build]` `rustc-wrapper = "sccache"`). `sccache`
  does not disable Cargo incremental compilation automatically; incremental
  crates are skipped by default and `CARGO_INCREMENTAL=1` makes `sccache` exit
  with an error. Set `CARGO_INCREMENTAL=0` whenever `sccache` is active (for
  example across multiple worktrees), and keep `incremental = true` only when
  `sccache` is not active.

## Pull requests

- Keep production modules focused and ordinarily below 400 non-comment lines.
- Keep tests lean and contract-focused (black-box public API, SQLite invariants,
  wire translation, security/bounds regressions — never mocks).
- A test never starts an agent that is installed on the machine. Sage finds none in
  a test, so name a stand-in with `set_harness_override`.
- Do not skip, delete, or loosen a test to make a gate pass.
- Do not add a dependency without stating its size and runtime impact.
- Pull requests run the pure-Rust CI workflow (`.github/workflows/ci.yml`).

## Project boundaries

The base installer must not grow a bundled Node runtime, Chromium, WebView2,
Monaco, `libgit2`, a third-party IDE extension host, or built-in harness runtimes.
