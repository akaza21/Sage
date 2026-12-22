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

Without `SAGE_PROFILE_DIR`, Sage opens your real profile.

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
node scripts/gate.mjs touched --base origin/main
```

It compiles the crates that differ from the base and every crate built on them,
then runs the changed crates' own tests. Use it instead of `cargo test -p <crate>`,
which silently leaves out tests behind features such as `test-support`. Add
`--list` to see the commands without running them. It does not replace the full
list above.

The Cargo target directory is your choice and is never tracked: set
`CARGO_TARGET_DIR`, or create an untracked `.cargo/config.toml`.

## Pull requests

- Keep production modules focused and ordinarily below 400 non-comment lines.
- Keep tests lean and contract-focused (black-box public API, SQLite invariants,
  wire translation, security/bounds regressions — never mocks).
- Put a new app test suite in `apps/sage-gpui/tests/app/`, which links the app once
  for all of them. Suites there run side by side in one process, so one that sets
  environment variables, checks browser, diagram or appearance state shared by the
  process, or fails when work takes longer than a tight time limit stays a file of its
  own in `apps/sage-gpui/tests/`. Polling for a result with a limit of 10 seconds or
  more is fine.
- Do not skip, delete, or loosen a test to make a gate pass.
- Do not add a dependency without stating its size and runtime impact.
- Pull requests run the pure-Rust CI workflow (`.github/workflows/ci.yml`).

## Project boundaries

The base installer must not grow a bundled Node runtime, Chromium, WebView2,
Monaco, `libgit2`, a third-party IDE extension host, or built-in harness runtimes.
