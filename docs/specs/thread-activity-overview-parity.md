# Thread Activity, Overview Panel & Running-Chat Parity Specification (AGY vs. Sage Across Claude Code, Codex, Pi & Antigravity)

| Metadata | Value |
|---|---|
| **Status** | Draft Specification (Code-Verified Audit + Visual Diff Baseline + Remediation Plan) |
| **Baseline Commit** | `main` @ `1c3963524` (`d:\Sage`) |
| **Target Harnesses** | Claude Code (`claude-code-sdk`), Codex (`codex`), Pi (`pi-rpc`), Antigravity (`antigravity-acp` / `agy v1.5.19`) |
| **Reference Benchmark** | Google Antigravity App (AGY 2.x Overview Panel, Hover Cards, Post-Turn Activity Footer & Settings) |
| **Visual Diff Assets** | [`./assets/thread-activity-overview-parity/`](./assets/thread-activity-overview-parity/) (`01`–`04`) |
| **Owner Decision 1 — Keep `Progress`** | **KEEP** Sage's `Progress` checklist (`OverviewProgressSection`, `AgentHeaderProgressPill` `Step N of M`, `PlanSummaryChip`, `PlanChip`) as a **default-ON first-class Overview section** alongside `Goals` — guaranteed across **Claude Code, Codex, Antigravity, and Pi**. |
| **Owner Decision 2 — Pi Default-On Todo/Progress** | Ship a **default-on** stateful `todo` checklist tool inside Sage's bundled Pi bridge (`crates/sage-binding-pi/src/bridge/extension.mjs`) emitting `NormalizedPayload::PlanEntries`, while cleanly deferring to and structurally projecting popular external Pi todo extensions (`examples/extensions/todo.ts`, `pi9/todo`, `diegopetrucci/pi-todo`, `rpiv-todo`, `TodoWrite`) when installed. |
| **Related Specs** | [`docs/harness-render-contract.md`](../harness-render-contract.md), [`docs/specs/antigravity-cli-harness.md`](./antigravity-cli-harness.md), [`docs/specs/agent-editor-flow-redesign.md`](./agent-editor-flow-redesign.md) |

---

## 1. Executive Summary

A full frontend (`src/`), Rust backend (`crates/`, `src-tauri/`), live-render, and Antigravity (AGY) documentation audit against `main` (`1c3963524`) shows that **Sage does not currently achieve exact parity with AGY** for thread activity visibility, Overview ergonomics, post-turn running indicators, or cross-harness fidelity:

1. **Overview Surface & Interaction Gaps (UI):**
   - AGY provides a **persistent, toggleable right-side Overview panel** (`Ctrl+Alt+O`, remembered per chat) with a **`⋮` Customize Sections** global visibility menu, top quick-nav rows (`Review`, `Files`, `Terminal`, `Plugins >`), collapsible section headers, rich left-docked **Hover Cards** (GitHub PR metadata card & monospace Background Task full-command card), inline hover actions (PR external-open `↗`, circular Background Task Stop icon), and a dedicated **`Goals`** section (active pinned + completed history).
   - Sage currently renders a **transient click-to-open `320×520px` dialog popover** (`src/workbench/AgentResourcesPopover.tsx`) with no `⋮` customization menu, no top quick-nav rows, non-collapsible section headers, cramped `Background tasks` rows (where `[Running] [Output] [Stop]` crush titles to ~14 chars), regex-only URL-scraped `Pull requests` (zero PR status/title/branch/author/hover card), and no `Goals` section in Overview (only `Progress` for ACP `plan` step checklists; `/goal` lives solely inside the Composer body).
2. **Running-Chat & Post-Turn Activity Footer Gaps (UI):**
   - Sage **matches** AGY's collapsible `Worked for Xs >` turn summary (`src/features/chat/ChatTranscriptFooter.tsx`) and renders active-turn shimmer, spinners, pulsing dots, and composer dock glow.
   - Sage **lacks** AGY's unified **bottom live status line** (`2 tasks running, 1 active goal` / `background agent running`) and its **hover/click floating `Background Tasks` popover** — critically, when a turn settles (`Worked for 57s >`) while async background tasks or subagents are still running, Sage's composer working glow turns off and there is no compact persistent footer indicator.
3. **Cross-Harness Backend Parity Gaps (Rust):**
   - Sage's frontend strictly follows the product invariant of **zero harness-name protocol branching**; every UI difference is driven by `CapabilitySnapshotV1` and emitted payloads.
   - **Antigravity (`antigravity-acp`) has the largest gap:** 5 ACP update variants (`AsyncTaskSpawned`, `AsyncTaskProgress`, `AsyncTaskStateUpdate`, `SubagentSpawned`, `SubagentStateUpdate`) are already declared in `crates/sage-binding-acp/src/surface.rs:24-28` **but completely unhandled in `translator.rs:192-215`** (falling into `Unsupported`), leaving async subagents stuck `"running"` and emitting zero `Background tasks` or `ToolExecution.progress`.
   - **Codex (`codex`)** splits background terminals into a separate Composer-dock `<details>` instead of Overview `Background tasks`, filters child transcripts to only 5 item types, lacks `goal.set` and subagent stop, and discards hook timing / `thread/status/changed` `activeFlags`.
   - **Pi (`pi-rpc`)** has no subagents, cross-harness delegation, background tasks/terminals, plans, goals, MCP management, or quota windows — while uniquely being the **only** harness populating `SessionChrome`.
   - **Claude Code (`claude-code-sdk`)** is the strongest baseline, with `goal_capabilities()` intentionally setting `observes: false` (no on-demand `GoalGet` RPC, even though passive `active_goal` replay frames are parsed — a UX/contract seam to revisit rather than a bug), missing command metadata for hover cards, and dropped nested subagent `thinking`/`tool_progress` frames.
   - **All 4 harnesses** have **zero backend Pull Request support** and **zero `update_focus` / native-harness-artifact ingestion**.

---

## 2. Visual Diff Evidence (Annotated AGY vs. Sage `main`)

> **Color Legend across all annotated screenshots:**
> - **Red (`MISSING`)** — Feature/interaction present in AGY and completely absent in Sage `main`.
> - **Amber (`PARTIAL / DIVERGENT`)** — Present in Sage with structural, UX, or cross-harness parity gaps.
> - **Green (`PARITY`)** — Matches AGY behavior closely.

### 2.1 Visual Diff 01 — Overview Panel Structure (`AGY` vs. `AgentResourcesPopover`)

![Visual Diff 01 — Overview Panel: AGY vs. Sage main](./assets/thread-activity-overview-parity/01-overview-panel-diff.png)

### 2.2 Visual Diff 02 — End-to-End Hover Cards & Inline Row Interactions (PRs, Background Tasks, Collapsed Goals)

