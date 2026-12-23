# Changelog

All notable changes to Sage are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and Sage uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Surface level beside Agent and Editor in the title bar, with a rail for Now, Threads, Projects, Recents, and Apps. `Ctrl/Cmd+1`, `2`, `3` now open Surface, Agent, and Editor.
- Threads page in Surface: every thread across projects with its subagents, latest update, and status, plus search, filters, Done and Reopen, and a row menu.
- Peek on the Threads page: `Space` opens a thread beside the list to answer its question, read its latest result and changed files, and reply without opening the chat.
- Board on the Threads page: columns by status or by project. Drag a card to Done or back, or use `Shift` with an arrow key.
- Saved views on the Threads page: name the current filters and bring them back later.
- "Continue in Surface": start a new thread from a chat with a summary of it that you can edit.
- In a chat: pin its first request under the header, a card that leads finished changes to the review in Editor, and Reopen and Continue in Surface under a completed thread.
- Native Antigravity CLI (`agy acp`) harness integration with generic Standard ACP upgrades (`session/load`, `session/resume`, dynamic `configOptions`/`modes`, `elicitation/create`, bounded `fs/read_text_file`, mid-turn steering, streaming coalescing, and usage/quota reporting).
- Interactive all-harness Progress timeline in the chat Overview surface with live step status and compact transcript chip.
- Live real-time editorial built-in artifacts (`sage_create_artifact`, `sage_patch_artifact`, `sage_update_artifact`) across harnesses with Markdown, Mermaid diagram, and sandboxed HTML previews.
- Agent right-pane multi-file `Changes` review lens with 1-click handoff to scoped Editor Source Control, diff review stepper, inline diff comments, and dismissible Editor review chat popover.
- CI supply-chain hardening: SHA-pinned GitHub Actions, `persist-credentials: false`, Dependabot automation, `cargo-deny` license allow-list, Linux Playwright smoke lane, and `npm ci --dry-run` lockfile sync gate.
- Open-source governance and documentation: `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `.github/CODEOWNERS`, `CHANGELOG.md`, and `docs/architecture.md`.

### Changed

- The Agent sidebar starts with the open thread: its name, status, computer, main chat, and side threads. The title bar shows the project and the thread, and each chat header names the chat inside the thread.
- Raised minimum Node.js engine requirement to `>=22.13.0` and exact-pinned `mermaid` to `12.4.0`.
- Reconciled Windows bundle configuration (`src-tauri/tauri.windows.conf.json`) to target NSIS with SHA-256 package checksums.
- The Editor is made of cards: a 44px left bar joined to the side bar, the tabs and file, the panel, and a status bar below. Outline moved under the files in Explorer, the panel can fill the center, and the branch in the status bar opens Source Control.

### Fixed

- Opening an older chat that is not in the Inbox no longer jumps to another chat when its project reloads.

## [0.1.0] - Initial Architecture Milestone

### Added

- Two-mode Agent / Editor desktop workbench built on Rust, SQLite (WAL), Tauri 2, React 19, Zustand, and CodeMirror 6.
- Out-of-process harness execution and discovery for Claude Code, Codex, OpenCode (ACP), Pi, and user-configured Custom ACP harnesses with OS process containment.
- Pure Editor mode with Explorer, Search & Replace, Git Source Control (via system `git` CLI), Syntax Outline, Quick Open, per-file Diff tabs, Settings tab, and integrated PTY terminal dock.
- Offline voice dictation worker (`crates/sage-voice`) and in-app WebView2 browser preview on Windows.
