# Sage Architecture

Sage is a desktop workbench built on **Rust**, **SQLite (WAL)**, **Tauri 2**, **React 19**, **Zustand**, and **CodeMirror 6**. Durable state, filesystem/Git work, and agent process supervision live in the native Rust host; the WebView renders bounded projections and holds only disposable UI state.

## 1. Three-Level Workbench Model

The title bar owns a three-level **Surface / Agent / Editor** window switch. The level is saved in `settings.db` (`workbench_layout.window_mode`); a new profile starts in Surface:

- **Surface**
  - Left rail: Now, Threads, Projects, Recents, Apps, usage rings, device, and Settings. Open, it also lists pinned threads and pinned apps.
  - Now: open requests and unread results one at a time, running threads, recent results, and a composer with its own draft and project. An answer is held for four seconds so it can be undone. `settings.db` (`last_seen`) keeps when the window was last active, for "Since you left". "Continue in Surface" puts a summary of a chat into this composer. Sage writes it from stored rows without a model call, and only reads the old chat. The new thread takes over the old chat's agent and model. In the prompt the summary comes after the person's message, so the thread is named after the message.
  - One page at a time. Pages and level switches share the Back / Forward history with chats and Editor tabs.
  - Settings is a Surface page with its own search and page list. `Ctrl/Cmd+,` opens it from Surface and Agent; Escape returns to where you were.
- **Agent Mode**
  - Left: the open thread with its main chat and side threads. Projects and all threads are in Surface.
  - Center: one or two concurrent side-by-side Chat panes (bounded max 2).
  - Right pane: chat-scoped files, transient `Changes` multi-file diff lens, artifacts (Markdown, Mermaid, sandboxed HTML), subagent transcripts, and in-app browser Preview.
  - Explorer, Search, Git, Problems, Outline, and Timeline chrome never appear in Agent mode.
- **Editor Mode**
  - Left bar and side bar: Explorer (files, with the Outline and the Timeline of the open file below), Search & Replace (results as a list or a folder tree), and Source Control (repositories with branches, stashes and worktrees, changes, and the Graph of all commits). A click on the open view hides the side bar. A right-click on the left bar makes it compact or moves both to the right; the same is in View > Appearance and in the settings.
  - Center: one side, or two side by side, each with its own File / Diff tab strip. Only the user splits; Sage never does. Tabs are reordered, moved or copied between sides by dragging or by shortcut (besides files and changes only `Settings`, `Welcome` and the temporary Review open as tabs, once each and never saved; `Welcome` starts a file, opens a folder or a recent one, and can open by itself at the start; `Settings` holds the editing options with search, a filter for changed ones and a reset, for the person (`User`) or for one project (`Workspace`), and links to the full Settings page).
  - The same file on both sides is one document: one text, one unsaved state, and undo follows the side that was edited last. In a narrow window only the active side shows, with a button to the other. Tabs move and change order by keyboard, menu, and Command Palette.
  - A path bar above each file opens the folders along its path.
  - Bottom panel: Terminal, the integrated PTY terminal, and Output, up to 500 Git commands Sage ran, each with its folder and time. From the second terminal on, a list beside the shell shows them, to switch, rename (`F2`), reorder (drag, or `Shift` with an arrow key) or kill; the arrow beside New Terminal opens one with another shell. A repeated check replaces its earlier line, and checks leave the list before commits and pushes. Passwords and tokens in addresses and headers and commit messages are left out, and the list is kept in memory only. The panel can fill the center until a file is opened.
  - Right-click menus on files, folders, and tabs. Closing one or many tabs asks about each file with unsaved text first, and a tab whose text changed while its file was renamed or deleted stays open.
  - Moving a file to another folder never replaces a file. Its tabs follow it on both sides, and a file with unsaved text is not moved.
  - Status bar: branch, cursor position, indentation, encoding, line ending, language, and a bell that opens the last 50 messages.
  - Every project keeps its own open tabs, their order, the active tab, and each file's cursor and scroll place, also after a restart. Unsaved text stays in memory when another project is shown. The tab strip then names the project that holds it, quitting asks first, and removing that project is refused.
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
  sage-workspace-notify/  Native watcher of project files and their Git folders (workspace-notify-v2)
  sage-voice/             Out-of-process offline voice dictation worker
  sage-resource-monitor/  On-demand process-tree CPU, memory and I/O telemetry (sysinfo, no threads)
  sage-dev-bridge/        Feature-gated dev browser bridge auth, transport, run records
  sage-acp-core/          ACP adapter contract, transport, host intents, harness discovery
  sage-acp-store/         ACP SQLite stores, projections, migrations, session config
  sage-workbench-store/   Workbench SQLite stores (projects, layout, chats, settings, recovery, browser history/credentials/pinned apps, image artifacts)
  sage-repo-state/        Shared Git status snapshots (single-flight, monotone generations), spawn-free branch hints, watcher invalidation, contained gh GraphQL PR refresh
  sage-binding-claude/    Claude Code harness binding
  sage-binding-codex/     Codex harness binding
  sage-binding-pi/        Pi harness binding
  sage-binding-acp/       Standard / custom ACP harness binding
  sage-acp-runtime/       ACP session runtime: pumps, journal, process driver, runtime host, turn workspace
  sage-acp-service/       ACP service, harness registry, IPC DTOs, chat queue, attached context
  sage-browser/           In-app browser state: downloads, history, passwords, permissions, devtools
  sage-test-support/      Test-only helpers (dev-dependencies only)
  sage-test-fixtures/     Adversarial ACP fixture engine (fixture feature only)
