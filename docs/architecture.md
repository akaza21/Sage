# Sage Architecture

Sage is a desktop workbench built on **Rust**, **SQLite (WAL)**, **Tauri 2**, **React 19**, **Zustand**, and **CodeMirror 6**. Durable state, filesystem/Git work, and agent process supervision live in the native Rust host; the WebView renders bounded projections and holds only disposable UI state.

## 1. Two-Mode Workbench Model

The title bar owns a two-mode **Agent / Editor** window toggle (`D0`):

- **Agent Mode**
  - Left rail: project switcher and persistent chat navigation.
  - Center: one or two concurrent side-by-side Chat panes (bounded max 2).
  - Right pane: chat-scoped files, transient `Changes` multi-file diff lens, artifacts (Markdown, Mermaid, sandboxed HTML), subagent transcripts, and in-app browser Preview.
  - Explorer, Search, Git, Problems, and Outline chrome never appear in Agent mode.
- **Editor Mode**
  - Left tool rail: Explorer, Search & Replace, Source Control, Problems, and Syntax Outline.
  - Center: a single File / Diff / Settings tab strip with no automatic splits (`Settings` is the only non-resource tab admitted).
  - Bottom dock: integrated PTY terminal.
  - Optional review handoff: when entering Editor mode from an Agent diff review, a bounded, dismissible single-chat review popover (floating card, right-edge drawer, or minimized pill) can accompany the active review scope without becoming a center tab or chat list.
- **Shared Resources**
  - Files, per-file diffs, and previews opened from Agent mode are the exact same workbench resources used in Editor mode.
  - Agent edits summarize inline inside the originating Chat and open directly as per-file Diff tabs (no dedicated `review` tab kind exists in `workbench_tabs`).
  - Explorer and Source Control follow the active File or Diff resource.

## 2. Repository & Crate Layout

```text
src/                      React 19 + Zustand + CodeMirror 6 frontend (disposable UI state)
src-tauri/                `sage` thin Tauri 2 app shell: IPC commands, AppState, windows, wiring
crates/
  sage-core/              Shared foundation types, errors, limits, path/time helpers
  sage-process/           Out-of-process containment (Windows Job Objects / Unix process groups)
  sage-domain/            Domain models (projects, resources, harnesses, workbench state)
  sage-db/                SQLite (WAL) connection, migrations, and durable store helpers
  sage-acp-protocol/      Normalized ACP wire contracts, capabilities, lifecycle DTOs
  sage-git/               System Git CLI execution boundary and bounded repository queries
  sage-images/            Bounded prompt/artifact image normalization and admission
  sage-project/           Project registry roots, root authority, and path identity keys
  sage-workspace/         Bounded workspace walks and search helper
  sage-workspace-notify/  Native project file watcher (workspace-notify-v2)
  sage-voice/             Out-of-process offline voice dictation worker
  sage-resource-monitor/  On-demand process-tree CPU, memory and I/O telemetry (sysinfo, no threads)
  sage-dev-bridge/        Feature-gated dev browser bridge auth, transport, run records
  sage-acp-core/          ACP adapter contract, transport, host intents, harness discovery
  sage-acp-store/         ACP SQLite stores, projections, migrations, session config
  sage-binding-claude/    Claude Code harness binding
  sage-binding-codex/     Codex harness binding
  sage-binding-pi/        Pi harness binding
  sage-binding-acp/       Standard / custom ACP harness binding
  sage-acp-service/       ACP runtime, service, IPC DTOs, chat queue, turn workspace
  sage-browser/           In-app browser state: downloads, history, passwords, permissions, devtools
  sage-test-support/      Test-only helpers (dev-dependencies only)
  sage-test-fixtures/     Adversarial ACP fixture engine (fixture feature only)
scripts/                  Local validation gates, policy checks, bundle/performance budgets
docs/                     Architecture notes, render contracts, engineering specs, budgets
```

## 3. Native Host vs. WebView Boundary

- **Durable Truth in Rust & SQLite:** Projects, multi-root resource identities, sessions, turns, transcripts, file snapshots, dirty-buffer recovery, settings, and provider usage ledgers persist in SQLite (WAL) owned by Rust.
- **Disposable WebView:** The WebView reads bounded projections over typed Tauri IPC commands and listens to normalized projection events (`acp-projection-changed-v1`). Heavy inactive views unmount or sleep automatically.
- **No Generic Shell/FS IPC:** Every IPC command is narrowly typed, registered in `src-tauri/capabilities/main.json` for the `main` WebView only, and validates canonical path containment.

## 4. ACP-First Agent Harness Runtime

- **Protocol-First:** ACP (Agent Client Protocol) is the first-class agent protocol. Protocol behavior never branches on harness names outside curated installation/discovery metadata.
- **Harness-First Model Derivation:** Users select an installed local harness first (`Claude Code`, `Codex`, `Antigravity`, `OpenCode`, `Pi`, or `Custom ACP`); available models and capabilities derive dynamically from that harness.
- **Out-of-Process Execution:** Harnesses run out of process under `sage-process` containment:
  - Windows: Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) with bounded process limits.
  - Unix (macOS / Linux): Process groups with bounded graceful-shutdown and reap deadlines.
- **No Bundled Runtimes:** Sage never bundles Node.js, Chromium, Monaco, `libgit2`, a third-party IDE extension host, or built-in agent CLIs.

## 5. Git & Workspace Bounds

