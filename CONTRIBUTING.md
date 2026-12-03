# Contributing to Sage

Read [AGENTS.md](AGENTS.md) first. It lists the product rules a change must
keep, and it applies to people and coding agents alike.

## Setup

Install the prerequisites from the [README](README.md#prerequisites), then:

```sh
npm install
npm run dev            # real UI in a browser tab against the real debug backend
npm run tauri dev      # the desktop app itself
```

## Development loop

`npm run dev` starts Vite on a free loopback port and a debug Sage backend
built with the `browser-bridge` feature, then prints one URL. Options:
`--port <n>` (or `SAGE_UI_PORT`) picks the port and `--jobs <n>` sets
`CARGO_BUILD_JOBS`.

- TypeScript edits hot-reload. A Rust edit rebuilds the backend; the tab waits
  for the new run and reloads itself.
- The debug backend uses a throwaway profile under `~/.cache/sage-dev/`, never
  your real Sage data.
- Only one `npm run dev` runs per checkout. Ctrl+C stops everything it started.
- The in-app Preview browser and native dialogs do not render in a browser
  tab; check those in `npm run tauri dev`.
- Not available on macOS yet; use `npm run tauri dev` there.

The bridge listens on 127.0.0.1 only, checks the Host and Origin of every
connection, pairs with a single-use code, and cannot be compiled into release
builds. A bare `tauri dev --features browser-bridge` prints a single-use link
that grants backend control until it is used, so do not paste it into logs or
issues.

The browser simulator under `tests/ui/simulator` is a test fixture for
Playwright and Vitest. It is not a substitute for checking a change against
the real backend.

## Checks

```sh
npm run check          # format, lint, Vitest, budgets, web build, policy
npm run gate:fast      # pull-request CI, less the Rust tests
npm run gate:changed   # everything pull-request CI runs
npm run gate:full      # gate:changed, this OS's after-merge lanes, visual suite
npm run test:ui        # Playwright visual suite
npm run smoke          # headless walkthrough of the rendered app with screenshots
cargo test --workspace
```

Run `npm run gate:changed` before you push.

`cargo --all-features` does not build: `cdp-lane` is Unix-only, `native-lane`
is Windows-only, and `browser-bridge` cannot join `custom-protocol`. The gate
passes Clippy every feature that builds on your platform.

`npm run test:native-lane` (Windows, WebView2) and `npm run test:cdp-lane`
(Linux or macOS, Chromium; set `SAGE_TEST_CHROMIUM`) run the real-browser
security lanes. `npm run test:e2e` drives installed, signed-in harnesses.

The Cargo target directory is your choice and is never tracked: set
`CARGO_TARGET_DIR`, or create an untracked `.cargo/config.toml`.

## Pull requests

- Keep a change focused, and add tests for changed behaviour. A test should
  lock in an input and its expected output, or a bug that stays fixed.
- Do not skip, delete, or loosen a test to make a gate pass.
- Do not add a dependency without stating its size and runtime impact.
- Pull requests run every Linux lane (`.github/workflows/ci.yml`). **Merge
  gate** is the required check.
- After merge (`.github/workflows/main.yml`), the Rust lanes run on Windows and
  macOS, and nightly runs build the Windows and macOS packages.

## Project boundaries

The base installer must not grow a bundled Node runtime, Chromium, Monaco,
libgit2, a third-party IDE extension host, or built-in harness runtimes.