scripts/                  Local validation gates, policy checks, bundle/performance budgets
docs/                     Architecture notes, render contracts, engineering specs, budgets
```

## 3. Native Host vs. WebView Boundary

- **Durable Truth in Rust & SQLite:** Projects, multi-root resource identities, sessions, turns, transcripts, file snapshots, dirty-buffer recovery, settings, and provider usage ledgers persist in SQLite (WAL) owned by Rust.
- **Editor Settings:** `settings.db` holds the person's own values (`editor_settings`) and those of a project (`project_editor_settings`), which win while that project is open and for its files. Both are set only in Sage; files inside a project cannot change them. Removing a project from Sage removes its values.
- **Unsent Work:** Unsent text, attachments, context chips and queued messages of each chat are saved in `settings.db` (`unsent_work`, one row for each) about one second after a change, in the background and on a connection of its own, and once more when Sage quits. They return to their chats at the next start, a queued message with the access mode it was written with, and text on Now with the project and agent chosen for it. When that project or agent is gone, the composer says so and sends nothing until another one is chosen. Rows of chats that are no longer in `sage.db` are dropped. A mark written in the background just before a prompt goes out, compared with the chat's turns at the next start, keeps text the agent already has from coming back. Rows over `1 MiB` are kept only while the table stays under `64 MiB`. What is not kept is told once in a notice and saved later when there is room.
- **Disposable WebView:** The WebView reads bounded projections over typed Tauri IPC commands and listens to normalized projection events (`acp-projection-changed-v1`). Heavy inactive views unmount or sleep automatically.
- **No Generic Shell/FS IPC:** Every IPC command is narrowly typed, registered in `src-tauri/capabilities/main.json` for the `main` WebView only, and validates canonical path containment.

## 4. ACP-First Agent Harness Runtime

- **Protocol-First:** ACP (Agent Client Protocol) is the first-class agent protocol. Protocol behavior never branches on harness names outside curated installation/discovery metadata.
- **Harness-First Model Derivation:** Users select an installed local harness first (`Claude Code`, `Codex`, `Antigravity`, `OpenCode`, `Pi`, or `Custom ACP`); available models and capabilities derive dynamically from that harness.
- **Out-of-Process Execution:** Harnesses run out of process under `sage-process` containment:
  - Windows: Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) with bounded process limits.
  - Unix (macOS / Linux): Process groups with bounded graceful-shutdown and reap deadlines.
- **Open Requests:** `load_open_requests` in `sage-acp-store` is the one bounded list of unanswered permission requests and questions across all projects. `sage-gpui` reloads it on `BackendEvent::OpenRequestsChanged`; every surface reads `WorkbenchState::open_requests` and answers through `answer_request`, whether or not the chat is loaded. `RequestCard` in `requests.rs` turns one into a title, question, and choices. The notch and Now answer through `hold_answer`, which waits four seconds so `undo_answer` can take the answer back; quitting sends what is still held. Peek on the Threads page answers the same way and sends what is held when it moves to another thread or closes. A chat shown in Peek is left out of the notch, and the reply box in Peek edits the same draft as the composer of that chat. `reply_to_thread` keeps the chat's Plan mode. Once the last turn has ended it sends the new text itself, so older queued messages that were held back after a failed or stopped turn stay in the queue. A restart ends open requests with their turn.
- **Thread Summaries:** A thread is a chat with no parent together with its subagents, side chats, and forks. `load_thread` in `sage-acp-store` reads one without loading its pages. A surface calls `WorkbenchState::ensure_threads` for the rows it shows, again after each change, then reads `thread_status` and `thread_summary`. Changes only mark a summary stale, so threads nobody shows cost nothing; one call covers at most 128, at most 512 are kept, and each reloads at most once a second. The Threads, Projects, and Recents pages and the pinned threads in the rail list every thread with `list_threads` and `load_thread_members`: `WorkbenchState::ensure_thread_list` loads titles first, then statuses in pages of 128, while Surface or Agent is open. A side thread is an ordinary chat whose tab metadata names its main chat in `parentChatId`; moving the main chat takes its side threads along, or moves nothing when one of them cannot go, and moving only a side thread makes it a thread of its own. `archive_chat` takes the side threads and forks along in one step, and `archived_thread_chats` in the settings store keeps which chats went together, so Undo, Restore, and Delete act on exactly those and the Archive shows one row. Untouched "New chat" drafts are left out, and a Done thread is reopened by a turn of its main chat that starts after the mark, or by a fork or side chat that finishes after it. A thread is unread when the last turn of its main chat, a side chat, or a fork completed or failed after that chat was last read (`chat_read_marks`); the sidebar marks the chat itself. The thread menu renames and moves through `rename_thread` and `move_thread`, which work in the background. Pull requests of a thread are the ones linked to any of its chats (`thread_pull_requests`).
- **Agent Conversation Resume:** When an agent process fails or stops, `recover_after_restart` and runtime recovery in `sage-acp-store` keep a resumable session as the chat's head, so the next message resumes the same native conversation. A new session after a failed one links to its conversation through `resumes_session_id`. If the harness no longer has it (`SessionNotFound`), `continue_in_new_session` in `sage-gpui` starts a new one and records a session notice in the chat. When the last turn failed before it finished, the next message carries what the resumed agent may lack (`attach_cut_off_turn`): the half answer and the messages sent during it that the agent had not read. After a stopped turn it carries only those messages. A message counts as read once the harness has taken it; Claude Code reports that later than the others, so such a message stays `started` until then and ends `cancelled` with its turn. The agent is told not to act on the record by itself.
- **Saved Chat Choices:** A chat comes back with its newest saved access mode, read across its sessions and its pre-session choice by `newest_chat_access`, and with the model and thinking level of its current or last session. A used or forked chat without a saved access mode returns to asking. Sending never replaces a saved choice.
- **Codex Forks:** The Codex process that makes a fork stays its only writer. Sage archives and at once unarchives the fork there, so the fork's own process can open it. If a fork without its own messages cannot be opened, it is made again from its original. Messages to a chat wait while it is being forked.
- **Sending Right After Stop:** A message waits until the stop of the turn before it is done and the agent has settled (`wait_until_sendable`), then goes once. Stopping a message that is still reading Codex's models ends that reading, and a message that had joined it starts its own.
- **Stop As An Answer Starts Or Ends:** What the agent still reports after Stop never fails the turn. An answer that finishes anyway counts as stopped.
- **Agents That Ignore Stop:** An agent that has not stopped 5 seconds after Stop is ended for that chat only (`STOP_OBEY_LIMIT`). The chat says so, and the next message resumes the same conversation. If an agent dies while a message waits for its settings, the message fails at once.
- **Codex Background Commands:** A command that Codex leaves running can report under its old turn after later answers. The adapter remembers ended turns (`older_turns`, at most 1024) and ignores such reports. Output Sage cannot place still ends the agent, and if no answer was running, the chat says so.
- **Replace In Files:** `replace_in_files` in `sage-gpui` writes each file through `replace_on_disk` in `sage-editor`, only while its text still has the fingerprint the search saw. Line endings and matches that were left out stay. Files with an unsaved Editor tab are skipped. The text before is kept in memory for Undo, at most 64 MB, until the next replacement.
- **No Bundled Runtimes:** Sage never bundles Node.js, Chromium, Monaco, `libgit2`, a third-party IDE extension host, or built-in agent CLIs.

## 5. Git & Workspace Bounds

- **System Git CLI:** All Git staging, commits, diffs, branches, remotes, history, and gutters invoke the user's installed `git` binary through `crates/sage-git`.
  - One changed block can be staged, unstaged or undone. Each action names the version of the file it was shown at and is refused once the file, the index, or HEAD differs. Undo keeps the line endings the file has on disk.
  - Sage's Git ignores global, system and included config. Only the credential helpers for remotes, `core.autocrlf`, `core.eol`, and the name and email of the person are read from there and passed on. Sage never writes or logs them.
  - When Sage stops its own Git, that Git's lock files go with it: on macOS and Linux Git gets a moment to remove them itself, and on Windows Sage removes `index.lock` once its Git has ended, if it saw that Git holding exactly that file. Any other lock stays, and except for fetch, pull and push the message names the file.
  - Sage runs no Git filter. Staging a whole Git LFS file, or a file with a filter the person has set up, is refused, and so is committing a whole file where an LFS pointer belongs.
- **Stashes:** A stash is named by its commit. A pop checks the index and every file before it writes, and drops the stash only after everything in it came back.
- **Commit Graph:** The graph is read in pages that keep the first page's branch tips.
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

Sage's Rust workspace is a one-way layered graph of 25 library crates under `crates/` plus the thin `sage` app shell (26 members), so edits rebuild and re-test only what they touch. The shell imports crate items directly from their owning crate; it keeps no re-export or alias shims for extracted modules:

```text
Layer 0 (Foundations):      sage-core, sage-process
Layer 1 (Protocol & Infra): sage-acp-protocol, sage-db, sage-domain,
                            sage-workspace, sage-workspace-notify,
                            sage-git, sage-images, sage-voice, sage-project,
                            sage-resource-monitor