![Visual Diff 02 — End-to-End Hover Cards & Inline Row Interactions](./assets/thread-activity-overview-parity/02-overview-hover-cards-diff.png)

### 2.3 Visual Diff 03 — Running Chat & Post-Turn Activity Footer (`Worked for 57s >` + `2 tasks running, 1 active goal`)

![Visual Diff 03 — Running Chat & Post-Turn Activity Footer](./assets/thread-activity-overview-parity/03-running-chat-footer-diff.png)

### 2.4 Visual Diff 04 — Cross-Harness Backend & Protocol Parity Map (`Claude Code` vs. `Codex` vs. `Pi` vs. `Antigravity`)

![Visual Diff 04 — Cross-Harness Backend & Protocol Parity Map](./assets/thread-activity-overview-parity/04-harness-diffs-claude-codex-pi-agy.png)

---

## 3. End-to-End UI & Interaction Diff Specification

Every target UI design below preserves `AGENTS.md` invariants: **Chat is a workbench tab**, **Rust & SQLite own durable truth**, **zero harness-name branching in `src/`**, **strict list/payload bounds**, **`<= 400` non-comment lines per module**, **CSP intact**, and **bundle headroom within `docs/performance/budgets.json`**.

> **Evidence Provenance Note (AGY Reference Benchmark):**
> - **Confirmed in official AGY docs ([`side-panel.md`](https://antigravity.google/docs/side-panel.md), [`settings.md`](https://antigravity.google/docs/settings.md)):** Persistent Overview panel open by default (`Ctrl+Alt+O` / `Cmd+Option+O`, remembered per conversation), `⋮ Customize Sections` global toggles, top rows (`Review`, `Files`, `Terminal`, `Plugins`), collapsible section headers, running-first + `See all` for `Subagents`/`Background Tasks`/`Goals`, `Modified Files` & `Uploads` hidden by default, `Conversation Steps` & `Context and quota indicator` App settings, and CLI `Show Active Tasks` (`hideActiveItems`).
> - **Confirmed in official AGY [`changelog.md`](https://antigravity.google/docs/changelog.md) + live screenshots:** Overview `Pull Requests` section, inline GitHub PR status pills & hover cards, nested subagents in Overview, and single-running-subagent click from the bottom status line.
> - **Observed from live AGY App screenshots (not yet documented in `side-panel.md`):** Exact PR hover-card field layout (`Branch`, `Author`, markdown preview, hovered `↗`), Background Task monospace full-command hover card + hover circular Stop icon, and the bottom `2 tasks running, 1 active goal` status line + floating `Background Tasks` popover.

### 3.1 Overview Panel Form Factor, Persistence & `⋮` Customize Sections

| Aspect | AGY Behavior | Sage `main` Today | Target Specification |
|---|---|---|---|
| **Container & Persistence** | Docked right-side panel open by default; per-chat remembered open/closed state; `Ctrl+Alt+O` (`Cmd+Option+O`) toggle; degrades to dismissible overlay on narrow panes ([`side-panel.md`](https://antigravity.google/docs/side-panel.md)). | Transient click-to-open `<MenuPopover role="dialog">` (`max 320×520px`, `src/workbench/AgentResourcesPopover.tsx:227-248`); overlaps chat messages; no keyboard shortcut. | Support both **pinned/docked Overview mode** (when right pane is closed and viewport has width) and **overlay popover fallback** (when right pane is open or narrow); add `Ctrl+Alt+O` / `Cmd+Option+O` toggle; persist open preference per chat in SQLite (`agent_overview_state`, LRU cap 128 chats). |
| **`⋮` Customize Sections Menu** | Three-dot button at top-right of Overview toggles global section visibility (checkmark menu): `Subagents`, `Background Tasks`, `Goals`, `Documents`, `Artifacts`, `Links` ON by default; `Modified Files` & `Uploads` OFF by default ([`side-panel.md`](https://antigravity.google/docs/side-panel.md)); `Pull Requests` added in AGY changelog & live app. | Completely absent. | Add `⋮` (`Customize Sections`) menu in Overview header backed by durable SQLite table `overview_section_preferences` (global across chats, bounded to known section enum IDs). **Default ON:** `progress`, `pullRequests`, `subagents`, `backgroundTasks`, `goals`, `artifacts`, `changedFiles`. **Default OFF:** `outputs`, `sources`, `sessionDetails`, `uploads`. *(Owner option: toggle `changedFiles` default OFF to mirror AGY's `Modified Files` default.)* |
| **Section Collapsing** | Clicking any section header collapses/expands the entire section (retaining the count badge, e.g., `Subagents 71`). | Section headers are static headings (`overviewHeading`); only individual lists have `"See all"` toggles. | Make every Overview section header an accessible disclosure `<button aria-expanded>` preserving the section title + numeric badge when collapsed. |
| **Top Quick-Nav Rows** | `Review` (+A/-D), `Files`, `Terminal`, `Plugins >` (hover submenu for plugin/MCP App views) pinned at top of Overview. | Absent from Overview; partial `Tools` grid (`Changes`, `Files`, `Terminal`, `Artifacts`, `Browser tab`) sits in right-pane `+` launcher (`BrowserNewTab.tsx:50-157`); no `Plugins` row. | Add compact top launcher rows inside Overview: **Changes** (live `+A -D` delta badge), **Files** (chat/project file quick-open), **Terminal** (launch/focus terminal), and **Plugins / MCP** (`>` popover listing connected MCP servers & extensions, reusing `read_acp_mcp_servers` / command catalog). |

### 3.2 Pull Requests — End-to-End Pipeline, Inline Pills & Rich Hover Card

| Aspect | AGY Behavior | Sage `main` Today | Target Specification |
|---|---|---|---|
| **Detection & Storage** | Structured PR tracking per conversation + live GitHub metadata (AGY changelog + live screenshots). | Frontend regex over `recentResourceTurns` — up to the **last 128 turns / 256 items** (`src/workbench/agentOverviewCounts.ts:54-63`, `taskResourceProjection.ts:111-123`, cap 16 PRs): `https://github.com/<owner>/<repo>/pull/<num>`. Zero Rust backend support. | Add a bounded Rust PR service (`crates/sage-acp-service` + SQLite `chat_pull_requests`, cap 64/chat) that extracts GitHub PR references from turn text, command output (`gh pr create/view/merge`), and tool summaries, and resolves live metadata asynchronously via bounded `gh pr view --json number,title,state,isDraft,headRefName,baseRefName,author,body,url` (or configured GitHub auth; strictly opt-in / graceful fallback to bare URL when offline or `gh` absent; 60s TTL cache, 16 KiB body cap). |
| **Overview Row** | Purple/green/grey/red status icon + `#661 title...`, count badge (`15`), collapsed to 4 rows + `See all` / `See less`, hover reveals external-link `↗` button. | Static grey `<GitBranch />` + `org/sage#661`, no count badge, no title, no collapse, no `↗` button. | Render heading `Pull requests` + count badge; color-coded PR state icon (`Open` green, `Merged` purple, `Draft` muted, `Closed` red); `#N <title>` truncated cleanly; collapse at 4 with `See all` / `See less`; hover reveals `↗` external-open icon (row click opens in-pane browser or external per setting). |
| **Left-Docked Rich Hover Card** | Hovering a PR row opens a card to the left showing: GitHub icon + `owner/repo#N` + `Merged`/`Open`/`Draft` pill + bold full title + `Branch: head → base` + `Author: @handle` + divider + ~3-line markdown body preview. | Native browser `title={pr.url}` tooltip only. | Implement lazy-loaded `PullRequestHoverCard` anchored to the left of the Overview panel (viewport-clamped, keyboard-accessible via focus/Esc) displaying all 6 fields above from the Rust PR cache. |
| **Inline Chat PR Pills** | GitHub PR URLs in assistant replies render as live compact status pills with the same hover card. | Raw underlined blue `<a href>` text links. | Enhance markdown link renderer (`src/features/chat/`) to upgrade recognized cached PR URLs into compact inline status pills (`#661 Merged`) sharing `PullRequestHoverCard`. |

### 3.3 Background Tasks — Unified List, Compact Rows & Monospace Command Hover Card

| Aspect | AGY Behavior | Sage `main` Today | Target Specification |
|---|---|---|---|
| **Single Unified Model** | One `Background Tasks` section (badge `52`) covering all async commands, workflows, and background agents. | Split across two unrelated UIs: Overview `BackgroundProcesses` (Claude `SessionSurface.activities` only) and Composer-dock `BackgroundTerminals` (Codex `TerminalsList` RPC only). Antigravity & Pi populate neither. | Unify all harness background work (Claude `task_*`, Codex `BackgroundTerminal`, Antigravity `async_task_*`, Pi background commands) into one normalized `SessionActivity` projection (`kind: "backgroundTask"`) carrying optional `command_line: Option<SafeText<2048>>` and `cwd: Option<SafeResourceLocation>`. |
| **Row Density & Inline Stop** | `>_ <label>` spans full row width; hover reveals a compact circular Stop icon (`⊗`) on the right; clicking the row opens the task output tab. | 3 bordered pills (`[Running] [Output] [Stop]`) always rendered inside 320px popover, crushing labels to ~14 chars (`OMEN Opus 5.5 ...`). | Replace always-visible pills with compact `>_ <label>` rows (running items pinned at top with subtle spinner/pulse; finished items behind `See all` at 4). Clicking the row opens `BackgroundTaskOutput` right-pane tab; hovering/focusing reveals a single compact circular Stop icon button (`aria-label="Cancel task"`). |
| **Monospace Command Hover Card** | Hovering a task row pops out a dark monospace card to the left showing the full untruncated command line. | None (native `title` only). | Add left-docked monospace `BackgroundTaskHoverCard` showing full `command_line` (plus optional `cwd` and latest `progress` line) when `command_line` is present. |

### 3.4 Subagents — Collapsible Header, Nested Hierarchy & `Show N more subagents`

| Aspect | AGY Behavior | Sage `main` Today | Target Specification |
|---|---|---|---|
| **Overview Presentation** | Collapsible header `Subagents <N>`, running pinned first, finished shown on expand (`Show <K> more subagents`), nested subagents flattened/visible, click opens right-pane tab. | Non-collapsible `Subagents <N>` (cap 4 + `"See all"`/`"Show less"`), separate `Sub-threads (N)` section, top-level only (no nested subagents). | Make header collapsible; show `Show <K> more subagents` exact remainder count; merge or nest `delegated_subthreads` cleanly under `Subagents` with harness badge; project nested subagent lineage (`parent_subagent_id`) from Rust into Overview so deeply nested workers are visible. |

### 3.5 Keeping `Progress` (Step Checklists) Alongside `Goals` Across All 4 Harnesses

**Owner Decision:** Sage's `Progress` experience (`AgentHeaderProgressPill` `• Step N of M`, `OverviewProgressSection` timeline with `Ask about step` & click-to-scroll-to-turn, live `PlanSummaryChip`, and folded `PlanChip` beside `Worked for Xs >`) is **kept as a default-ON, first-class feature** and coexists cleanly with AGY-style `Goals` — **`Goals` never replaces `Progress`**.

| Surface | Responsibility | Default Visibility | Harness Coverage Target |
|---|---|---|---|
| **`Progress` (Keep & Expand)** | Per-turn / multi-turn structured **step checklist** (`NormalizedPayload::PlanEntries`), showing `X of Y completed`, progress bar, connected timeline (`completed` / `inProgress` / `failed` / `pending`), click-to-scroll-to-turn, and hover `Ask about step`. | **ON by default** in Overview + Header pill (`Step N of M`) + folded `PlanChip`. | **All 4 harnesses:**<br>• **Claude Code**: `TodoWrite` (`crates/sage-binding-claude/src/sdk/tools.rs:242-269`) + `TaskCreate`/`TaskUpdate` (`crates/sage-binding-claude/src/sdk/bridge/task_plan.rs:40-227`) — **live today**.<br>• **Codex**: `turn/plan/updated` (`crates/sage-binding-codex/src/incoming/notifications/plan.rs:15-64`; emits `pending`, `in_progress`/`inProgress`, `completed`) — **live today**.<br>• **Antigravity**: ACP `sessionUpdate: "plan"` (`crates/sage-binding-acp/src/translator.rs:200-204`, `decode.rs:108-150`) + `update_steps` (`structural_tools.rs:241-377`) — **live today**.<br>• **Pi**: **Add default-on** via Sage's bundled `extension.mjs` `todo` tool (`sage.pi.plan.v1`) + automatic structural projection for popular third-party Pi todo extensions (§4.3). |
| **`Goals` (New in Overview)** | High-level autonomous **`/goal` objectives** (`chat_goals` SQLite history, cap 32/chat) listing active spinning goals first and completed goals behind `See all` / `See less`. Synchronized with Composer `ChatGoalControl` and bottom `ChatLiveActivityFooter`. | **ON by default** in Overview (auto-hides when chat has 0 goals). | **Claude Code** (streamed `active_goal` replay frames persisted to `chat_goals`; see §4.4 `CLD-1` regarding `observes: false`), **Codex** (`thread/goal/updated`), **Antigravity** (command-set + future ACP goal observation), **Pi** (hidden cleanly when unsupported). |

### 3.6 Running Chat & Post-Turn Activity Footer (`2 tasks running, 1 active goal`)

| Aspect | AGY Behavior | Sage `main` Today | Target Specification |
|---|---|---|---|
| **`Worked for Xs >`** | Collapsible turn summary (`Worked for 57s >`); merges adjacent work blocks; honors Appearance → Conversation Steps. | **Exact parity** in `ChatTranscriptTurnSummary` (`ChatTranscriptFooter.tsx:33-127`). | Keep existing implementation; optionally add step-count suffix parity where helpful. |
| **Bottom Live Status Line** | Quiet footer line directly below the last message / above composer: e.g. `2 tasks running, 1 active goal` or `1 subagent running` — **persists even after the main turn finishes (`Worked for 57s >`)**. Clicking a single running subagent opens it in one step. | **Completely absent.** Full-width `BackgroundProcesses` cards dump inline below transcript (Claude only); composer working glow turns off as soon as main turn ends. | Add `ChatLiveActivityFooter` anchored between the transcript bottom and composer dock whenever `runningBgTasks + runningSubagents + activeGoals > 0` (regardless of whether `activeTurn` is still streaming or already settled):<br>- Renders concise summary: e.g., `2 tasks running, 1 subagent running, 1 active goal`.<br>- Keeps subtle ambient running indicator alive while async work is running.<br>- Single running subagent click opens its right-pane tab directly in 1 click. |
| **Floating Activity Popover** | Hovering or clicking the bottom status line opens a dark floating popover (`Background Tasks` / running items) with `>_ <title>` rows, click to open output tab, and Stop control. | **Absent.** | Hovering (with 150ms intent delay + pointer bridge) or clicking `ChatLiveActivityFooter` opens a compact floating `MenuPopover` above the footer listing active Background Tasks, running Subagents, and active Goals with click-to-inspect and inline Stop. |

### 3.7 Settings & Toggles Parity (AGY vs. Sage)

| Setting / Toggle | AGY App / CLI | Sage `main` | Action Required |
|---|---|---|---|
| **Overview `⋮` Customize Sections** | Global checkmark menu on Overview (`Modified Files` & `Uploads` OFF by default). | Missing | **Add** (`overview_section_preferences` in SQLite + `⋮` menu). |
| **Toggle Overview Panel shortcut** | `Ctrl+Alt+O` / `Cmd+Option+O` (per-chat remembered). | Missing | **Add** global keybinding + persisted open state. |
| **Conversation steps (`Default` / `Verbose`)** | Settings → Appearance → Conversation Steps. | **Present** (`uiAppearance.ts:41`, `AppearanceThemeCustomizer.tsx:100-110`). | Keep (already parity). |
| **Context and quota indicator** | Settings → Appearance → Advanced Settings (**OFF by default** on personal plans). | **Present** (`showContextUsage`, **ON by default** in `uiAppearance.ts:43,71`). | Keep (already parity; default ON is intentional for developer workbench). |
| **Conversation width & Reduce motion** | Settings → Appearance / Advanced Settings. | **Present** (`uiAppearance.ts:42,44`). | Keep (already parity). |
| **Show Active Tasks below prompt** | AGY **CLI** `/config` (`settings.json`: `hideActiveItems`, ON by default per [`settings.md`](https://antigravity.google/docs/settings.md#display-and-rendering); App-side status line observed in live screenshots). | Missing (no bottom activity bar yet). | **Add** toggle `showActiveTasksFooter` (default `true`) under Appearance → Advanced Settings once `ChatLiveActivityFooter` lands. |
| **Interface Layout (`Software Engineering` vs `Knowledge Work`)** | AGY App Settings → General (personal accounts only). | Missing | **Out of scope** (Sage is a dedicated software engineering workbench; confirm with owner if ever desired). |
| **Auto-open Artifacts** | N/A (AGY opens in side panel). | **Present** (`artifact_preferences.rs:10`). | Keep. |

---

## 4. Detailed Cross-Harness Backend & Protocol Diffs (Antigravity, Codex, Pi, Claude Code)

This section documents the **exact code-level diffs, dropped frames, and remediation contracts** for each of the four harnesses in `d:\Sage`.

---

### 4.1 Antigravity (`antigravity-acp` — `crates/sage-binding-acp/`) — **Priority P0 (Largest Gap)**

#### Exact Diffs on `main` Today
1. **5 ACP `SessionUpdateKind` variants declared but completely unhandled (DROPPED):**
   - **Declared in** `crates/sage-binding-acp/src/surface.rs:24-28,43-47,71-75`:
     - `AsyncTaskSpawned` (`"async_task_spawned"`)
     - `AsyncTaskProgress` (`"async_task_progress"`)
     - `AsyncTaskStateUpdate` (`"async_task_state_update"`)
     - `SubagentSpawned` (`"subagent_spawned"`)
     - `SubagentStateUpdate` (`"subagent_state_update"`)
   - **Dropped in** `crates/sage-binding-acp/src/translator.rs:192-215`: the `match SessionUpdateKind::parse(kind)` handles only `AgentMessageChunk`, `AgentThoughtChunk`, `Plan`, `ToolCall`, `ToolCallUpdate`, `UsageUpdate`. Everything else falls to `_ => unmapped_update(self.profile, kind)`. Because `profile.rs:171` sets `vendor_updates: &[]` and `surface.rs:248-254` omits them, **all 5 become `NormalizedPayload::Unsupported`** (or `IgnoreUnprojected` in `runtime/dense.rs:79-86`).
   - **Concrete symptom:** `translator/events.rs:11-19` (`is_async_launch_ack`, called from `translator/collaboration.rs:229-232`) detects async subagent launch acknowledgements (`"Async agent launched"`, `"conversationId"` without `"report"`) and marks `agent_state = "running"`, **but completion/progress frames never update it — leaving async subagents permanently stuck `"running"` and Overview `Background tasks` permanently empty.**
2. **Zero `SessionActivity` / `ToolExecution.progress` emissions:**
   - `StandardAcpRuntime` never emits `SessionScopedEvent::Activity(...)`, so `acp_session_surfaces.activities` is always empty (`native_background_terminals: false`, `background_task_output_read: false` in `session_ops.rs:99-100`).
3. **Subagent child transcripts are prompt + final output only:**
   - `translator/collaboration.rs:149-167,241-266` emits only the initial user `Prompt` and final `rawOutput`/`content` as `ChildLiveItem`. Intermediate child tool calls, thinking, and live streaming steps are absent.
4. **`update_focus` & `session_info_update` metadata dropped:**
   - `update_steps` is structurally parsed into `PlanEntries` (`translator/structural_tools.rs:241-377`), but **`update_focus` is not recognized** and falls through as a generic `ToolCategory::Other` tool row instead of updating live focus/status text.
   - `session_info_update` (`runtime/ingress/safety.rs:71-94`) reads **only `update.title`** and absorbs all other metadata fields.
5. **Goal observation blind:**
   - `runtime/commands.rs:131` sets only `caps.goal.set = ceiling.goal_set && active.commands.has("goal")`. `observes`, `pause`, `resume`, `clear` are all `false`, so Sage cannot display active/completed Antigravity goals in Overview or the bottom status line.
6. **Compaction, MCP management & native artifacts:**
   - `native_session_compact` is advertised dynamically when `/compact` is in `available_commands`, but `StandardAcpTranslator` has no compaction notice/activity handler.
   - `session_control` is not overridden on `StandardAcpRuntime` → MCP server listing/reconnecting returns `UnsupportedCommand`.
   - Native AGY brain artifacts (`~/.gemini/antigravity/brain/<id>/*.md`) are not mirrored into `chat_artifacts` (only explicit `sage_*_artifact` MCP calls are).
7. **Swarm / Multi-Agent Board (`AGY-11`) not landed on `main`:**
   - Specified in `docs/specs/antigravity-cli-harness.md:472-508`, not yet implemented on `main`.

#### Remediation Plan for Antigravity (`antigravity-acp`)
- **ACP-1 (P0):** Handle all 5 `SessionUpdateKind` variants in `crates/sage-binding-acp/src/translator.rs` (delegating to a new submodule `translator/async_activity.rs <= 250 lines`):
  - `AsyncTaskSpawned` / `AsyncTaskProgress` / `AsyncTaskStateUpdate` → emit `AdapterEvent::Session { event: SessionScopedEvent::Activity(SessionActivity { kind: "backgroundTask", label, state, progress, command_line, stoppable }) }`, plus remember task output source when provided.
  - `SubagentSpawned` / `SubagentStateUpdate` → update `CollaborationState` (`running` → `completed`/`failed`/`cancelled`), emit updated `NormalizedPayload::Collaboration` + `ChildTurnStatus` + stoppable `SessionActivity { kind: "subagent" }` while running so async subagents settle cleanly and appear in Overview + `ChatLiveActivityFooter`.
- **ACP-2 (P1):** Add structural recognition for `update_focus` (`structural_tools.rs`) → map `rawInput.focus` into turn/session live status (`SessionActivity` or transient focus label) instead of cluttering the transcript as an opaque `ToolCategory::Other` card.
- **ACP-3 (P1):** Record live `agy acp` NDJSON fixtures for `/goal`, `invoke_subagent`, background `run_command`, `schedule`, and `/swarm` to confirm exact wire payloads of `async_task_*`, `subagent_*`, and `session_info_update` (and file upstream ACP feature requests where `agy acp` does not yet emit goal state or nested child tool events over stdio).
- **ACP-4 (P2):** Implement `AGY-11` bounded `MultiAgentBoardSource` (per `antigravity-cli-harness.md:485-508`) for `/swarm` visibility if owner approves the opt-in JSON/JSONL reader.

---

### 4.2 Codex (`codex` — `crates/sage-binding-codex/`) — **Priority P1 (Split & Filtered)**

#### Exact Diffs on `main` Today
1. **Background Terminals split away from Overview `Background tasks`:**
   - Codex exposes background commands via on-demand RPCs `TerminalsList` / `TerminalsStop` / `TerminalsStopAll` (`crates/sage-binding-codex/src/request/background_terminals.rs:9-27`, `incoming/background_terminals.rs:14-58`) -> `native_background_terminals: true` (`degrade.rs:54`).
   - **Diff:** These render ONLY in the Composer-dock `<details>` (`BackgroundTerminals.tsx`) and are **polled only on mount / runtime change / turn end / stop** — they **never populate Overview `Background tasks` (`SessionSurface.activities`)** and **never feed a unified live footer**.
2. **Child-thread transcript whitelists only 5 item types (DROPS others):**
   - `crates/sage-binding-codex/src/incoming/notifications/child_thread.rs:47-52` projects ONLY `commandExecution`, `fileChange`, `reasoning`, `agentMessage`, `userMessage`.
   - **Dropped as `IgnoredLate`:** `mcpToolCall`, `webSearch`, `collabAgentToolCall` (nested subagents!), `plan`, `imageView` inside child threads.
3. **Subagents not stoppable & capability flags under-advertised:**
   - `degrade.rs:47-49` sets `child_conversation_projection: false` and `collaboration_event_projection: false` even though `collabAgentToolCall`/`subAgentActivity` are projected into `Collaboration` + `acp_child_thread_*`.
   - Running Codex child agents are tracked in `acp_child_thread_states`, not mirrored into `SessionActivity`, and cannot be cancelled via `StopActivity`.
4. **Goal asymmetry (`set: false`):**
   - `state/capabilities.rs:69-78` advertises `GoalCapabilities { observes: true, pause: true, clear: true, set: false, resume: false }`. Users can observe/pause/clear an existing Codex goal via RPC (`GoalGet`, `GoalPause`, `GoalClear`), but cannot set or resume one from Sage's Goal UI.
5. **Explicitly ignored / discarded live metadata:**
   - `incoming/notifications.rs:82-105`: `thread/status/changed` (`idle` / `notLoaded` / `active`, including `activeFlags`) is validated and then discarded as `IgnoredLate`.
   - `incoming/notifications/hooks.rs:156-163,197-200`: `startedAt`, `completedAt`, `durationMs` are validated and discarded; hook entries with `kind == "context"` are skipped.
   - `incoming/notifications.rs:319-322`: wildcard `other => { record_unprojected(other); Ok(IngressDisposition::IgnoredLate) }`.
   - `request.rs:28`: explicitly opts out of `turn/diff/updated` and `item/fileChange/outputDelta`.
6. **Hardcoded Codex UI copy leak:**
   - `src/features/chat/composerNativeRows.tsx:132` and `ImportSessionDialog.tsx:75,97,135` hardcode `"Open a Codex CLI session"` even though gated on generic `capabilities.nativeSessionImport`.

#### Remediation Plan for Codex (`codex`)
- **CDX-1 (P1):** Mirror active Codex `BackgroundTerminal { handle, command, cwd }` snapshots into the unified Overview `Background tasks` & `ChatLiveActivityFooter` projection (carrying `command` for the monospace hover card, `Output` via `OutputSource::CommandItem`, and per-row `Stop` via `TerminalsStop`). Keep live refresh while terminals are running (bounded interval or `thread/status/changed` trigger).
- **CDX-2 (P1):** Expand `crates/sage-binding-codex/src/incoming/notifications/child_thread.rs:47-52` to project `mcpToolCall`, `webSearch`, `plan`, `imageView`, and nested `collabAgentToolCall` (linking nested subagent keys so Overview flattens nested Codex subagents).
- **CDX-3 (P1):** Project active `acp_child_thread_states` into `ChatLiveActivityFooter` (`N subagents running`), and fix `ImportSessionDialog.tsx` / `composerNativeRows.tsx` to derive the harness name dynamically instead of hardcoding `"Codex CLI"`.
- **CDX-4 (P2):** Persist Codex goal transitions (`thread/goal/updated` / `thread/goal/cleared`) into `chat_goals` so completed Codex goals appear in Overview `Goals`. Evaluate `thread/status/changed` `activeFlags` for post-turn async work detection.

---

### 4.3 Pi (`pi-rpc` — `crates/sage-binding-pi/`) — **Priority P1 for Default-On Todo/Progress; P2 for Delegation**

#### Exact Diffs on `main` Today
1. **No Plans / Todo Checklist (`Overview → Progress`):**
   - Core Pi (`@mariozechner/pi-coding-agent` / `pi-mono`) is intentionally minimal (its core built-in write/exec surface is `read`, `write`, `edit`, `bash`, and Sage's Pi bridge at `extension.mjs:161-162` also lets Pi's built-in read-only `grep`, `find`, and `ls` tools pass through) and pushes todo/plan checklists into Pi's extension ecosystem (canonical reference: `pi-mono/packages/coding-agent/examples/extensions/todo.ts`, plus community packages like `pi9/todo`, `diegopetrucci/pi-todo`, `rpiv-todo`).
   - Because `crates/sage-binding-pi` has zero `PlanEntries` translator and `crates/sage-binding-pi/src/bridge/extension.mjs` registers only `read`/`write`/`edit`/`bash` + `sage_*_artifact` tools, Pi currently shows **no `Progress` checklist**, **no `Step N of M` header pill**, and **no `PlanChip`** (`docs/harness-render-contract.md:100` marks Pi `n/a: no plan tool`).
2. **No Subagents or Cross-Harness Delegation:**
   - Native Pi RPC has no subagent tool/protocol (`capabilities.rs:34-39` all `false`).
   - Unlike Claude, Codex, and Antigravity, Pi does **not** mount generic MCP servers (`mcp.wire()` is not injected), so Pi also lacks Sage's `sage-agents` cross-harness delegation (`Sub-threads`).
3. **No Background Tasks / Terminals:**
   - `native_background_terminals: false`, `background_task_output_read: false` (`capabilities.rs:30-31`).
   - `translator/events.rs:69-72` absorbs `bash_execution_update`, `turn_start`, `turn_end`, `summarization_retry_*`.
   - Pi's `SessionSurface.activities` only ever contains `retry` (stoppable via `abort_retry`) and `compaction`.
4. **No Goals, No Account Quota Windows, and No MCP Management:**
   - `GoalCapabilities::default()` (all `false`); `get_session_stats` provides session spend (`TurnSpend`) without quota windows; all `SessionControl::*Mcp*` commands return `UnsupportedCommand` (`runtime/support/native.rs:58-63`).
5. **Absorbed events & unique strength:**
   - `session_info_changed` reads only `name` (`events.rs:31-36`); `queue_update` and `entry_appended` return `LateIgnored`.
   - **Unique strength:** Pi is the **only** harness populating `SessionScopedEvent::Chrome(SessionChrome)` (`statuses[8]`, `widgets[4]`, `editor_text`, `subtitle` via `extension_ui_request`, parsed in `crates/sage-binding-pi/src/chrome.rs:71-125`), rendered in `ComposerChrome.tsx`.

#### Remediation Plan for Pi (`pi-rpc`)
- **PI-1 (P1 — Default-On Todo/Progress in Sage's Bundled Pi Bridge + Third-Party Extension Interop):**
  Deliver **zero-setup, default-on `Progress` parity** for every Pi chat without adding any new bundled resource (`extension.mjs` is already the sole pinned resource in `scripts/package-resource-policy.mjs`) and without clashing with user-installed Pi extensions:
  1. **Layer A — Built-In Default-On `todo` Tool (`crates/sage-binding-pi/src/bridge/extension.mjs`):**
     - Inside `pi.on("session_start", ...)` (which already uses `register()` at lines `187-199` to yield cleanly whenever a user-installed extension owns a tool name!), register a state-only **`todo`** tool **enabled by default** (no permission prompt needed — add `"todo"` to the Sage-owned bridge allowlist at `extension.mjs:158`, since it has zero filesystem/shell side effects).
     - Schema supports both Pi's canonical `examples/extensions/todo.ts` incremental actions (`action: "list" | "add" | "toggle" | "update" | "clear"`, `text`, `id`, `status`) **and** full-list batch replacement (`action: "set"`, `todos: [{ label|text, status: "pending"|"in_progress"|"completed"|"failed"|"skipped" }]`) so any model driving Pi can manage multi-step plans naturally in 1 call.
     - On every mutation (and on `session_start` / branch switch reconstruction from session history), emit the bounded checklist (max `128` entries, `512` chars/label) via Sage's existing trusted status channel:
       `ctx.ui.setStatus("sage.pi.plan.v1", JSON.stringify({ version: 1, entries }))`
       (the exact same internal channel used by `sage.pi.ready.v1`, `sage.pi.model.v1`, and `sage.pi.user.v1`).
     - Register a companion `/todos` command (`pi.registerCommand("todos", ...)`) for human inspection, mirroring `examples/extensions/todo.ts`.
  2. **Layer B — Automatic Interop with Famous External Pi Todo Extensions (`crates/sage-binding-pi/src/translator/plan.rs`, new `<= 220` lines):**
     - Handle `sage.pi.plan.v1` internal status frames in `crates/sage-binding-pi/src/runtime/support/bridge_ready.rs:47-72` (right alongside `sage.pi.ready.v1`, `sage.pi.model.v1`, and `sage.pi.user.v1`, keeping `"sage.pi.plan.v1"` out of user-visible `SessionChrome.statuses`) → emit `NormalizedPayload::PlanEntries { entries }` under stable turn item id `"sage:turn-plan"`.
     - **Also structurally intercept** `tool_execution_end` events from user-installed third-party Pi todo extensions (when `extension.mjs`'s `register()` yielded to an external extension like `examples/extensions/todo.ts`, `pi9/todo`, `diegopetrucci/pi-todo`, `rpiv-todo`, or `TodoWrite`/`update_steps`):
       - Inspect `result.details.todos` (canonical `todo.ts` shape: `[{ id, text, done }]` or `[{ label|content|text, status|state|done }]`) and fallback `args.todos` / `args.steps`.
       - Normalize `done: true` → `Completed`, `done: false` → `Pending`, and string statuses (`in_progress`/`inProgress`, `completed`/`done`, `failed`, `skipped`, `pending`) into `NormalizedPayload::PlanEntries { entries }`.
     - Close open `"sage:turn-plan"` cleanly on `agent_end` / turn terminal; update `docs/harness-render-contract.md` and `harnessRenderParity.fixture.json` so Pi moves from `n/a` to **`maps`** for Plan/Todo!
- **PI-2 (P2 — Honest UX for Unsupported Native Features):** Keep unavailable native features (native subagents, native goals, account quota windows, MCP management) cleanly hidden via `CapabilitySnapshotV1` (zero fake UI).
- **PI-3 (P2 — Optional Cross-Harness Delegation Bridge):** Optionally extend `extension.mjs` (owner sign-off) to expose `sage_agents` delegation tools so Pi chats can spawn cross-harness `Sub-threads` visible in Overview `Subagents` & `ChatLiveActivityFooter`, and surface Pi `SessionChrome.statuses` alongside `ChatLiveActivityFooter`.

---

### 4.4 Claude Code (`claude-code-sdk` — `crates/sage-binding-claude/`) — **Priority P1 (Targeted Enhancements + Goal Observation Seam)**

#### Exact Diffs on `main` Today
1. **Goal observation capability (`observes: false` — intentional design seam to revisit, NOT a bug):**
   - `crates/sage-binding-claude/src/sdk/bridge/goal.rs:44-92` parses passive inbound `type: "active_goal"` replay frames into `GoalSnapshot` (with `iterations`, `set_at`, `tokens_at_start`, `last_reason`), while `goal_capabilities()` at `sdk/bridge/goal.rs:17-22` **deliberately** sets `observes: false` — explicitly asserted in `crates/sage-binding-claude/src/sdk/runtime_tests.rs:1436` because Claude has no on-demand `GoalGet` RPC (initial state starts `GoalState::Unavailable`, line `1454`).
   - Frontend `ChatGoalControl.tsx:110,122,156` branches on `capabilities.observes === false` to offer an explicit `+` menu `Clear` action and suppress a misleading `"No goal"` disclosure before any replay arrives. Changing `observes` blindly would break that UI contract.
2. **Missing full command line on `SessionActivity` for hover cards:**
   - `crates/sage-binding-claude/src/sdk/bridge/tasks.rs:82-130` maps `task_started` / `task_progress` / `task_updated` / `task_notification` into `SessionActivity { label, state, progress, stoppable }`, and keeps `output_file` in `background_output::REGISTRY`, but does not retain the raw command line (`command_line`) needed for AGY's monospace hover popover.
3. **Nested subagent drops:**
   - `crates/sage-binding-claude/src/sdk/bridge/subagents.rs:81-139` handles only nested `assistant` (`text` + `tool_use`) and `user` (`tool_result`); nested `stream_event`, `thinking`, `tool_progress`, `system`, and `server_tool_use` hit `_ => {}`.
4. **Silent drops & native artifacts:**
   - Top-level unknown SDK types (`sdk/bridge/inbound.rs:47`) and unknown `system` subtypes (`sdk/bridge/notices.rs:171`) drop silently (`_ => {}`).
   - Tasks with `ambient: true` or `skip_transcript: true`, and orphan `task_notification` frames for unseen `task_id`, drop silently (`sdk/bridge/tasks.rs:38-40,51`).
   - Native `.claude/plans/` files are not ingested into `chat_artifacts`.

#### Remediation Plan for Claude Code (`claude-code-sdk`)
- **CLD-1 (P1 — Design Decision + Goal History Persistence):** Keep `observes: false` semantics for on-demand `GoalGet` (preserving `runtime_tests.rs:1436` and `ChatGoalControl.tsx:110,122,156`), while persisting every passively received `active_goal` replay snapshot from `sdk/bridge/goal.rs:44-92` into `chat_goals` so Overview `Goals` and `ChatLiveActivityFooter` show Claude's active & completed goals accurately without breaking unobserved initial composer state.
- **CLD-2 (P1):** Extract `command` / `description` from `task_started` payloads in `crates/sage-binding-claude/src/sdk/bridge/tasks.rs` into normalized `SessionActivity.command_line` (sanitized, bounded <= 2048 chars) to power the monospace Background Task hover card.
- **CLD-3 (P2):** Project nested subagent `thinking` and `tool_progress` frames in `crates/sage-binding-claude/src/sdk/bridge/subagents.rs:81-139` into `ChildLiveItem` so `SubagentSurface` matches parent-turn richness.

---

## 5. Data Contracts, SQLite Schema & Policy Compliance

### 5.1 Protocol / DTO Additions (`crates/sage-acp-protocol`)
1. `SessionActivity` (`intent/session_event.rs`):
   - Add optional `pub command_line: Option<SafeText<2048>>` (redacted via existing secret sanitizer, omitted when `None`).
2. `ChatPullRequest` (new bounded DTO, max 64/chat):
   - `number: u64`, `repo: SafeText<128>`, `url: SafeText<512>`, `title: Option<SafeText<256>>`, `state: PullRequestState` (`Open | Merged | Draft | Closed | Unknown`), `head_ref: Option<SafeText<128>>`, `base_ref: Option<SafeText<128>>`, `author: Option<SafeText<64>>`, `body_preview: Option<SafeText<512>>`, `fetched_at_ms: Option<i64>`.
3. `ChatGoalRecord` (bounded history, max 32/chat):
   - `id: SafeText<64>`, `objective: SafeText<512>`, `status: GoalStatus`, `iterations: u32`, `created_at_ms: i64`, `completed_at_ms: Option<i64>`, `last_reason: Option<SafeText<256>>`.

### 5.2 SQLite Migrations (Additive, Strict Bounds)
1. `chat_goals` (in ACP store): durable active + completed goal history per `chat_id` (max 32 rows/chat, FIFO prune on insert).
2. `chat_pull_requests` (in ACP store): cached PR references + metadata per `chat_id` (max 64 rows/chat).
3. `overview_section_preferences` (in `sage-workbench-store/src/settings_store/overview_section_preferences.rs`): global section visibility booleans matching §3.1 (**default ON:** `progress`, `pull_requests`, `subagents`, `background_tasks`, `goals`, `artifacts`, `changed_files`; **default OFF:** `outputs`, `sources`, `session_details`, `uploads`) + `show_active_tasks_footer` (default `true`).
4. `agent_overview_state` (in `sage-workbench-store/src/settings_store/`): per-chat docked-open bit (`LRU` cap 128 chats).

### 5.3 Policy & Bundle Budget Guardrails
- **400-line module budget (`scripts/check-policy.mjs`):** Extract new Overview UI into focused lazy modules (`OverviewCustomizeMenu.tsx`, `PullRequestHoverCard.tsx`, `BackgroundTaskHoverCard.tsx`, `OverviewGoalsSection.tsx`, `ChatLiveActivityFooter.tsx`), each `<= 300` non-comment lines.
- **Bundle budget (`docs/performance/budgets.json:196-200`):** `AgentResourcesPopover.tsx` has a **`7,400 B` JS gzip cap** (measured `7,032 B`, **~368 B headroom**) and **`1,600 B` CSS gzip cap** (measured `1,418 B`, **~182 B headroom**). Keep hover cards and Customize Sections behind `lazyParts` chunks so `initial`, `agentOneChat`, and `AgentResourcesPopover` stay strictly within budget.
- **Zero harness-name branches in `src/`:** All UI surfaces read normalized `AcpChatPage`, `SessionSurface`, `ChatPullRequest[]`, `ChatGoalRecord[]`, and `CapabilitySnapshotV1`.
- **No generic shell/fs IPC:** PR metadata resolution runs strictly inside a dedicated reviewed Rust module (`gh pr view` with fixed argv, no shell interpolation, 5s timeout, 32 KiB stdout cap, `reviewedSpawnModules` entry).

---

## 6. Sequenced Implementation Roadmap

| Ticket | Scope | Exact Files / Crates | Priority | Labels |
|---|---|---|---|---|
| **OV-01** | **Antigravity ACP async tasks & subagents (`surface.rs` → `translator.rs`)** | `crates/sage-binding-acp/src/{translator.rs,translator/async_activity.rs,translator/collaboration.rs,runtime/ingress/safety.rs}` | **P0** | `status:ready`, `needs-real-app-test` |
| **OV-02** | **Add `command_line` to `SessionActivity` (Claude `task_started`) + Persist Passive Claude `active_goal` History** | `crates/sage-acp-protocol/src/intent/session_event.rs`, `crates/sage-binding-claude/src/sdk/bridge/{goal.rs,tasks.rs}`, `src/services/acpSessionSurface.ts` | **P1** | `status:ready` |
| **OV-03** | **Bottom Live Activity Footer (`N tasks running, M subagents, K active goals`) + Floating Popover** | `src/features/chat/ChatLiveActivityFooter.tsx` (new), `src/features/chat/ChatLiveActivityPopover.tsx` (new), `src/features/chat/ChatSurface.tsx`, `src/features/chat/ChatComposerRegion.tsx` | **P0** | `status:ready`, `needs-real-app-test` |
| **OV-04** | **Overview Persistent/Docked Panel (`Ctrl+Alt+O`), Collapsible Headers & `⋮` Customize Sections** | `crates/sage-workbench-store/src/settings_store/overview_section_preferences.rs` (new), `src/workbench/{AgentResourcesPopover.tsx,OverviewCustomizeMenu.tsx,AgentTaskHeader.tsx,OverviewQuickNav.tsx}` | **P1** | `status:ready`, `needs-real-app-test` |
| **OV-05** | **Background Tasks Row Redesign (`>_` row + hover Stop + Monospace Command Hover Card) + Codex Terminal Unification** | `crates/sage-binding-codex/src/incoming/background_terminals.rs`, `src/features/chat/acp/SessionSurfacePanel.tsx`, `src/workbench/BackgroundTaskHoverCard.tsx` (new) | **P1** | `status:ready`, `needs-real-app-test` |
| **OV-06** | **Overview `Goals` Section + SQLite Goal History (`chat_goals`)** | `crates/sage-acp-store/migrations/`, `crates/sage-acp-store/src/store/goals.rs` (new), `src/workbench/OverviewGoalsSection.tsx` (new) | **P1** | `status:ready` |
| **OV-07** | **Rich Pull Requests Backend (`gh` cache) + Overview PR Rows (`See all`, `↗`, status icons) + PR Hover Card + Inline Chat Pills** | `crates/sage-acp-service/src/pull_requests.rs` (new, `reviewedSpawnModules`), `src/workbench/PullRequestHoverCard.tsx` (new), `src/workbench/AgentResourcesPopover.tsx`, `src/features/chat/` | **P1** | `status:ready`, `needs-real-app-test` |
| **OV-08** | **Codex Child Transcript Expansion (`mcpToolCall`, `webSearch`, `plan`, nested `collabAgentToolCall`) & Dynamic Session-Import Label** | `crates/sage-binding-codex/src/incoming/notifications/child_thread.rs`, `src/features/chat/{composerNativeRows.tsx,ImportSessionDialog.tsx}` | **P1** | `status:ready` |
| **OV-09** | **Pi Default-On `todo` / `Progress` Bridge + External Pi Todo Extension Interop (`todo.ts` / community `todo`)** | `crates/sage-binding-pi/src/bridge/extension.mjs`, `crates/sage-binding-pi/src/runtime/support/bridge_ready.rs`, `crates/sage-binding-pi/src/translator/plan.rs` (new), `docs/harness-render-contract.md`, `src/features/chat/acp/harnessRenderParity.fixture.json` | **P1** | `status:ready`, `needs-real-app-test` |
| **OV-10** | **Antigravity `update_focus` + `session_info_update` + Claude Nested Thinking/Progress** | `crates/sage-binding-acp/src/translator/structural_tools.rs`, `crates/sage-binding-claude/src/sdk/bridge/subagents.rs` | **P2** | `status:ready` |
| **OV-11** | **Pi Optional Cross-Harness Delegation Bridge (`sage-agents` tools in `extension.mjs`)** | `crates/sage-binding-pi/src/bridge/extension.mjs`, `crates/sage-binding-pi/src/runtime/support/` | **P2** | `needs-owner` |

---

## 7. Verification & Acceptance Gates

Before marking any ticket above ready:
1. **Frontend & Policy Gates:**
   ```powershell
   npm run check
   npm run test:web-bundle
   ```
2. **Rust Workspace Gates:**
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. **Interactive Real-Backend Desktop Verification (`AGENTS.md` mandatory):**
   - Run `npm run dev -- --port 1420` (and `sage.exe` for `needs-real-app-test` tickets).
   - Verify across **Claude Code**, **Codex**, **Pi**, and **Antigravity (`agy acp`)** in **Dark** and **Light** themes at desktop (`1440px+`) and narrow widths:
     - Overview docked vs overlay mode, `Ctrl+Alt+O`, `⋮` Customize Sections persistence across restarts, and collapsible headers.
     - Hovering a PR row reveals the left-docked Rich PR Hover Card + `↗` external button without viewport clipping; clicking `See all`/`See less` toggles cleanly.
     - Hovering a Background Task row reveals the left-docked monospace command hover card + circular Stop icon; clicking opens live output in the right pane.
     - After a turn completes (`Worked for Xs >`) while background tasks / subagents / goals remain active, `ChatLiveActivityFooter` stays visible with accurate counts and opens its floating popover on hover/click.
     - Antigravity async subagents and background tasks transition live from `running` → `completed`/`cancelled` (never stuck `"running"`).
     - `Progress` (`AgentHeaderProgressPill` `Step N of M`, `OverviewProgressSection` timeline + `Ask about step`, and folded `PlanChip`) renders identically across **all 4 harnesses**: Claude Code (`TodoWrite`/`TaskCreate`), Codex (`turn/plan/updated`), Antigravity (ACP `plan`/`update_steps`), and **Pi** (both default-on built-in `todo` bridge tool with zero setup AND with an external `todo.ts` Pi extension installed, verifying non-collision).