- **System Git CLI:** All Git staging, commits, diffs, branches, remotes, history, and gutters invoke the user's installed `git` binary through `crates/sage-git`.
- **Hard Resource Caps:**
  - Workspace and Git file walks admit at most **200,000** files, skip `.git` and `node_modules`, stream natively, and fail closed.
  - WebView lists are strictly capped: Explorer (**500**), Search matches (**500**), Git changes (**300**).
  - Worktrees are optional and never replace the project model.
  - Queues, IPC frames, terminal buffers, transcripts, and config options are all statically bounded.

## 6. Security & Performance Guardrails

- **Strict Tauri CSP:** Production builds enforce `script-src 'self'`, exact loopback/Tauri `connect-src`, and `'none'` for `object-src`, `base-uri`, and `form-action`.
- **Policy Enforcement (`scripts/check-policy.mjs`):** CI and local gates statically enforce module size (`<= 400` non-comment lines), area line-count ratchets, reviewed process-spawn modules, forbidden dependencies/primitives (`git2`, `electron`, `monaco-editor`, `mpsc::unbounded_channel`, `dangerouslySetInnerHTML`, `eval`), CSP parity, and transport contract parity.
- **Bundle & Runtime Budgets (`docs/performance/budgets.json`):** Verified on every build via `npm run test:web-bundle` and `npm run test:budgets` so startup chunks remain small and heavy features stay lazy-loaded.

## 7. Target Crate Layers & Dependency Direction

Sage's Rust workspace is a one-way layered graph of 23 library crates under `crates/` plus the thin `sage` app shell (24 members), so edits rebuild and re-test only what they touch. The shell imports crate items directly from their owning crate; it keeps no re-export or alias shims for extracted modules:

```text
Layer 0 (Foundations):      sage-core, sage-process
Layer 1 (Protocol & Infra): sage-acp-protocol, sage-db, sage-domain,
                            sage-workspace, sage-workspace-notify,
                            sage-git, sage-images, sage-voice, sage-project,
                            sage-resource-monitor
Layer 2 (Engine Core):      sage-acp-core (adapter contract, host intents, leaf helpers)
Layer 3 (Store & Bindings): sage-acp-store,
                            sage-binding-claude, sage-binding-pi,
                            sage-binding-acp, sage-binding-codex
Layer 4 (Service & Domain): sage-acp-service, sage-browser, sage-dev-bridge (feature-gated)
Layer 5 (Tauri Shell):      sage (src-tauri: Tauri commands, AppState, windows, wiring)
Dev / Feature-Gated:        sage-test-support ([dev-dependencies] / optional test-support),
                            sage-test-fixtures ([dev-dependencies] / optional fixture feature)
```

### Rust Layering Invariants

1. **Only the shell imports Tauri, `wry`, or `tao`:** `deny.toml` `[bans]` restricts `tauri`, `tauri-plugin-dialog`, `tauri-plugin-fs`, `tauri-runtime`, `tauri-runtime-wry`, `wry`, and `tao` to the app shell (`sage`) and Tauri's own internal wrappers, and `scripts/cargo-layering-policy.mjs` rejects any direct or transitive normal dependency on `tauri*`, `wry`, or `tao` from any workspace member other than `sage`. Crates below the shell depend on narrow traits (event sink, settings reader, project root authority) instead of `&AppState` or `tauri::*`.
2. **One-way crate graph, no new module cycles:** No crate below `sage` depends on `sage`, no binding crate (`sage-binding-*`) depends on another binding crate, and bindings do not depend upward into `sage-acp-service`, `sage-browser`, `sage-dev-bridge`, or `sage-acp-store` (with temporary allowlisted seam edges in `scripts/cargo-layering-policy.mjs` for `sage-binding-{acp,codex,pi} -> sage-acp-store` and `sage-browser -> sage-acp-service` until S7 and S3 remove them). Module-level two-way cycles are ratcheted per crate across every workspace library target (`scripts/rust-module-cycles.mjs`) and must never increase.
3. **Test fixtures stay out of production:** `sage-test-support` and `test-support` features are reachable only from `[dev-dependencies]` (plus the reviewed optional `test-support` feature on `sage-git`, enforced by `scripts/cargo-test-support-policy.mjs`). `sage-test-fixtures` is never a non-optional normal dependency anywhere in the workspace (enforced by `scripts/cargo-layering-policy.mjs` and `scripts/cargo-feature-policy.mjs`); `sage` enables it only behind the opt-in `acp-fixture` feature.
4. **Workspace lints and `doctest = false` hygiene:** Every workspace member manifest (`src-tauri/Cargo.toml` and `crates/*/Cargo.toml`) inherits `[lints] workspace = true` and sets `[lib] doctest = false` so `cargo nextest` covers every test target (enforced by `scripts/cargo-layering-policy.mjs`). Newly extracted crates keep internals `pub(crate)` and own their own error types.
5. **Diagnostics target parity:** Log filtering accepts every `sage_*` workspace crate, not only `sage_lib`.

## 8. Frontend Layering Rules

Frontend modules follow a strict downward dependency flow enforced by `dependency-cruiser` (ratcheted via baseline so existing debt shrinks and no new violations land):

```text
src/app/         Application bootstrap & store wiring
   ↓
src/workbench/   Shell frame, layout, panes, title bar, Agent/Editor mode routing
   ↓
src/features/*   Feature slices (chat, files, diff, browser, artifacts, settings, ...)
   ↓
src/domain/, src/ui/, src/ports/, src/services/, src/styles/
```

- **No upward imports into the shell:** `src/features/**` must not import from `src/workbench/**`. Shared state needed by features belongs in shared domain/state modules or is passed via props/ports.
- **No circular module dependencies:** Circular import chains across `src/**` are ratcheted to decrease toward zero.
- **Public feature boundaries:** Cross-feature imports go through a feature's barrel/contract boundary rather than deep internal files.

