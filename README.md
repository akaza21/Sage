<img src="apps/sage-gpui/assets/icons/sage-224.png" alt="Sage icon" width="96">

# Sage

Sage is a fast, persistent, GPU-native desktop workbench for agentic software development and focused code editing, built in pure Rust with GPUI.

## Overview

The title bar switches the whole window between three levels (`Ctrl/Cmd+1`, `2`, `3`), and Back returns to the page you left. The notch at its center opens search and shows requests that need your answer from any chat (`Ctrl/Cmd+I`); an answer can be undone for four seconds:

- **Surface** — The hands-off level, with pages for Now, Threads, Projects, Recents, and Apps. New profiles start here. Now shows one request at a time to answer, running threads, recent results, and a composer: `Enter` starts a thread and stays, `Ctrl+Enter` also opens it in Agent Mode. "Continue in Surface" in a chat's menu starts a new thread here with a summary of that chat, which you can read and change first. It keeps that chat's agent and model, and the summary row names the agent when you pick another one. Threads lists every thread with its side threads, the computer each runs on, latest update, and status, marks the ones with a result you have not seen, and has search, filters (one shows only threads with a pull request), sorting, saved views, rename, moving a thread to a project before it has run in one, Done, and a board by status, project, or host. Side threads can also be started on another connected computer from the open thread's sidebar. Peek opens a thread beside them, where you can answer its question, read the result, changed files, and linked pull requests, and reply. Projects shows what each project has going on, Recents holds pinned and recently opened threads with the archive at the end, and Apps opens pinned web apps beside the chat.
- **Agent Mode** — The open thread with its side threads on the left, one or two concurrent side-by-side chat panes in the center (pin a chat's first request on top, review finished changes in the Editor, reopen or continue a completed thread), and per-chat files, diffs, versioned editable artifacts (plans, Markdown docs, native GPU widgets, Mermaid & SVG diagrams with multi-tab switching, live Overview sync, readable diagram fit, binary media blobs & workspace file previews with hover-reveal alpha checkerboard, zoom dropdown, Canvas gallery, spatial pin/region annotations, bitmap copy, and composer drag-and-drop), subagent transcripts, and a lazy opt-in headless Chromium CDP Preview on the right. Every tab there, pinned sites included, stays with the chat it was opened in. When the right pane is closed, Overview shows the project's Source Control (including one-level child repositories in non-Git folders, expandable changed files with line counts, and branch hover cards) and Associated Pull Requests with hover cards and links that open in your browser or jump to the Editor with Back to chat.
- **Editor Mode** — A distraction-free code editor with menus in the title bar (`F10`); Explorer (files, moved by dragging or from the keyboard, with the Outline and the Timeline of the open file below), Workspace Search, and Source Control with a graph of all commits in a side bar on the left or right; one side or two side by side (`Ctrl/Cmd+\`) in the center, each with its own File / Diff / Settings tabs, kept per project with unsaved text and moved by dragging or by shortcut, and files opened on either side from the tree or the search; files, threads, lines, symbols, text, and commands in one search at the top (`Ctrl/Cmd+P`); and a panel with an integrated Direct-VT PTY/ConPTY terminal below, which can also fill the center.
- **Language tools in the Editor** — Suggestions, hover, definitions, outline, and problems for TypeScript and JavaScript (vtsls, oxlint, Biome), Rust (rust-analyzer, `cargo clippy`), Python (Ruff, basedpyright), and Go (gopls). Biome also checks JSON and CSS. Settings > Editor > Languages has four modes: Off, Lint only, On demand (servers start when you ask, the default), and Auto. Each tool can be found on `PATH`, installed, or set to a path there. A project's own code, such as build scripts and macros, runs only after you allow it. `Ctrl+Space` (`Option+Escape` on macOS) asks for suggestions, and the Problems panel below the code lists what the tools found.
- **Shared resources** — Files, per-file diffs, and previews opened from a chat are the same project resources used in Editor Mode. Agent edits summarize inline inside their originating chat and open directly as per-file diffs.

## Harnesses & Architecture

See [docs/architecture.md](docs/architecture.md) and [docs/specs/gpui-ui-design.md](docs/specs/gpui-ui-design.md) for the architecture overview and design tokens.

- **Harness-first execution** — Select an out-of-process agent harness first, then choose from the models that harness exposes. Supported harnesses include **Claude Code**, **Codex**, **Antigravity** (`agy acp`), **OpenCode** (ACP), **Pi**, and user-configured **Custom ACP** agents.
- **Durable native host & remote daemon** — Rust and SQLite (WAL) own project state, multi-root resource identity, session history, dirty-buffer recovery, filesystem watching, PTYs, and process containment (Windows Job Objects and Unix process groups). The headless `apps/sage-host` daemon runs the same `sage-host-runtime` engine on remote machines over SSH (Linux, macOS or Windows, using your SSH agent, `IdentityFile`, or a password that Sage asks for; Sage puts the matching helper there itself as `~/.sage/bin/sage-host-<version>`) or Tailscale Serve (loopback WebSocket bound strictly to `127.0.0.1` with paired token auth; nothing binds on `0.0.0.0`). While a chat runs, only what changed crosses the connection. An open Sage can also serve your other devices itself: turn it on under Settings > Remote Hosts > This Device for SSH, and choose a port there if Sage should also set up `tailscale serve`, show a pairing code, and list the paired devices.
- **Pure-Rust GPU UI** — `apps/sage-gpui` renders directly on the GPU via GPUI and `gpui-component` with zero WebView2/Electron overhead (`~110 MB` idle WorkingSet, `0 MB` idle browser). Remote loopback browser previews tunnel through a local loopback-only SOCKS5 proxy while public pages load directly.
- **System Git CLI** — Staging, commits, branches, remotes, history, conflict handling, and inline editor Git gutters run against the installed `git` binary with bounded repository walks.
- **Deliberate non-goals** — The base application never bundles Node.js, Chromium, WebView2, Monaco, `libgit2`, a third-party IDE extension host, or built-in agent runtimes.

## Platform Status

| Capability | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Agent & Editor GPUI workbench, ACP harnesses, Git CLI, Direct-VT terminal, Editable Artifacts, GPU Diagrams | Full (Primary) | Supported | Supported |
| Process containment | Enforced Job Objects | Cooperative process groups | Cooperative process groups |
| In-app Browser Preview (lazy OS Chromium CDP + HTTP fallback) | Full | Supported | Supported |
| Browser Password Autofill | Local DPAPI/AES-256-GCM Vault + `op`/`bw`/`rbw` CLI | `op`/`bw`/`rbw` CLI | `op`/`bw`/`rbw` CLI |

## Prerequisites

- **Rust** `1.89` or newer (pinned via [`rust-toolchain.toml`](rust-toolchain.toml))
- **Git** on `PATH`
- **Node.js** `22.13` or newer (used only for repo policy & harness-wire contract scripts)
- Platform native build prerequisites:
  - **Windows**: Microsoft C++ Build Tools & Windows SDK
  - **macOS**: Xcode Command Line Tools (`macOS 11+`)
  - **Linux**: X11/Wayland development headers, Vulkan/OpenGL drivers, and ALSA (`libasound2-dev` for voice capture). The normal build commands below include both X11 and Wayland; Sage uses Wayland when the session offers it and X11 otherwise. The packages are listed in [`desktop-packages.yml`](.github/workflows/desktop-packages.yml). The Linux archive holds the program and the remote helpers, no libraries, so the computer that runs it needs `libxcb`, `libxkbcommon` and `libxkbcommon-x11`.

Install and sign in to at least one supported local agent CLI (for example `claude`, `codex`, `agy`, `opencode`, or `pi`) to run live agent turns.

## Development

```bash
cargo run -p sage-gpui --bin sage-gpui            # Launch debug GPUI desktop app
cargo build -p sage-gpui --bin sage-gpui --release # Build optimized release binary
cargo build -p sage-host --bin sage-host --release # Build headless remote host daemon
```

The desktop packages hold the helper for a remote host beside the app: `sage-host-linux-x86_64`, `sage-host-linux-aarch64`, `sage-host-macos-aarch64`, `sage-host-macos-x86_64` and `sage-host-windows-x86_64.exe`. Sage uploads the one that fits, and replaces a helper from another build once no agent works there. There is none for Windows on ARM. A build from source has no helpers: build `sage-host` for the remote host and save it under that name in `<profile_dir>/remote-bins/`, or copy it to `~/.sage/bin/sage-host-<version>` there (with `.exe` on Windows). A Windows host needs the OpenSSH server that Windows offers, with any of its shells. **Sign in there with a user who is not an administrator:** Windows gives an administrator's SSH login full administrator rights, so agents and terminals there run with them, and Windows asks nothing. **Antigravity on a Windows host needs its own sign-in for Sage over SSH:** Windows does not open its password store to an SSH login, with a key or a password, so Sage has Antigravity (1.5.28 or newer) keep that sign-in in a file in `.gemini` in the user's folder there. The file is less protected than the store: besides the user, the administrators of that computer can read it. A sign-in made on the desktop of that host stays where it is and is not used over SSH. **Sign in to Claude, Codex and Antigravity on a remote host from here:** `Sign in` opens the page of the agent in the browser of this computer. Paste the code it shows into Sage, or for Codex enter the code that Sage shows there (ChatGPT must allow device code login in its security settings). The agent on the remote host does the sign-in with its own command and keeps it there; Sage never writes the code to disk. `Use the terminal` runs the same sign-in in the terminal of that host. On the remote machine, `sage-host --daemon` binds only a private Unix socket under `<profile_dir>/run/`, or on Windows a named pipe for that user (and an optional loopback `127.0.0.1` listener when paired with `tailscale serve`).

Point the app at a specific project at launch with `SAGE_OPEN_PROJECT=/path/to/repo` and isolate state during experiments with `SAGE_PROFILE_DIR=/tmp/sage-dev`.

### Verification & Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo machete
npm run check:policy
node scripts/rust-module-cycles.mjs
```

## Contributing & Community

- Read [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.
- Report security issues privately per [SECURITY.md](SECURITY.md).
- Participation is governed by the [Code of Conduct](CODE_OF_CONDUCT.md).
- Track notable changes in [CHANGELOG.md](CHANGELOG.md).

## License

Sage is licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
