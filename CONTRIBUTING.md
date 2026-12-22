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