Layer 2 (Engine Core):      sage-acp-core (adapter contract, host intents, leaf helpers)
                            sage-editor (documents, filesystem saves, replacement)
                            sage-terminal (PTY lifecycle, ConPTY/Unix backends, bounded output)
Layer 3 (Store & Bindings): sage-acp-store, sage-workbench-store,
                            sage-binding-claude, sage-binding-pi,
                            sage-binding-acp, sage-binding-codex
Layer 4 (Session Runtime & UI Model): sage-acp-runtime (pumps, journal, process driver, runtime host),
                            sage-ui-model (pure-Rust UI view models; grows slice-by-slice as TS reducers are deleted)
                            sage-repo-state (shared Git + pull-request state; the only gh launcher)
Layer 5 (Service & Domain): sage-acp-service, sage-browser, sage-harness-catalog, sage-dev-bridge (feature-gated)
Layer 6 (Tauri Shell):      sage (src-tauri: Tauri commands, AppState, windows, wiring)
Dev / Feature-Gated:        sage-test-support ([dev-dependencies] / optional test-support),
                            sage-test-fixtures ([dev-dependencies] / optional fixture feature)
```

### Rust Layering Invariants

1. **Only the shell imports Tauri, `wry`, or `tao`:** `deny.toml` `[bans]` restricts `tauri`, `tauri-plugin-dialog`, `tauri-plugin-fs`, `tauri-runtime`, `tauri-runtime-wry`, `wry`, and `tao` to the app shell (`sage`) and Tauri's own internal wrappers, and `scripts/cargo-layering-policy.mjs` rejects any direct or transitive normal dependency on `tauri*`, `wry`, or `tao` from any workspace member other than `sage`. Crates below the shell depend on narrow traits (event sink, settings reader, project root authority) instead of `&AppState` or `tauri::*`.
2. **One-way crate graph, binding isolation, and no new module cycles:** `scripts/cargo-layering-policy.mjs` encodes the layer table above (`CRATE_LAYERS`) and rejects every normal dependency from a lower layer to a higher one, plus a workspace member missing from the table, so a new crate must declare its layer. On top of the layer order it rejects these same-layer and downward edges: `sage` on any `sage-binding-*` (binding internals route through `sage-acp-service` and `sage-acp-core`), a binding on a sibling binding or on either store, either store (`sage-acp-store`, `sage-workbench-store`) on a binding, `sage-acp-store` on `sage-workbench-store`, `sage-acp-runtime` on a binding, `sage-ui-model` on any binding or `sage-acp-runtime`, and `sage-browser` on any binding, `sage-acp-runtime`, `sage-acp-store`, or `sage-acp-service` (`sage-acp-service` depends on `sage-browser`). The dev crates sit outside the stack: `sage-test-fixtures` may reach at most Layer 2 and is only ever an optional dependency; `sage-test-support` takes no workspace crate and is an optional normal dependency only of `sage-git` and `sage-binding-codex`'s optional `test-support` features. Module-level two-way cycles are ratcheted per crate across every workspace library target (`scripts/rust-module-cycles.mjs`), unioned over the `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc` targets so `cfg(windows)` and `cfg(unix)` modules are both covered, and must never increase.
3. **Test fixtures stay out of production:** `sage-test-support` and `test-support` features are reachable only from `[dev-dependencies]` (plus the reviewed optional `test-support` features on `sage-git` and `sage-binding-codex`, enforced by `scripts/cargo-test-support-policy.mjs`). `sage-test-fixtures` is never a non-optional normal dependency anywhere in the workspace (enforced by `scripts/cargo-layering-policy.mjs` and `scripts/cargo-feature-policy.mjs`); `sage` enables it only behind the opt-in `acp-fixture` feature.
4. **Workspace lints and `doctest = false` hygiene:** Every workspace member manifest (`src-tauri/Cargo.toml` and `crates/*/Cargo.toml`) inherits `[lints] workspace = true` and sets `[lib] doctest = false` so `cargo nextest` covers every test target (enforced by `scripts/cargo-layering-policy.mjs`). Newly extracted crates keep internals `pub(crate)` and own their own error types.
5. **Diagnostics target parity:** Log filtering accepts every `sage_*` workspace crate, not only `sage_lib`.
6. **Private root modules behind explicit facades:** `sage-editor`, `sage-harness-catalog`, `sage-terminal`, `sage-ui-model`, `sage-acp-core`, `sage-acp-store`, `sage-workbench-store`, `sage-browser`, `sage-acp-service`, `sage-binding-codex`, and `sage-binding-acp` declare every root module private and publish their API only through explicit `pub use` items in `lib.rs`, so the workspace `unreachable_pub` and `unnameable_types` lints flag any `pub` item no caller outside the crate can reach or name. A facade re-exports only items its own crate owns: callers import types such as `sage_acp_core::Prompt`, `sage_acp_store::RepositoryPause`, `sage_core::win32_path::authority_path_key`, or `sage_core::artifacts::ArtifactRecord` from the owning crate, never through a pass-through path. `sage_acp_core::TerminalMetadata` remains publicly re-exported because `curated_terminal_metadata!` expands to `$crate::TerminalMetadata` inside downstream binding crates. `sage-acp-service` maps binding-owned values at its boundary (`CodexRunError`, `CodexDiscoveryWindow`, `CodexAuthWindow`, `CodexApiKey`, `CodexAdmissionRefusal`, `CustomExecutableRefusal`), so the shell names no `sage-binding-*` type.

### Boundary Decisions

- **Editor persistence (WS-5):** The Layer 2 editor library owns document projection, filesystem saves and workspace replacement. The Tauri shell supplies its persistence interface by forwarding to the existing Layer 3 workbench store, which owns SQLite transactions and recovery records.

- **Browser boundary (S3):** `sage-acp-service` depends directly on `sage-browser` and uses its concrete attachment, permission, and request types (`BrowserAttachments`, `AttachmentLease`, `BrowserPermissionGate`, `BrowserCapabilityDispatch`, `BrowserRequest`). This Layer 5 edge is intentional: `sage-browser` owns the browser contract, attachment leases, and permission gate, and has no dependency on `sage-acp-service`, so the edge stays one-way. A `BrowserAttachmentPort` trait in `sage-acp-service` would only mirror that surface one-to-one. It would add an indirection without hiding a second implementation, so Sage does not add one. The shell implements the narrow native seams (`BrowserSessionContext`, `AttachedTabFactory`, `CdpTransport`) that the service and browser crates call back through.
- **Shared store error (IR-8):** `sage-acp-store` returns `sage_core::error::AppError` / `AppResult` from row-level and migration helpers, the same boundary error the shell already maps to IPC failures. Transactional mutations return the crate-owned `StoreError`, whose variants (`Conflict`, `Capacity`, `CommitUnknown`, `RepositoryBusy`, and so on) carry the outcomes callers must branch on. Sage keeps `AppError` at the shared boundary rather than adding a parallel per-crate error that would map one-to-one onto it. Error types are enums with structured variants; single-field `struct *Error(pub String)` newtypes are not admitted.
- **Remaining `dyn` ports on the hot path (IR-9 / S18):** Five trait objects stay deliberately dynamic, each paid once per batch, turn, or runtime rather than per frame: `&dyn ResourceMapper` (adapter translation maps resources once per normalized batch and keeps binding crates free of the store's generic parameters), `Arc<dyn ProjectionPublisher>` (the pump publishes once per committed batch and tests substitute recording publishers), `Arc<dyn DriverClock>` (the process driver and journal read time through one seam so deadline tests run without sleeping), `Box<dyn LaunchableRuntime>` (`sage-acp-core` erases the per-binding runtime type once per launch so the registry can hold heterogeneous harnesses), and `Arc<dyn NotificationSink>` (the notifier crosses into the shell's event emitter once per published notice). Making any of these generic would spread type parameters across the runtime host and service without removing a measurable cost.
- **White-box test suites retained in `src/` (RS-16):** Three test suites stay inside `src/` rather than moving to external `tests/` integration targets because they directly exercise private modules and crate-internal invariants that should not be widened into public crate APIs:
  - `crates/sage-acp-service/src/tests/` accesses private service submodules (`crate::ipc`, `crate::bindings`, `crate::service`, and `pub(crate)` test helpers) to verify IPC contract decoding, wire replay, command markers, and render parity against internal seams.
  - `crates/sage-acp-runtime/src/process_driver/first_turn_tests.rs` uses `super::*` and `super::test_support` to drive private process-driver state transitions, cancellation races, and activation journal invariants without exposing driver internals as `pub`.
  - `crates/sage-binding-codex/src/runtime/tests/` (and `runtime/tests.rs`) uses `super::*` and `crate::test_identity` to verify private Codex runtime frame handling, fork/thread-resume state machines, and batch-launch invariants without leaking private runtime structs through `sage-binding-codex`'s facade.

## 8. Frontend Layering Rules

Frontend modules follow a strict downward dependency flow enforced by `dependency-cruiser` (`npm run check:boundaries`, zero known violations in `.dependency-cruiser-known-violations.json`) and the store/IPC ratchet (`npm run check:fe-store-api`, zero violations across `src/features/`, `src/shell/`, and `src/app/`):

```text
src/app/         Bootstrap (App.tsx, mountApp.tsx), root store composition
                 (store.ts, storeTypes.ts), shared named selectors/dispatchers
                 (workbenchReads.ts), and lazy perf diagnostics overlay
   ↓             (features may import from src/app/ ONLY store.ts, storeTypes.ts,
                  and workbenchReads.ts; src/app/ outside App/store/storeTypes
                  never imports features)
src/shell/       Shell frame, layout, slot/surface registration, shell named
                 selectors (state/*selectors*.ts), and grouped chrome
                 (agent/, artifacts/, chrome/, navigation/, sourceControl/, tabs/, terminal/)
   ↓             (all static and dynamic feature imports go exclusively through each
                  feature's public index.ts barrel)
src/features/*   Feature slices, state coordinators, and surfaces (public index.ts
                 barrel; no deep cross-feature imports; no direct useWorkbenchStore
                 outside state/*selectors*.ts and state/*Slice.ts; no invokeNative
                 outside api/; chat/ grouped into acp/{activity,controls,projection,
                 state,turns}, api/, commands/, composer/, conversation/,
                 harness-controls/, home/, lazy/, state/, transcript/, voice/;
                 files/ grouped into api/, editor/, explorer/, gitGutter/, markdown/,
                 state/)
   ↓
src/shared/      Typed cross-layer seams (featureAdapters.ts: 12 typed lazy adapter keys;
                 workbenchSlots.tsx; disposable shared UI state and leaf stores)
   ↓
src/ui/, src/ports/, src/services/, src/styles/
                 Lower layers — never import upward into features, app, or shell
                 (and src/ui/ never imports upward into src/shared/)
   ↓
src/domain/      Pure dependency leaf (imports only src/domain/, including src/domain/acp/)
```

### Enforced `.dependency-cruiser.cjs` Rules

All thirteen `.dependency-cruiser.cjs` rules run at `severity: "error"` with zero baselined violations:

| Rule                            | From                                                                 | Forbidden Target                                                                            | Rationale                                                                                                                    |
| ------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `domain-is-leaf`                | `src/domain/**`                                                      | `src/**` outside `src/domain/**`                                                            | `src/domain/` is a pure dependency leaf (types, decoders, invariants).                                                       |
| `lower-layers-not-up`           | `src/(ui\|ports\|services\|styles)/**`                               | `src/(features\|app\|shell)/**`                                                             | Lower infrastructure and UI primitive layers never depend upward on features, app, or shell.                                 |
| `ui-not-to-shared`              | `src/ui/**`                                                          | `src/shared/**`                                                                             | `src/ui/` sits below `src/shared/`; shared seams inject loaders/callbacks into UI primitives rather than `ui` importing `shared`. |
| `shared-not-to-features`        | `src/shared/**`                                                      | `src/features/**`                                                                           | Features register lazy adapters into typed shared seams (`src/shared/state/featureAdapters.ts`, 12 keys) instead.            |
| `shared-not-to-app`             | `src/shared/**`                                                      | `src/app/**`                                                                                | App stores bind narrow reads into shared seams (`agentPaneStores`, `featureAdapters`) instead of `shared` importing `app`.   |
| `shared-not-to-shell`           | `src/shared/**`                                                      | `src/shell/**`                                                                              | Shell registers slots into `src/shared/state/workbenchSlots.tsx` instead of `shared` importing `shell`.                      |
| `no-features-to-shell`          | `src/features/**`                                                    | `src/shell/**`                                                                              | Features must not import upward into `src/shell/`. Shared state and UI slots pass via `src/domain/`, `src/shared/`, or props.|
| `features-to-app-store-only`    | `src/features/**`                                                    | `src/app/**` except `store.ts`, `storeTypes.ts`, `workbenchReads.ts`                        | Features may import only root store composition and shared named reads from `src/app/`; feature coordinators live in `src/features/*/` or `src/shared/state/`. |
| `no-cross-feature-deep`         | `src/features/<A>/**`                                                | `src/features/<B>/**` except `index.ts(x)`                                                  | Cross-feature imports go through the target feature's public `index.ts` barrel, never deep internal modules.                 |
| `no-shell-app-feature-deep`     | `src/(shell\|app)/**` (excl. `store.ts`, `storeTypes.ts`)            | `src/features/<F>/**` except `index.ts(x)` (both static and dynamic `import()`)             | All shell and app imports into features go exclusively through each feature's public `index.ts` barrel (including lazy loader functions). |
| `app-store-feature-slices-only` | `src/app/(store\|storeTypes).ts`                                     | `src/features/<F>/**` except `index.ts(x)`, `state/*Slice.ts`, `state/types.ts`, `browser/state/tabClosing.ts`, `files/explorer/workspaceNotifyCompose.ts` | Root store composition imports only declared slice factories, slice types, and narrow bootstrap adapters. |
| `app-not-to-features`           | `src/app/**` (excl. `App.tsx`, `mountApp.tsx`, `store.ts`, `storeTypes.ts`) | `src/features/**`                                                                    | `src/app/` stays feature-agnostic outside root bootstrap and store composition.                                              |
| `no-circular`                   | `src/**`                                                             | Any circular import chain in `src/**`                                                       | Cuts cycles with leaf modules or owner-registered typed seams.                                                               |

**Typed seam & store notes:**

- **`src/shared/state/featureAdapters.ts`:** Declares the 12-key `FeatureAdapters` contract (`notify`, `diff`, `chatEdit`, `admission`, `chatRuntime`, `history`, `transcript`, `codeMirror`, `textReplace`, `signIn`, `mermaid`, `fieldMic`), compile-time exhaustiveness-checked via `FEATURE_ADAPTER_KEYS` and verified at startup by `assertFeatureAdaptersRegistered()`.
- **Named selectors & typed IPC (`scripts/fe-store-api-ratchet.mjs`):** Production modules across `src/features/`, `src/shell/`, and `src/app/` read and mutate the workbench store exclusively through named hooks/readers/dispatchers in `src/app/workbenchReads.ts` or their layer's `state/*selectors*.ts` (never generic store aliases like `use*Workbench`, `*TransitionStore`, `use*Slice`, or `get*Slice`). Direct `invokeNative` calls are permitted only in `src/features/<feature>/api/` (plus `src/ports/` and `src/services/`).


## 9. Policy Ratchets & Tooling

### Bidirectional ratchets

Every debt baseline is a ratchet in both directions: new debt fails, and so does a baseline entry the code no longer produces, because a stale entry would let the same debt return unnoticed. Tighten a stale baseline by rerunning its script with `--update` (then `npx prettier --write` on the JSON); never hand-edit one.

| Ratchet                    | Script                                                 | Baseline                                                                      |
| -------------------------- | ------------------------------------------------------ | ----------------------------------------------------------------------------- |
| Production lines per area  | `scripts/line-count-ratchet.mjs` (via `check-policy`)  | `scripts/line-count-baseline.json`                                            |
| Frontend boundaries/cycles | `scripts/depcruise-ratchet.mjs` (`check:boundaries`)   | `.dependency-cruiser-known-violations.json`                                   |
| Dead code, full and prod   | `scripts/knip-ratchet.mjs` (`check:knip`)              | `scripts/knip-baseline.json` (`knip.json`), `scripts/knip-prod-baseline.json` |
| Rust module two-way cycles | `scripts/rust-module-cycles.mjs` (`check:rust-cycles`) | `scripts/rust-module-cycles-baseline.json`                                    |
| Small TS production files  | `scripts/small-ts-files-ratchet.mjs` (via `check-policy`) | `scripts/small-ts-files-baseline.json`                                     |
| ESLint disable comments    | `scripts/eslint-disable-ratchet.mjs` (via `check-policy`) | `scripts/eslint-disable-baseline.json`                                     |
| Feature store & IPC seam   | `scripts/fe-store-api-ratchet.mjs` (`check:fe-store-api`) | Zero baseline (`0` direct `useWorkbenchStore`/alias/`invokeNative` across features, shell, app) |

- **Line counts:** production lines may grow by at most 200 per area and in total; `SAGE_ALLOW_LOC_INCREASE=1` (the `loc-increase` pull request label) admits more. Files headed `// @generated` are not counted. Rust modules that compile only for tests count as test lines: test paths, the `fixture/`, `test_support/`, `wire_replay`, `wire_contract`, and `store_fixtures` trees, the `sage-test-support` and `sage-test-fixtures` crates, modules declared behind a test-only `cfg` (and everything below them), and files with no production items left once test-only items are removed. Individually gated items count as test lines too. A `cfg` is test-only when it cannot hold with `test` and the `test-support`, `fixture`, and `acp-fixture` features all off (for example `cfg(any(test, feature = "test-support"))` or `cfg(all(windows, feature = "fixture"))`, but not `cfg(any(test, debug_assertions))`); release builds never enable those features.
- **Knip:** the full pass (`knip.json`) treats tests as entries; the production pass (`knip.prod.json`) starts only from `src/main.tsx` and leaves tests and test fixtures out of the project, so exports kept alive only by tests are reported there.
- **Pull request base comparison:** `scripts/baseline-diff-check.mjs --base <sha>` runs on every pull request (`ci.yml`, Frontend and policy) and fails when any baselined count is higher than at the pull request base, so regenerating a baseline upward is never how a change admits debt. Line counts opt in with `loc-increase`; the knip, dependency-cruiser, and module-cycle baselines opt in with `baseline-increase` (`SAGE_ALLOW_BASELINE_INCREASE=1`).

### Source rules in `scripts/check-policy.mjs`

- **400-line cap exemption for pure data tables:** a `.ts` module whose top level holds only imports, re-exports, type aliases, interfaces, and `const` data, with no function, arrow function, method, accessor, class, or JSX anywhere (checked on the TypeScript AST), is exempt from the production line cap; its length is data, not logic.
- **Unbounded std channels:** `mpsc::channel()`, `mpsc::channel::<T>()`, and a bare `channel()` / `channel::<T>()` imported from `std::sync::mpsc` (grouped or aliased) fail outside test-only code; use `mpsc::sync_channel`.
- **Single-String error newtypes:** `struct *Error(String)` / `pub struct *Error(pub String)` in `crates/*/src` production code fails; give the error typed variants (`scripts/rust-source-policy.mjs`).
- **SQLite stays in the store crates:** production Rust outside `crates/sage-db`, `crates/sage-acp-store`, and `crates/sage-workbench-store` may not name `rusqlite`, `sage_db::rusqlite`, or `sage_db::Connection`. Sites another change is still removing live in a pending list in `scripts/rust-source-policy.mjs` that may only shrink: an entry that no longer hits fails as stale.
- **No test doubles in production Rust:** `struct Fake*`, `Mock*`, or `Stub*` outside `cfg(test)` items, test files, `cfg(test)`-declared modules, and the fixture and test-support trees fails the policy.

### CSS policy scripts

The five `scripts/css-*-policy.mjs` checks share comment/string masking, line lookup, and file reading through `scripts/lib/css-source.mjs`. The generic rules (comment-safe declaration scans, type scale, breakpoints, custom-property definitions) stay hand-written beside the custom cross-file rules (token authority, selector and z-index inventories, focus-ring parity, inline-control geometry) on purpose: the cross-file rules need the whole stylesheet inventory at once, which a per-file linter rule set cannot express, and splitting the generic half into Stylelint would add a dependency tree and a second configuration for a few dozen lines of shared, already-tested scanning code.

### Development-only tooling dependencies

`@eslint-community/eslint-plugin-eslint-comments`, `dependency-cruiser`, and `knip` are `devDependencies` used only by lint and policy gates. They add **96** packages to `package-lock.json` that nothing else reaches (55 through `knip`, 39 through `dependency-cruiser`, 2 through the ESLint plugin; 39 of the 96 are platform-specific optional binaries that install only on their own OS), about 13.6 MB installed on Windows. None of them is imported by `src/`, so the shipped web bundle and the desktop app carry **zero** bytes of them and no runtime cost; they only lengthen `npm ci` and the policy gates.

### Static-audit blind spots and lint baseline

- **Target-table dependency check (`CS-15`):** `scripts/cargo-target-deps-policy.mjs` (run by `check-policy`) reads `cargo metadata` and requires every `[target.'cfg(..)'.dependencies]` / `dev-dependencies` entry of a workspace member to be named by its library crate name (so `gdkwayland-sys` resolves to `gdk_wayland_sys`) in one of that member's Rust targets (`src/`, `build.rs`, `tests/`, `benches/`, `examples/`). The reviewed `TARGET_DEPENDENCY_ALLOWLIST` holds only `sage-workspace`'s `windows-core`, reached through `#[windows::core::implement]` expansion; a stale entry fails.
- **`cargo-machete@0.9.1` target-dependency blind spot (`CS-15`):** CI runs `cargo machete` without `--with-metadata` (`.github/workflows/rust.yml`), and `cargo-machete@0.9.1` inspects only top-level dependency tables, not `[target.'cfg(...)'.dependencies]`. Audits of all 25 workspace manifests confirmed three target-table cases that `cargo machete` does not inspect: (1) `crates/sage-workspace/Cargo.toml` `[target.'cfg(windows)'.dependencies] windows-core` has zero literal `windows_core` tokens in `crates/sage-workspace/src/` because it is referenced solely through proc-macro expansion of `#[windows::core::implement(IFileOperationProgressSink)]` in `resource_trash/platform/windows/progress_sink.rs` (must be kept and would require a crate-level `[package.metadata.cargo-machete]` ignore if target-table scanning is added); (2) `src-tauri/Cargo.toml` `[target.'cfg(target_os = "linux")'.dependencies] gdkwayland-sys` is imported under its lib crate name `gdk_wayland_sys` (`notifications/platform/xdg.rs`), which requires `--with-metadata` to resolve; and (3) `crates/sage-acp-service/Cargo.toml` had unused `[target.'cfg(unix)'.dependencies] libc` (and top-level `regex`) with zero references in `crates/sage-acp-service` after the `sage-acp-runtime` extraction, both of which have been removed.
- **Floating-promise ESLint proof (`CS-6`):** `eslint.config.js` enables `@typescript-eslint/no-floating-promises: "error"` with `projectService: true` across all production `src/**/*.{ts,tsx}` modules, with zero disable comments in `src/` and `0` errors reported by `npm run lint`.
