# Sage

Sage is a fast, persistent desktop workbench for agentic software development and focused code editing, built with Rust and Tauri 2.

![Sage Agent Mode](docs/screenshots/agent-mode.png)

<details>
<summary><strong>Editor Mode screenshot</strong></summary>

<br />

![Sage Editor Mode](docs/screenshots/editor-mode.png)

</details>

## Overview

Sage splits the desktop window cleanly around two dedicated modes in the title bar:

- **Agent Mode** — Projects and persistent chats on the left, one or two concurrent side-by-side chat panes in the center, and per-chat files, diffs, artifacts (Markdown, Mermaid diagrams, sandboxed HTML), subagent transcripts, and an in-app browser Preview on the right.
- **Editor Mode** — A distraction-free code editor with Explorer, Search & Replace, Source Control, and Syntax Outline on the left tool rail; a single File / Diff / Settings tab strip with Quick Open (`Ctrl/Cmd+P`) in the center; and an integrated PTY terminal dock below.
- **Shared resources** — Files, per-file diffs, and previews opened from a chat are the same project resources used in Editor Mode. Agent edits summarize inline inside their originating chat and open directly as per-file diffs.

## Harnesses & Architecture

See [docs/architecture.md](docs/architecture.md) for the full architecture overview and invariants.

- **Harness-first execution** — Select an out-of-process agent harness first, then choose from the models that harness exposes. Supported harnesses include **Claude Code**, **Codex**, **Antigravity** (`agy acp`), **OpenCode** (ACP), **Pi**, and user-configured **Custom ACP** agents.
- **Durable native host** — Rust and SQLite (WAL) own project state, multi-root resource identity, session history, dirty-buffer recovery, filesystem watching, PTYs, and process containment (Windows Job Objects and Unix process groups).
- **Disposable WebView** — React 19, Zustand, and CodeMirror 6 render bounded projections under a strict Tauri CSP (`script-src 'self'`), with heavy inactive surfaces sleeping or unmounting automatically.
- **System Git CLI** — Staging, commits, branches, remotes, history, conflict handling, and inline editor Git gutters run against the installed `git` binary with bounded repository walks.
- **Deliberate non-goals** — The base application never bundles Node.js, Chromium, Monaco, `libgit2`, a third-party IDE extension host, or built-in agent runtimes.

## Platform Status

| Capability | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Agent & Editor workbench, ACP harnesses, Git CLI, PTY terminal, Artifacts | Full (Primary) | Supported | Supported |
| Process containment | Enforced Job Objects | Cooperative process groups | Cooperative process groups |
| Browser dev mode (`npm run dev` / `browser-bridge`) | Full | Not yet supported (use `npm run tauri dev`) | Full |
| In-app Browser Preview (native child WebView) | Full (WebView2) | Planned | Planned |
| Prebuilt installers (CI) | NSIS `.exe` + `SHA256SUMS.txt` | Universal `.dmg` + `SHA256SUMS.txt` | Build from source |

## Prerequisites

- **Node.js** `22.13` or newer (`engines.node >=22.13.0`)
- **Rust** `1.89` or newer (pinned via [`rust-toolchain.toml`](rust-toolchain.toml))
- **Git** on `PATH`
- Platform Tauri 2 prerequisites:
  - **Windows**: Microsoft C++ Build Tools, Windows SDK, and WebView2
  - **macOS**: Xcode Command Line Tools (`macOS 11+`)
  - **Linux**: WebKitGTK (`libwebkit2gtk-4.1-dev`), ALSA (`libasound2-dev` for voice capture), GTK 3, and standard Tauri system libraries

Install and sign in to at least one supported local agent CLI (for example `claude`, `codex`, `agy`, `opencode`, or `pi`) to run live agent turns.

## Development

```bash
npm install
npm run dev          # Live UI in a browser tab paired with a disposable debug backend (Windows/Linux)
npm run tauri dev    # Full native desktop window (required on macOS and for native child webviews)
```

`npm run dev` launches Vite on a loopback port (`--port <port>` or `SAGE_UI_PORT`) alongside `tauri dev --features browser-bridge` using an isolated throwaway profile under `~/.cache/sage-dev/` (never your real Sage profile). TypeScript edits hot-reload in place; Rust edits rebuild the backend and reconnect automatically. Native child webviews (such as the in-app Preview browser) and native OS dialogs require `npm run tauri dev`.

### Verification & Tests

```bash
npm run check         # Formatting, ESLint, Vitest, bundle budgets, web build, and policy checks
cargo test --workspace
npm run gate:fast     # Local PR gate without full Rust test suites
npm run gate:changed  # Full pull-request CI gate
```

Note on Cargo features: `--all-features` is intentionally unsupported because platform test lanes (`native-lane` on Windows, `cdp-lane` on Unix) and transport modes (`browser-bridge` vs `custom-protocol`) are mutually exclusive. Use `scripts/cargo-features.mjs` or `npm run gate:changed` to check the valid feature matrix for your OS.

## Contributing & Community

- Read [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.
- Report security issues privately per [SECURITY.md](SECURITY.md).
- Participation is governed by the [Code of Conduct](CODE_OF_CONDUCT.md).
- Track notable changes in [CHANGELOG.md](CHANGELOG.md).

## License

Sage is licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
