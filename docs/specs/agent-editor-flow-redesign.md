# Sage Agent <-> Editor Flow Redesign & Unified Workbench Specification

| Metadata | Value |
|---|---|
| **Status** | Ready for Implementation (Handoff Spec) |
| **Target Codebase** | `d:\Sage` (`sage` Tauri + React/TypeScript + Rust/SQLite desktop workbench) |
| **Critique Baseline** | `D:\Sage\.impeccable\critique\2026-12-04T15-58-29Z__src-workbench-workbench-tsx.md` — **21/40 (Acceptable)** (`4 P0`, `7 P1`, `6 P2`, `1 P3`) |
| **Target Design Health Score** | **34+/40 (Strong)** — `0 P0`, `0 P1`, `0` Impeccable detector true positives |
| **Owner Decision 1 — Mental Model** | **Direction 1: "Peek in Agent, Work in Editor"** — in-chat file/diff clicks stay in Agent's right pane (`Files & preview`); every explicit `Open in Editor` action transitions through one unified review bridge preserving return anchor, right-pane state, and companion chat access |
| **Owner Decision 2 — 2-Chat Split** | **Explicit-User-Only Persistent 2-Chat Split** — strictly user-triggered (never automatic), max 2 same-project persistent Chats side-by-side, durably persisted per project in SQLite, cleanly separated from temporary contextual `"Ask about selection"` Q&A |
| **Owner Decision 3 — Visual System** | **One Authored Workbench, Two Densities** — unified mineral-sage visual grammar across **Sage Dark** and **Sage Light** themes with live CodeMirror + xterm.js synchronization and unified searchable Settings |
| **Open Owner Decisions** | 1. **`Problems` tool rail (`F13`)**: Default plan updates `AGENTS.md` to defer `Problems` until a real diagnostics producer (LSP/linter) lands (preserving `RightSidebar.test.tsx`); bounded contingency spec included in Workstream E if required earlier.<br>2. **Optional `"Promote to Chat"` on temporary Selection Q&A (`F9`)**: Deferred to Phase 6 optional follow-up (requires dedicated Rust SQLite migration command). |

---

## 1. Executive Summary & Product North Star

### 1.1 The Problem: The Two-App Seam

Live desktop inspection of `sage.exe` (`1872×1080`) revealed strong engineering foundations (Rust/SQLite durable truth, Harness-first picker, Explorer auto-follow, dockable/floating/pill `EditorChatPopover`) undermined by a **"Two-App Seam"**:
- Agent mode and Editor mode look and behave like two separate products bolted beneath one shifting TitleBar (`Toggle Left Sidebar` teleports ~1,520px; `[Agent | Editor]` moves ~36px under the cursor).
- Five Agent->File/Diff click paths produce three contradictory mode and review outcomes.
- Opening a File tab during Editor review makes `EditorDiffReviewBar` and `Back to Agent` vanish, closing `EditorChatPopover` strands the user with no reopen button, Diff tabs duplicate `Chat` buttons and show `"0 files"` on unrelated diffs, `SourceControlScopeBar`'s `X` destroys the entire review session, and `Back to Agent` silently collapses Agent's right pane.
- Critical Windows UIA and keyboard accessibility breaks block `[Agent | Editor]` activation (`2×1px` hidden radio inputs), obscure 1px 68% focus rings, expose `menubutton` roles on the activity rail, and hijack TabStrip keyboard navigation on `Settings`.
- Agent's right pane stacks 5 header rows (~165px) on Files and 15–17 toolbar controls on Changes, while the bounded 2-chat split is hidden behind a disabled `Side chat` tile and Settings is split across a searchless Agent modal and an unbounded 1,540px Editor tab.

### 1.2 Direction 1 North Star ("Peek in Agent, Work in Editor")

1. **Agent Mode** is for **orchestration, conversation, and rapid verification**:
   - Left rail + sidebar own project and persistent Chat navigation (including inline `Archived chats` and one consolidated `Harnesses & Host` telemetry trigger).
   - Center owns **1 Chat** by default, or **2 persistent same-project Chats side by side** ONLY when the user explicitly triggers a split (`Open to the side`, header split picker, or `Ctrl+\` / `Cmd+\`).
   - Right pane (**`Files & preview`**) is a razor-sharp **Quick Peek** surface (`<= 71px` vertical chrome: 35px tab strip + single 36px bar) with a direct 1-click **`Open in Editor`** bridge on every File, Diff, and Changes view.
2. **Editor Mode** is for **focused code editing, multi-file diff review, and Git/search work**:
   - Left tool rail + single File / Diff / Settings tab strip (with trailing overflow picker for 20–40+ tabs and `(Diff)` / basename disambiguation).
   - Entering Editor from Agent activates a **tab-independent `EditorReviewSession`**: a slim persistent review bar stays visible across File, Diff, Settings, and Welcome tabs with an always-reachable `Back to Agent` button and non-duplicated companion `EditorChatPopover` (floating / docked / minimized pill / closed-and-recoverable).
3. **One Workbench, Two Densities**:
   - Identical TitleBar anchors (`Toggle Left Sidebar` pinned at `left: 8px`; `[Agent | Editor]` pinned at `right: 8px`), global shortcuts (`Ctrl+Shift+E` mode toggle, `Ctrl+Shift+P` Command Palette, `Ctrl+P` Quick Open), unified searchable Settings (mode-appropriate modal vs Editor tab hosts sharing one body), and one mineral-sage **Sage Dark / Sage Light** token system.

### 1.3 Non-Negotiable Product Invariants (`AGENTS.md` & `CONTEXT.md`)

Every phase and PR implementing this spec MUST preserve:
- **Chat is a workbench tab.** Agent mode allows at most **2** side-by-side visible Chats, **never opened automatically**.
- **Editor mode keeps one File / Diff / Settings tab strip and zero automatic splits.** `Settings` is the only non-resource tab admitted to this strip; no `review` tab kind is admitted to `workbench_tabs`.
- **TitleBar owns the two-mode `[Agent | Editor]` toggle (D0).**
- **Rust and SQLite own durable truth** (`ui_appearance.theme`, `agent_chat_splits`); the WebView owns disposable rendering state only.
- **Heavy inactive views unmount or sleep** (`AgentChatRuntime`, `Activity`, narrow split degradation).
- **Strict bounds everywhere:** Workspace/Git walks <= 200k files; WebView lists capped (Explorer 500, Search 500, Git changes 300, Review files 300, Archived view 50/page, Recent files 5, Split picker 12, `agent_chat_splits` 32 projects LRU).
- **Terminology (`CONTEXT.md`):** Always use **Project**, **Resource**, **Chat** (never *Conversation*, *Thread*, or *Session* in user-facing copy), **Turn**, **Harness**, **Agent mode** (never *Agents*), and **Files & preview** (unified right-pane name).
- **Module & Policy Discipline:** Production modules ordinarily `< 400` non-comment lines; zero new npm/Cargo dependencies; no generic shell/fs IPC; Tauri CSP untouched; tests fake **only** the native IPC edge (never mock Sage's own modules); every user-visible change verified live in the real desktop app (`sage.exe`) at desktop and narrow widths in Dark and Light themes.

---

## 2. End-to-End User Flows & State Machines

### 2.1 Flow 1: Peek in Agent -> Open in Editor -> Review Loop -> Back to Agent

```mermaid
stateDiagram-v2
    [*] --> AgentSingle: Startup (default)

    state AgentMode {
        [*] --> RightPaneCollapsed
        RightPaneCollapsed --> RightPaneExpanded: Click in-chat file/diff/Changes (peek)\nor TitleBar toggle
        RightPaneExpanded --> RightPaneCollapsed: TitleBar toggle / Escape overlay
    }

    AgentMode --> EditorNeutral: TitleBar "Editor" / Ctrl+Shift+E /\nGlobal Quick Open (Ctrl+P)
    AgentMode --> EditorReviewActive: openAgentInEditor()\n[snapshots focused chat scroll + rightPane {expanded, maximized}]

    state EditorReviewActive {
        [*] --> PopoverFloating: origin = changes OR artifact(diff)\n(or lastExpanded=floating/docked)
        [*] --> PopoverPill: origin = artifact(file) OR folder\n(preserves docked if same chat already docked)
        PopoverFloating --> PopoverDocked: Click Dock button
        PopoverDocked --> PopoverFloating: Click Float card (PictureInPicture2)
        PopoverFloating --> PopoverPill: Click Minimize (-) or press Escape
        PopoverDocked --> PopoverPill: Click Minimize (-) or press Escape
        PopoverPill --> PopoverFloating: Click Pill (lastExpanded=floating)
        PopoverPill --> PopoverDocked: Click Dock on Pill / Click Pill (lastExpanded=docked)
        PopoverFloating --> PopoverClosed: Click Close (X)
        PopoverDocked --> PopoverClosed: Click Close (X)
        PopoverPill --> PopoverClosed: Click Close (X) on Pill
        PopoverClosed --> PopoverFloating: Review Bar "Show Chat" (lastExpanded=floating)
        PopoverClosed --> PopoverDocked: Review Bar "Show Chat" (lastExpanded=docked)
    }

    EditorReviewActive --> EditorReviewActive: Switch File / Diff / Settings / Welcome tab\n(EditorDiffReviewBar stays visible!)
    EditorReviewActive --> EditorReviewActive: SourceControlScopeBar "X"\n(ONLY sets scope="allGit"; session & popover survive!)
    EditorReviewActive --> EditorNeutral: Project switch / Project close\n(clears review session)
    EditorReviewActive --> AgentMode: "Back to Agent" / TitleBar "Agent" / Ctrl+Shift+E\n[returnToAgentMode(): pins chat, clears session,\nrestores scrollTop + rightPane + 2-chat split]
    EditorNeutral --> AgentMode: TitleBar "Agent" / Ctrl+Shift+E\n[returnToAgentMode() if anchor present]
```

#### Step-by-Step Transition Table (Direction 1 Contract)

| Step | User Action | Mode Before -> After | Right Pane / Editor Tab | `EditorReviewSession` | Return Anchor |
|---|---|---|---|---|---|
| 1 | Click file link / tool file / Overview diff in Agent | Agent -> **Agent** | Expands `Files & preview` (`pinSeq++`), shows read-only peek tab | Unchanged (`null`) | Unchanged |
| 2 | Click `Open in Editor` on `Changes`, `AgentArtifactHeader` (File or Diff), or `TurnEditSummary` | Agent -> **Editor** | Activates shared File or Diff tab; Diff focuses SCM, File reveals Explorer | Created (`floating`/`docked` for Diff/Changes; `pill` for File/Folder) | Captures `{ projectId, chatId: focusedId, scrollTop, pauseFollow, agentArtifactExpanded, agentArtifactMaximized }` |
| 3 | Click a File tab while reviewing in Editor | Editor -> **Editor** | Activates File tab; `EditorDiffReviewBar` stays visible | Active (`Editing reviewed file · i of N` or `Chat review active · N files`) | Preserved |
| 4 | Click in-chat file link inside `EditorChatPopover` | Editor -> **Editor** | Opens/activates File tab in Editor tab strip | Active (updates `activePath` if in review set) | Preserved |
| 5 | Click `X` in `SourceControlScopeBar` | Editor -> **Editor** | SCM shows all Git changes | **Survives** (`scope` set to `"allGit"` ONLY; popover & bar untouched) | Preserved |
| 6 | Minimize (`-` / `Escape`) or Close (`X`) `EditorChatPopover` | Editor -> **Editor** | Minimized -> Pill shows truncated chat title (bar hides `Chat` button); Closed -> bar shows `Show Chat` | Active (`popoverMode: "pill"` or `"closed"`) | Preserved |
| 7 | Click `Back to Agent` / TitleBar `Agent` / `Ctrl+Shift+E` | Editor -> **Agent** | Pins target chat BEFORE clearing popover; restores `agentArtifactExpanded`/`Maximized`, `scrollTop`, and active 2-chat split | Cleared cleanly | Consumed (wake-pass guard prevents auto-collapse) |

---

### 2.2 Flow 2: Explicit-User-Only Persistent 2-Chat Split Resolution (`F9`)

```mermaid
flowchart TD
    Start["AgentChatPanes render"] --> Draft{"draftOpened?"}
    Draft -- Yes --> DraftView["Single-pane NewChatDraftSurface\n(persisted pair kept dormant until new chat sent)"]
    Draft -- No --> Ephemeral{"Active ephemeral side-* Q&A\n(useSideChatState.sides + pairedId)\nwith both IDs live?"}
    Ephemeral -- Yes --> SidePair["Pair = [parentChatId, sideChatId]\nkind = 'selection' (43/57)\nBadge: Temporary"]
    Ephemeral -- No --> Sub{"Explicitly paired sub-* subthread\n(useSideChatState.pairedSub)\nwith both IDs live?"}
    Sub -- Yes --> SubPair["Pair = [parentChatId, subId]\nkind = 'subthread' (43/57)"]
    Sub -- No --> Persist{"useAgentChatSplitStore.persistentPair\nfor project.id with BOTH IDs live in chatIds\n& primary !== secondary?"}
    Persist -- Yes --> PersistentPair["Pair = [primaryChatId, secondaryChatId]\nkind = 'persistent' (splitPercent 30..70)"]
    Persist -- No --> Single["Single pane [focusedId]"]

    SidePair --> WidthCheck{"!compact && panesWidth >= 860px?"}
    SubPair --> WidthCheck
    PersistentPair --> WidthCheck
    WidthCheck -- Yes --> Render2["displayedIds = [leftId, rightId]\n2 symmetric panes + AgentChatSplitter\nRight pane follows focusedId"]
    WidthCheck -- No --> Degrade["displayedIds = [focusedId]\n1 pane + Narrow Split Switcher Pill\nUnfocused pane unmounts/sleeps;\nSQLite pair preserved"]
```

---

### 2.3 Flow 3: Mode Switching, Global Shortcuts & Unified Settings (`F2`, `F5`, `F6`)

```mermaid
flowchart LR
    subgraph GlobalKeys["Global Shortcuts (Both Agent & Editor)"]
        K1["Ctrl+Shift+E / Cmd+Shift+E\n(toggleWindowMode)"]
        K2["Ctrl+Shift+P / Cmd+Shift+P\n(commandPalette)"]
        K3["Ctrl+P / Cmd+P\n(quickOpen)"]
        K4["Ctrl+, / Cmd+,\n(openSettings)"]
        K5["Ctrl+B / Cmd+B\n(toggleSidebar)"]
    end

    K1 --> Toggle["Agent <-> Editor\n(uses returnToAgentMode on return)"]
    K2 --> Palette["QuickOpenHost (lazy mounted)\nMode-filtered Global + Agent/Editor cmds"]
    K3 --> QO["Project-wide Quick Open\n(in Agent: captures return anchor -> Editor)"]
    K4 --> SettingsSplit{"windowMode?"}
    SettingsSplit -- Agent --> AgentModal["AgentSettingsSurface (ModalDialog)\ninitialPage='appearance'"]
    SettingsSplit -- Editor --> EditorTab["SettingsSurface (Editor Tab)\ninitialPage='editor'"]
    AgentModal --> Shared["UnifiedSettingsBody\n9 searchable lazy pages · 640px cards"]
    EditorTab --> Shared
```

---

## 3. Detailed Specifications by Workstream (Workstreams A–F)

---

### Workstream A: TitleBar Anchors, Global Shortcuts & Accessibility (`F2`, `F6`, `F14`)

#### A.1 TitleBar Anchor Invariants (`F2`)

**Root Cause:** `Toggle Left Sidebar` sits at `.title-bar__start` index 0 in Agent (`TitleBar.tsx:186-197`) but inside `.title-bar__end` (`TitleBarEditorControls.tsx:212-222`) in Editor (~1,520px teleport). `[Agent | Editor]` shifts ~28–36px because `.title-bar--agent` changes padding to `8px` vs Editor's `12px`, adds horizontal margin on `.title-bar__modes`, and places `.agent-artifact-header-slot` at `order: 3` *after* `.title-bar__end`.

**Exact Unified Geometry (`src/styles/workbench-chrome.css`, `src/workbench/agent-shell.css`, `src/workbench/workbench-window-mode.css`, `src/styles/editor-visual-reference.css`):**
- `.title-bar` and `.title-bar--agent`: height `var(--chrome-row-height)` (`40px`); horizontal padding strictly **`padding: 0 var(--space-2);`** (`8px` both sides) in **both** modes at **all** widths (remove `padding: 0 var(--space-3)` in `workbench-chrome.css:29`).
- `.title-bar__start`: `gap: 2px;` in **both** modes at **all** widths (remove `gap: var(--space-3)` in `workbench-chrome.css:53` and `gap: var(--space-2)` in `@media (max-width: 640px)`). `.title-bar__history { gap: 2px; }`.
- `.title-bar__end`: `display: flex; align-items: center; justify-content: flex-end; gap: var(--space-1);` in **both** modes (remove `.workbench--editor .title-bar__end { gap: var(--space-2); }` in `editor-visual-reference.css:242-244`).
- `.title-bar__modes`: `margin: 0;` (remove `margin: 0 var(--space-1)` in `workbench-window-mode.css:5`).

**Exact Child Order (`src/workbench/TitleBar.tsx`, `src/workbench/TitleBarEditorControls.tsx`):**

| Region | Agent Mode (`.title-bar--agent`, flex) | Editor Mode (`.title-bar`, grid `"start center end"`) | Pixel Lock Guarantee |
|---|---|---|---|
| `.title-bar__start` (`order: 0`) | 1. **Toggle Left Sidebar** (`28×28`, icon `16px`)<br>2. Back (`16px`)<br>3. Forward (`16px`)<br>4. Chat Search *(ONLY when `agentNavigationCollapsed === true` — Workstream D)* | 1. **Toggle Left Sidebar** (`28×28`, icon `16px`)<br>2. `<TitleBarEditorSlot slot="history" />` (Back `16px`, Forward `16px`) | `Toggle Left Sidebar` left edge = **`8px`** (`0px` delta). Back/Forward = **`38px` / `68px`** (`0px` delta). |
| Center (`order: 1`) | `<div key="chat" className="title-bar__chat" ref={chatSlotRef} />` (`display: contents`; shows `AgentTaskHeader` when unsplit, or compact `<Project> · Split (2 chats)` breadcrumb when split) | `<div key="center" className="title-bar__center"><TitleBarEditorSlot slot="center" /></div>` | Adapts cleanly without shifting start or end anchors. |
| `.title-bar__end` (`order: 2; margin-left: auto`) | 1. `{notices}`<br>2. `<div className="agent-artifact-header-slot" ref={artifactSlotRef} />` (`28×28` right-pane toggle; **delete `order: 3` from `agent-shell.css:56-60`**)<br>3. **`{modes}`** (`[Agent \| Editor]`, trailing-most child) | 1. `<TitleBarEditorSlot slot="layout" />` *(ONLY Toggle Bottom Panel; `Toggle Left Sidebar` removed from `TitleBarEditorControls.tsx`)*<br>2. `<div className="agent-artifact-header-slot" ref={artifactSlotRef} hidden />`<br>3. **`{modes}`** (`[Agent \| Editor]`, trailing-most child) | `[Agent \| Editor]` right edge = **`viewportRight - 8px`** (`0px` shift under cursor across modes & widths). |

- **Additional `TitleBar.tsx` / `TitleBarEditorControls.tsx` fixes:**
  - Lift `window.addEventListener("sage:switch-window-mode", ...)` from `TitleBarEditorControls.tsx:171-181` into `TitleBar.tsx` so mode-switch events work in **both** Agent and Editor modes, routing `"agent"` through unified `returnToAgentMode(projectId)`.
  - In `editor-visual-reference.css:297` (`@media (max-width: 640px)`), `.title-bar__layout-controls { display: none; }` now hides only `Toggle Bottom Panel`; `Toggle Left Sidebar` stays visible in `.title-bar__start`.

#### A.2 Global Shortcuts, Conflict Resolution & Cross-Mode Command Palette (`F6`)

**Unified Keymap Changes (`src/domain/keymapRegistry.ts` & `src/domain/keymapDescriptions.ts`):**

| Binding ID | Action | Scope | Chord (Win/Linux / macOS) | Rationale & Conflict Verification |
|---|---|---|---|---|
| `toggleWindowMode` `[NEW]` | `Switch Agent / Editor` | **`Global`**, except in Editor, where the keys show the Explorer and `Ctrl/Cmd+2` opens Agent | `Ctrl+Shift+E` / `Cmd+Shift+E` (`"e", "rrf"`) | Zero conflicts across Windows WebView2, macOS WebKit, CodeMirror 6, xterm.js, and Sage (`Ctrl+E` rejected due to xterm/readline EOL & macOS pasteboard; `Ctrl+Alt+E` rejected due to EU `AltGr+E` `€`). |
| `commandPalette` | `Show all commands` | **`Global`** *(promoted from Editor)* | `Ctrl+Shift+P` / `Cmd+Shift+P` (`"p", "rrf"`) | Available everywhere in Agent & Editor. |
| `quickOpen` | `Quick Open` | **`Global`** *(promoted from Editor)* | `Ctrl+P` / `Cmd+P` (`"p", "rff"`) | Always opens project-wide fuzzy file finder; picking a file in Agent captures return anchor and enters Editor. |
| `agent.files` | `Chat files` | `Agent` | **`Ctrl+Shift+O` / `Cmd+Shift+O`** (`"o", "rrf"`) | Disambiguated from global `Ctrl+P`; `"o"` is completely unused across all bindings. |
| `saveAll` | `Save all files` | `Editor` | `Ctrl+Alt+S` / `Cmd+Option+S` (`"s", "rfr"`) | Unchanged (AltGr-guarded); collision with Agent eliminated. |
| `agent.splitChat` `[REPLACES agent.sideChat]` | `Split chat` | `Agent` | **`Ctrl+\` / `Cmd+\`** (`"\\", "rff"`) | Opens/focuses explicit persistent 2-chat split (VS Code split idiom; Editor forbids splits -> zero collision, zero AltGr conflict). Retires colliding `agent.sideChat` (`Ctrl+Alt+S`) from global bindings & `AgentToolsProvider.KEYBOARD_TOOLS`; selection Q&A is contextual via `TranscriptSelectionPopover` / `Shift+F10`. |
| `agent.closeSplitChat` `[NEW]` | `Close split chat` | `Agent` | `Ctrl+Shift+\` / `Cmd+Shift+\` (`"\\", "rrf"`) | Dissolves focused split slot keeping survivor full-width. |
| `agent.focusLeftPane` `[NEW]` | `Focus left chat pane` | `Agent` | `Ctrl+1` / `Cmd+1` (`"1", "rff"`) | Focuses primary split pane when split is active. |
| `agent.focusRightPane` `[NEW]` | `Focus right chat pane` | `Agent` | `Ctrl+2` / `Cmd+2` (`"2", "rff"`) | Focuses secondary split pane when split is active. |

- **Upgrade `src/workbench/AgentToolsProvider.tsx:115`:** Replace `matchesKeymapChord(...)` with `matchesPlatformChord(keymapBinding(...), event, usesMetaModifier())` and update `KEYBOARD_TOOLS` to `["changes", "files"]` (split shortcuts handled in `useWorkbenchKeys.ts` alongside Agent/Global keys).
- **Bundle-Safe Global `QuickOpenHost` (`src/workbench/Workbench.tsx`, `QuickOpenHost.tsx`, `QuickOpen.tsx`):**
  - Subscribe minimally in `Workbench.tsx`: `const quickOpenOpen = useQuickOpenStore((s) => s.open);`.
  - Move `<QuickOpenHost />` out of the Editor-only branch to the top level of `<main className="workbench">`, gated by `(windowMode === "editor" || quickOpenOpen) && !agentSettingsPage`. **Adds 0 bytes to Agent cold start** (`QuickOpenHost.tsx` stays in `deferred-js`).
  - Dismiss Quick Open on mode transition (`useEffect(() => () => closeQuickOpen(), [windowMode])`).
  - Guard all global shortcuts in `useWorkbenchKeys.ts` against `event.defaultPrevented || event.isComposing || event.repeat || Boolean(document.querySelector("dialog[open]"))`.
  - In `QuickOpen.tsx`:
    - Pass `windowMode` into `paletteCommands(apple, windowMode, actions)`.
    - When `open(match)` runs in `"agent"` mode, call `captureReturnAnchorIfAgent()` and switch to `"editor"` via `sage:switch-window-mode` before/after `openFile`/`openFileLocation`.
    - In `focusBack(previous)`, fall back to `.composer textarea` in Agent mode and `.cm-content` in Editor mode.
- **Mode-Aware `paletteCommands(apple, mode = "editor", actions?)` (`src/features/quickOpen/paletteCommands.ts`):**
  - **Global (both modes):** `toggleWindowMode` (`"Switch to Editor Mode"` / `"Switch to Agent Mode"`), `quickOpen` (`"Open File in Editor…"` / `"Go to File…"`), `newTask` (`"New Chat"`), `toggleSidebar` (`"Toggle Left Sidebar"`), `toggleTerminal` (`"Toggle Terminal"`), `openSettings` (`"Open Settings"`), `navigateBack`, `navigateForward`.
  - **Agent-only:** `chatSearch` (`"Search Chats…"`), `agent.changes` (`"Show Chat Changes"`), `agent.files` (`"Show Chat Files…"`), `agent.splitChat` (`"Split Chat Side by Side"`), `agent.swapSplitChat` (`"Swap Split Chat Panes"`), `agent.closeSplitChat` (`"Close Split Chat"`).
  - **Editor-only:** Existing file/view/git commands + `"View: Show Open Tabs"` (`F13` tab overflow picker) + when `EditorReviewSession` is active for the current project: `"Toggle Review Chat"` and `"Back to Agent"`.

#### A.3 Critical Accessibility & Windows UIA Fixes (`F14`)

1. **Full-Size `<button role="radio">` Mode Switch (`src/workbench/TitleBar.tsx`, `src/workbench/workbench-window-mode.css`):**
   - Replace hidden `2×1px` `<input type="radio">` inside `<label>` with native `<button type="button" role="radio" aria-checked={active} tabIndex={active ? 0 : -1}>` inside `<div className="title-bar__modes" role="radiogroup" aria-label="Window mode">`.
   - Implement WAI-ARIA APG Radio Group roving focus: `ArrowRight`/`ArrowDown` and `ArrowLeft`/`ArrowUp` move focus and activate the sibling radio; `Enter`/`Space`/click activate natively; add `aria-keyshortcuts={apple ? "Meta+Shift+E" : "Control+Shift+E"}` and tooltip naming the shortcut.
   - CSS: remove `.title-bar__mode input` and `:has(input:focus-visible)`; add `border: 0; background: transparent; font: inherit;` on `.title-bar__mode` and `.title-bar__mode:focus-visible { outline: var(--focus-ring); outline-offset: var(--focus-ring-offset); }`.
   - **Windows UIA Result:** Two full-size (~`52×24px`) `RadioButton` elements supporting `SelectionItemPattern` and `InvokePattern`.
2. **High-Contrast Solid `2px` Focus Rings (`src/styles/global.css`, `src/styles/editor-visual-reference.css`, `src/styles/composer-surface.css`):**
   - In `global.css`:
     ```css
     --color-focus-ring: var(--color-blue-300); /* Phase 1: #75b4f7 (8.8:1 on dark). Phase 4 upgrades to var(--color-accent-hover): #76ccc2 Dark / #145750 Light */
     --highlight-focus-edge: var(--color-focus-ring);
     --focus-ring-width: 2px;
     --focus-ring-offset: 1px;
     --focus-ring: var(--focus-ring-width) solid var(--highlight-focus-edge);
     --focus-ring-inset: inset 0 0 0 var(--focus-ring-width) var(--highlight-focus-edge);
     ```
   - **Policy compliance (`scripts/css-highlight-policy.mjs`):** NEVER write literal `outline: 2px ...` outside `@media (forced-colors: active)`; ALWAYS write `outline: var(--focus-ring)`.
   - Remove the 68% `color-mix` override for `--highlight-focus-edge` in `src/styles/editor-visual-reference.css:65-75`.
   - Replace hardcoded `outline: 1px solid var(--color-accent);` on `.composer__attachment-remove:focus-visible` (`composer-surface.css:322-325`) with `outline: var(--focus-ring); outline-offset: var(--focus-ring-offset);`.
   - Keep `@media (forced-colors: active)` LAST in `global.css`.
3. **`RightSidebar` Activity Rail ARIA Semantics (`src/workbench/RightSidebar.tsx`):**
   - Replace `<nav className="activity-rail" aria-label="Activity">` with `<div className="activity-rail" role="toolbar" aria-label="Activity" aria-orientation="vertical" onKeyDown={handleRailKeyDown}>`.
   - On each view button: remove `aria-expanded` and `aria-controls` (fixes Chromium/WebView2 UIA exposing `menubutton`); set `aria-pressed={sidebarOpen && sidebarView === id}` and include non-zero badge counts in `aria-label` (`"${label} (${changesBadge} pending)"`).
   - Implement `ArrowDown` / `ArrowUp` / `Home` / `End` focus navigation across rail buttons.
   - Update bottom Settings button tooltip/label from `"Editor settings"` to `"Settings"` / `"Settings (Ctrl+,)"` (`F5`).
4. **`sr-only` Polite Live Status for `EditorChatPopover` Working Dot (`src/workbench/EditorChatPopover.tsx`):**
   - Keep visual `.editor-chat-popover__dot` `aria-hidden="true"`.
   - Render `<span className="sr-only" role="status" aria-live="polite" aria-atomic="true">{working ? `${title}: Agent is working` : `${title}: Agent is idle`}</span>` inside both expanded header and minimized pill (outside the expand `<button>` so the button's accessible name stays concise).
5. **Keyboard Resize & Escape on Floating AND Docked `EditorChatPopover` (`EditorChatPopover.tsx`, `editorChatPopoverResize.ts`, `editor-review.css`):**
   - `Escape` (`!e.defaultPrevented`) minimizes **both** `isFloating` AND `isDocked` popovers to `"pill"`, then moves focus to `.editor-chat-pill__expand` via `requestAnimationFrame` (nested popovers consume `Escape` first).
   - Promote top-left floating corner handle (`edge === "nw"`) to a focusable keyboard separator: `role="separator" tabIndex={0} aria-label="Resize floating chat card. Arrow keys resize, Shift+Arrow keys move, Home resets size and position." aria-valuenow={rz.width} aria-valuemin={300} aria-valuemax={rz.maxWidth} onKeyDown={rz.onFloatKey}`.
   - Implement `onFloatKey` (`ArrowLeft/Right` `±24px` width, `ArrowUp/Down` `±24px` height, `Shift+Arrow` `±24px` position clamped to viewport, `Home` resets `{ w: 380, h: 480, x: 0, y: 0 }`) and `Home` reset (`dock: 360`) + `aria-valuenow/min/max` on docked separator.
   - Style `.editor-chat-popover__resize[tabindex="0"]:focus-visible { outline: var(--focus-ring); outline-offset: -2px; border-radius: var(--radius-xs); }`.
6. **Remove Raw `autoFocus` from `SettingsSurface.tsx` (`SettingsSurface.tsx`, `src/app/settingsPageRequest.ts`):**
   - Delete raw `autoFocus` from `<input type="search">`.
   - Extend `useSettingsPageRequest` with `focusSearch: boolean`, set `{ focusSearch: true }` ONLY from explicit triggers (`Ctrl+,`, Command Palette `"Open Settings"`, rail gear buttons) — NEVER on `TabStrip` activation.
   - Focus search input in `useEffect` ONLY when `focusSearch === true && !document.activeElement?.closest(".tab-strip")`, then immediately clear `focusSearch: false`.

---

### Workstream B: Unified Agent <-> Editor Review Bridge & Companion Chat (`F3`, `F4`, `F12`)

#### B.1 Unified Entry Contract: Peek vs. `openAgentInEditor` (`F3`)

**Audit of All 7 Entry Paths:**
1. **In-chat Markdown file links & code chips (`ChatMarkdown.tsx`)**: Peek in Agent right pane (`openAgentArtifact`); if clicked inside `EditorChatPopover` while already in Editor, activate tab in Editor without disturbing `EditorReviewSession`.
2. **In-chat Tool Activity file clicks (`ToolItemDetails.tsx` -> `useChatSurfaceModel.ts`)**: Peek in Agent right pane (`openAgentArtifact`).
3. **`TurnEditSummary.tsx`**: Header `Review` & row chips peek in right-pane `Changes`; trailing `Open in Editor` button calls `openAgentInEditor({ kind: "artifact", owner, target: change.diffRef ? "diff" : "workingTreeDiff", resource, diffRef: change.diffRef })`.
4. **`AgentResourcesPopover` / `ChatOverviewSections` / `AgentToolPanel`**: All peek in Agent right pane (`openAgentArtifact`).
5. **In-chat Markdown folder chip (`openAgentFolderInEditor`)**: Delegates to `openAgentInEditor({ kind: "folder", owner, resource })`.
6. **Right-pane `AgentArtifactHeader` 1-click `Open in Editor` (File & Diff)**: Calls `openAgentInEditor({ kind: "artifact", owner: focusedChatOwner, tabId })` via `AgentWorkbenchBody.tsx`.
7. **Right-pane `ChangesSurface` `Open in Editor`**: Calls `openAgentInEditor({ kind: "changes", payload })` (keeping `OPEN_REVIEW_IN_EDITOR_EVENT` dispatch for backward compatibility).

**Peek Contract (`src/app/openAgentArtifact.ts`, `src/app/agentArtifactFollowStore.ts`, `src/workbench/useAgentArtifactFollowLifecycle.ts`):**
- **Delete `enterEditorModeFromChat(...)` from `openAgentArtifact.ts:158`.**
- Branch on `currentWorkbenchWindowMode()`:
  - `"editor"`: `await get().activateTab(tab.id)`; if `EditorReviewSession` is active for `intent.owner.chatId` and resource is in the review set, call `setActivePath(intent.resource.relativePath)`. Stay in Editor.
  - `"agent"`: admit tab in `useAgentArtifactAdmissionStore`, clear right-pane overlays (`changes`, `subagent`, `paneView`), and **unconditionally** call `useAgentArtifactFollowStore.getState().pin(intent.owner, { kind: "tab", tabId: tab.id })`. Never mutate `windowMode`.
- Add `pinSeq: number` to `AgentArtifactFollowStore` (incremented on every `pin()`). In `useAgentArtifactFollowLifecycle.ts`, expand the right pane whenever `pinSeq` increments for the focused owner while `!expanded` (fixes re-clicking an already-open file when the right pane is collapsed).

**Unified Bridge (`[NEW] src/app/openAgentInEditor.ts`, ~120 lines, added to `deferred-js` in `vite.config.ts`):**
```ts
export type OpenAgentInEditorRequest =
  | { kind: "changes"; payload: OpenReviewInEditorPayload }
  | {
      kind: "artifact";
      owner: { projectId: string; chatId: string; sessionId: string | null };
      tabId?: string;
      target?: "file" | "diff" | "workingTreeDiff";
      resource?: ResourceRef;
      diffRef?: AgentDiffRef;
      lineNumber?: number | null;
    }
  | {
      kind: "folder";
      owner: { projectId: string; chatId: string; sessionId: string | null };
      resource: ResourceRef;
    };

export async function openAgentInEditor(
  request: OpenAgentInEditorRequest,
): Promise<EditorReviewSession | null>;
```
- **Execution order (atomic):**
  1. Validate `store.project?.id === projectId && !store.projectTransitioning`; snapshot `projectGeneration`.
  2. Compute `turnFiles` and `chatFiles` via `projectChanges(...)` for `owner.chatId` (when `kind !== "changes"`).
  3. Resolve default `popoverMode`: reuse `lastExpandedPopoverMode` (`"floating" | "docked"`) for `changes` and `artifact(diff)`; use `"pill"` for `artifact(file)` and `folder` (preserving `"docked"` if the same `chatId` already has a docked session open).
  4. Open/activate resource & sidebar: `changes`/`artifact(diff)` sets `{ sidebarOpen: true, sidebarView: "sourceControl" }`; `artifact(file)` activates file and calls `revealFile(resource)` (never hijacks Explorer to SCM); `folder` selects directory and opens Explorer.
  5. Commit `enterEditorReviewSession({ ..., origin: request.kind, popoverMode })`, then call `enterEditorModeFromChat(projectId, chatId)` (which snapshots scroll, `pauseFollow`, AND `{ agentArtifactExpanded, agentArtifactMaximized }`, then switches `windowMode = "editor"`).

#### B.2 Tab-Independent Review Lifecycle, Non-Destructive SCM Filter & Return Restoration (`F4`)

1. **Return Anchor & Right-Pane State Preservation (`src/workbench/workbenchWindowMode.ts`, `Workbench.tsx`, `useAgentArtifactFollowLifecycle.ts`):**
   - Track `currentMode` and export `currentWorkbenchWindowMode()`.
   - Extend `AgentChatReturnAnchor` with `agentArtifactExpanded: boolean; agentArtifactMaximized: boolean;`.
   - Export `registerAgentRightPaneController({ read, restore })` (registered by `Workbench.tsx`).
   - Export **one unified `returnToAgentMode(projectId: string | null)`** called by `EditorDiffReviewBar` `Back to Agent`, `TitleBar` `Agent` button, `Ctrl+Shift+E`, and Command Palette:
     1. Read `anchor = takeAgentChatReturnAnchor(projectId)` and `targetChatId = anchor?.chatId ?? reviewSession?.chatId ?? null`.
     2. **Pin target chat BEFORE clearing popover** (`if (targetChatId) pinAgentChatOwner(targetChatId, targetChatId)`).
     3. Call `clearEditorReviewSession()`.
     4. Activate `targetChatId` if present in `store.tabs`.
     5. If `anchor`: call `markReturningToAgent()` and `rightPaneController?.restore({ expanded: anchor.agentArtifactExpanded, maximized: anchor.agentArtifactMaximized })`.
     6. Call `modeSetter?.("agent")`.
     7. Restore `scrollTop` + `pauseFollow` via microtask + double `requestAnimationFrame`.
   - In `useAgentArtifactFollowLifecycle.ts:127`: skip auto-collapse on the single wake pass following `markReturningToAgent()` so `<Activity mode="visible">` never collapses the restored right pane.
2. **Tab-Independent Review Bar (`src/workbench/ActiveEditorCanvas.tsx`, `src/workbench/EditorDiffReviewBar.tsx`):**
   - Remove the `editorTab?.kind === "diff"` gate in `ActiveEditorCanvas.tsx:88`: whenever `reviewActive === true`, wrap the entire active Editor canvas (`File`, `Diff`, `Settings`, `Placeholder`, `EditorWelcome`) inside `<EditorDiffReviewCanvas tab={activeTab} onOpenAgent={() => returnToAgentMode(projectId)}>`.
   - Compute `inReviewSetIndex` strictly against `tab.resource` using `sameResource(...)` — **do NOT fall back to `activeSession.activePath`** on unrelated tabs.
   - **Exact Status Copy & Action Matrix:**
     - `total > 0 && tab?.kind === "diff" && inReviewSetIndex >= 0`: `Reviewing chat changes · ${i + 1} of ${total}` + `Prev`/`Next` stepper.
     - `total > 0 && tab?.kind === "file" && inReviewSetIndex >= 0`: `Editing reviewed file · ${i + 1} of ${total}` + `Prev`/`Next` stepper (steps to adjacent review diff).
     - `total > 0 && inReviewSetIndex === -1` (unrelated Diff/File/Settings/Welcome): `Chat review active · ${total} ${total === 1 ? "file" : "files"}` + `Prev`/`Next` stepper (`Next` jumps to `files[0]`).
     - **`total === 0`**: `From chat: ${chatTitle}` (truncated; **NO `"0 files"`**; stepper **hidden**).
     - **Chat Toggle Deduplication:**
       - `popoverMode === "floating" | "docked"` -> bar shows `[Chat]` (`aria-pressed="true"`, minimizes to `"pill"`).
       - `popoverMode === "pill"` -> bar **hides** its `Chat` button (bottom-right pill is sole chat trigger; **zero duplication**).
       - `popoverMode === "closed"` -> bar shows `[Show Chat]` (`aria-pressed="false"`, restores `lastExpandedPopoverMode`; **always recoverable on every tab**).
     - **`Back to Agent`**: Always pinned trailing-right on every tab kind.
3. **Non-Destructive `SourceControlScopeBar` `X` (`src/workbench/SourceControlScopeBar.tsx:226-234`):**
   - Change `onClick={clearEditorReviewSession}` -> `onClick={() => setScope("allGit")}`.
   - Label `aria-label="Clear review filter"`, `title="Clear review filter and show all Git changes"`, disable when `activeSession.scope === "allGit"`. **NEVER destroys `EditorReviewSession` or `EditorChatPopover`.**
4. **Minimized Pill Truncated Chat Title (`EditorChatPopover.tsx`, `editor-review.css`):**
   - Render `<span className="editor-chat-pill__title" title={title}>{title}</span>` (`max-width: 180px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;`) followed by optional `· N files` / `· M comments` metadata.

#### B.3 Narrow `EditorChatPopover` Composer, Undock Icon & Header Height (`F12`)

1. **Preserve Active Model Label Down to `320px` (`src/features/chat/useComposerToolbarFit.ts`, `src/styles/chat-container-controls.css`, `src/features/chat/acp/SessionNoticeStripUsageBanner.tsx`):**
   - Reorder `TOOLBAR_STEPS`:
     ```ts
     const TOOLBAR_STEPS = [
       "mcp-compact",
       "effort",
       "access-compact",
       "context",
       "model-shrink",
       "dense",
       "wrap",
       "model",
     ] as const;
     ```
   - In `SessionNoticeStripUsageBanner.tsx`: wrap `"MCP "` prefix in `<span className="mcp-status-chip__word">MCP </span>` (keeping `aria-label`) so `mcp-compact` collapses `• MCP 2` -> `• 2` (~28px).
   - In `chat-container-controls.css`: `access-compact` hides `.composer__access-text` (keeping icon + `aria-label` + tooltip, 24px) BEFORE `model` collapses; set `.editor-chat-popover .composer .composer__controls { --composer-label-min: 6ch; }`.
   - **Verified `320px` budget:** `296px` inner width - `144px` non-model controls = **`152px`** for `[Logo Opus 5.5 ▾]` (~102px). At `360px–380px` default widths, both Model label AND Context gauge stay visible.
2. **Replace Backwards `Maximize2` Undock Icon (`src/ui/leanIconNodes3.ts`, `EditorChatPopover.tsx:234-243`):**
   - Add pure SVG `PictureInPicture2` to `src/ui/leanIconNodes3.ts` (~180 B gzipped, zero deps).
   - Replace `<Maximize2 />` with `<PictureInPicture2 size={14} aria-hidden="true" />`, `label="Float chat card"`, `title="Float chat card"`.
3. **Align Docked Header Height (`src/workbench/editor-review.css:332-343`):**
   - Set `.editor-chat-popover__header` `min-height: var(--tab-height, 35px); height: var(--tab-height, 35px);` so docked header bottom hairline aligns flush with Editor `TabStrip` at `y = 75px` (`40px` TitleBar + `35px` TabStrip).

---

### Workstream C: Explicit-User-Only Persistent 2-Chat Split (`F9`)

#### C.1 Hard Invariants & Triggers

- **Zero Automatic Splitting:** NEVER splits on `openNewChatDraft`, sending a new Chat, subagent spawn (`collaboration`), delegated subthread spawn (`sub-*`), OS notification click, Project switch, or normal sidebar Chat click.
- **Bounded & Same-Project:** Max 2 panes (`primaryChatId !== secondaryChatId`), both belonging to active `project.id`. Cross-project rows in `Recent`/`Pinned` omit the hover split icon and disable `"Open to the side"` in their menu (`"Switch to this project to open side by side"`).
- **Explicit User Triggers:**
  1. **Sidebar Chat Row hover quick action (`ProjectChatNavigation.tsx`)**: `Columns2` button (`aria-label="Open ${title} to the side"`) when `selected && !projectTransitioning && tab.id !== focusedChatId && !isAlreadyInPair`.
  2. **Sidebar Context / `...` Menu (`ProjectChatActionPopover.tsx`)**: `"Open to the side"` (or `"Close split pane"` when already in pair).
  3. **Chat Pane Header (`AgentTaskHeader.tsx` + `[NEW] lazy AgentSplitChatPicker.tsx`)**: `Columns2` button beside `Overview` when `!draft && !split && tab !== null`, opening a `MenuPopover` listing up to **12** other non-archived same-project Chats + `"New chat to the side"` footer action (creates a Chat via `createChat` and pairs `[originChatId, newChatId]` via one-shot `pendingSplitOriginChatId` ref).
  4. **Shortcuts (`keymapRegistry.ts`)**: `Ctrl+\` (`agent.splitChat`), `Ctrl+Shift+\` (`agent.closeSplitChat`), `Ctrl+1` (`agent.focusLeftPane`), `Ctrl+2` (`agent.focusRightPane`), plus Command Palette entries (`Split Chat Side by Side`, `Swap Split Chat Panes`, `Close Split Chat`).
- **Slot Replacement & Controls When Already Split (`[leftId, rightId]`):**
  - `"Open to the side"` on Chat `C`: replaces the **unfocused** slot with `C` and focuses `C`.
  - Normal single-click on Chat `C` in sidebar: if `C` is in pair, focuses that pane; otherwise replaces the **focused** slot with `C`, preserving the split.
  - `Swap panes` (`ArrowLeftRight`): flips `[A, B] -> [B, A]` and mirrors `splitPercent -> 100 - splitPercent`, keeping `focusedId`.
  - Per-pane `Close split` (`X`, `aria-label="Close ${title} from split"`): dissolves split (`clearChatSplit`), focuses surviving Chat full-width. **Never archives or deletes either Chat.**

#### C.2 Durable Persistence (Rust/SQLite) & WebView Store

- **New Rust Store (`[NEW] src-tauri/src/settings_store/agent_chat_split.rs`, wired in `settings_store.rs`, `settings_commands.rs`, `ipc_commands.rs`):**
  ```sql
  CREATE TABLE IF NOT EXISTS agent_chat_splits (
    project_id TEXT PRIMARY KEY CHECK (length(project_id) BETWEEN 1 AND 512),
    primary_chat_id TEXT NOT NULL CHECK (length(primary_chat_id) BETWEEN 1 AND 512),
    secondary_chat_id TEXT NOT NULL CHECK (
      length(secondary_chat_id) BETWEEN 1 AND 512
      AND secondary_chat_id <> primary_chat_id
    ),
    split_percent INTEGER NOT NULL DEFAULT 50 CHECK (split_percent BETWEEN 30 AND 70),
    updated_at INTEGER NOT NULL
  ) STRICT;
  ```
  - **Bounded LRU:** Every upsert prunes rows beyond **32 projects** ordered by `updated_at DESC`.
  - **Commands:** `get_agent_chat_split(project_id)`, `set_agent_chat_split(record)` (rejects equal IDs and `side-`/`sub-` prefixes; clamps `split_percent` to `30..=70`), `clear_agent_chat_split(project_id)`.
  - **Frozen Transport Compliance (`scripts/workbench-transport-parity.mjs`):** **DO NOT** modify `BootstrapSnapshot` (it is frozen by `check:policy`). Hydrate via `get_agent_chat_split(projectId)` when the project becomes ready, mirroring `workbenchLayoutStorage.ts`. Browser fixture fallback (`!isTauriRuntime()`): bounded 32-entry `localStorage` key `sage.agent.chatSplit.v1`.
- **WebView Store (`[NEW] src/workbench/agentChatSplitStore.ts`):**
  - Zustand store holding `persistentPair: PersistentChatSplit | null` with actions `hydrateForProject`, `openChatToSide`, `replaceFocusedSlot`, `swapSplitPanes`, `setSplitPercent` (`150ms` debounced via `createSettingWriter`), `closeSplitSlot`, `clearChatSplit`.
  - `AgentChatSplitter.tsx` routes ratio drags to `useSideChatState` for `side-*`/`sub-*` pairs and to `useAgentChatSplitStore` for persistent pairs.

#### C.3 Active-Pane Focus, Symmetric Headers, Narrow Degradation & Separation from Selection Q&A

- **Focus & Visual Indicator (`AgentChatPanes.tsx`, `AgentChatPane.tsx`, `AgentChatCenterHeader.tsx`, `src/styles/agent-chat-panes.css`):**
  - `onPointerDownCapture` + `onFocus` activates clicked pane's tab and synchronously updates `pinAgentChatOwner(focusedId, shownChatId)`.
  - Focused pane header (`.agent-chat-pane-header--focused`): `box-shadow: inset 0 2px 0 var(--color-accent)` + `--color-text-emphasis` title. Focused pane body: `outline: 1px solid var(--color-border-strong); outline-offset: -1px;` (passes `css-highlight-policy.mjs`, which only forbids 2px/3px outlines).
  - `AgentChatCenterHeader.tsx` renders symmetric `AgentTaskHeader` for each persistent/subthread pane (`SideChatHeader` only for `isSideChatId`), with split `Swap panes` and per-pane `Close split` (`X`) buttons; portals a non-shifting `<Project> · Split (2 chats)` breadcrumb into `.title-bar__chat` while split.
  - **Right-pane & Review-bridge ownership:** `AgentArtifactPane` follows `usePinnedAgentChatOwner()` (`focusedId`) automatically and shows a compact `For: <Truncated Focused Chat Title>` context chip whenever `displayedIds.length === 2`. Clicking `Open in Editor` captures `focusedId` and returning via `Back to Agent` preserves the split intact.
  - **Sidebar indicator (`ProjectChatNavigation.tsx`):** Unfocused visible paired row renders `.project-chat-row--paired` with subtle `12px` `Columns2` glyph + `aria-description="Visible in split pane"`.
- **Narrow-Viewport Degradation & Sleep (`agentChatSplit.ts`):**
  - Container threshold: `AGENT_CHAT_SPLIT_MIN_CONTAINER = 860` (`430px`/pane). Below `860px` container width OR `compact` (`<= 760px`): collapses `displayedIds` to `[focusedId]` (unmounting/sleeping inactive `AgentChatPane` and releasing its live projection reader), preserves the SQLite pair untouched, and shows a compact switcher pill in `AgentTaskHeader`: `<Columns2 size={12} /> <Other Chat Title> ⇄` + `×`. Widening restores both panes automatically.
  - **Archive/Delete Cleanup:** Archiving, deleting, or moving either paired Chat immediately calls `clearChatSplit(project.id)` and focuses the surviving Chat full-width.
- **Clean Separation from Ephemeral Selection Q&A:**
  - Delete the permanently-disabled `"sideChat"` tile and `useSideChatAvailable` from `src/features/browser/BrowserNewTab.tsx`.
  - Rename `TranscriptSelectionPopover.tsx` button -> **`"Ask about selection"`**; `SideChatChrome.tsx` default header -> **`"Selection question"`** with a **visible** subtle `Temporary` pill badge (replacing `sr-only`), and clear empty/close copy (`"Temporary Q&A tied to your selected text. Disappears when closed."` / `"Close temporary question?"`).

---

### Workstream D: Slim Agent Right Pane ("Quick Peek"), Left Rail & Overview vs. Launcher (`F7`, `F8`, `F10`, `F16`)

#### D.1 `ChangesToolbar.tsx` Distillation (`F7`)

Collapse 15–17 wrapped controls + `.changes-pane__hint` (~130–170px) into **1 non-wrapping `36px` row (`<= 4` groups)**:
1. **Scope Dropdown (`changes-toolbar__scope-trigger`)**: Shows active scope + count (`This turn · 3 ▾`), opening a `MenuPopover` (`role="menu"`) with `role="menuitemradio"` options: `This turn`, `This chat`, divider, `All Git · Unstaged`, `All Git · Staged`.
2. **File Stepper (`changes-toolbar__stepper`)**: `< 1/4 >` (`aria-live="polite"`). **Hidden when `totalFiles === 0`.**
3. **`Open in Editor` CTA (`changes-toolbar__editor-btn`)**: `SquareArrowOutUpRight` + `"Open in Editor"` (folds label to `sr-only` below `@container changes-toolbar (max-width: 380px)`). **Disabled when `totalFiles === 0`.** Routes through `openAgentInEditor({ kind: "changes", payload })`.
4. **View Options Popover (`SlidersHorizontal`, pinned trailing)**: Single `MenuPopover` holding `Single file` / `Stacked list`, `Unified` / `Split` (`Split` disabled with inline caption `"Needs 620px+ pane width"` when narrow), `Show file list` checkbox (`railOpen` defaults `false` when initial `paneWidth < 540px`, `true` when `>= 540px`), `Refresh changes`, and quiet footer scope note + `+A −D` total (replacing removed `.changes-pane__hint`).
- **Actionable Empty State:** When `totalFiles === 0`, offers 1-click fallback CTA: `"View This chat (N)"` (if `thisTurn` empty and `thisChat > 0`), else `"View All Git (N)"` (if Git changes exist), else `"Refresh"`.

#### D.2 `AgentArtifactHeader.tsx` Collapse, `hostHeader` Fix & `SubagentSurface.tsx` Polish (`F8`, `F11`)

1. **Propagate `hostHeader` to File/Image Surfaces (`registeredSurfaces.tsx:118-125`, `FileSurface.tsx`, `FileSurfaceContent.tsx`, `ImageFileSurface.tsx`):**
   - Pass `hostHeader={hostHeader}` when registering `"file"` (matching `"diff"` at line 109).
   - When `hostHeader === true`: suppress `<FileEditorHeader>` (eliminates duplicate breadcrumb + `UTF-8 · LF · N disk bytes` row in Agent peek; full `FileEditorHeader` stays intact in Editor mode where `hostHeader === false`). For Markdown peek files, render a compact corner `Source / Preview` pill inside `FileSurfaceContent`. In `ImageFileSurface`, omit duplicate `<FilePathChips>` while keeping zoom controls.
2. **Single `36px` `AgentArtifactHeader.tsx` Bar & Delete `AgentArtifactOpenMenu.tsx`:**
   - Delete `src/workbench/AgentArtifactOpenMenu.tsx` and the 2-click `Open ▾` dropdown.
   - Single `36px` row: `[FileKindIcon/FileDiff] [middle/end-readable relative path] [quiet Lock/Eye read-only tooltip icon]` | `[+A −D] [Copy path 24×24] [< n/N > ONLY when total > 1] [Direct 1-click Open in Editor button (File AND Diff, folds label to sr-only below @container agent-artifact-pane (max-width: 420px))]`.
   - Reduces vertical header chrome from **~165px (5 rows, 4× filename)** to **71px (35px tab strip + 36px bar)**.
3. **`SubagentSurface.tsx` Cleanup:**
   - Remove duplicate internal `.subagent-surface__full-view` (`Maximize2`) button (`lines 224-234`), unused props from `AgentArtifactPane.tsx:358-359`, and `.subagent-surface__full-view` CSS from `workbench-window-mode.css:538-557`. Keep the single tab-strip expand toggle.
   - Make `.subagent-surface header` `position: sticky; top: 0; z-index: var(--z-sticky);` with `36px` `.subagent-surface__bar`.
   - Format model + effort via `formatModelDisplayName` / `formatEffortDisplayName` (`"opus"` -> `"Claude Opus"` / `"Claude Opus 4.5"`).
   - Remove internal limit tooltips (`AgentTaskSubagentSummary.tsx:21` `"latest 128 subagents..."`, `AgentToolPanel.tsx:331` `"up to 128 recent files"` -> `"Files referenced in this chat"`, `SubagentChildTranscript.tsx:170-174` -> `"Showing recent activity (earlier items omitted)."`).

#### D.3 Agent Left Rail, Sidebar & `Overview` vs. `+` Launcher Separation (`F10`, `F16`, `F11`)

1. **Deduplicate `Search chats` (`LeftSidebar.tsx`, `TitleBar.tsx`):**
   - Always render `.project-sidebar__actions` (`New chat` + `Search`) at the top of the expanded sidebar across all views (`home`, `recent`, `projects`, `archived`).
   - In `TitleBar.tsx`, render `Search chats` inside `.title-bar__start` **ONLY when `agentNavigationCollapsed === true`** (zero anchor shift; `Ctrl+K` works in both states).
2. **Inline `Archived chats` Sidebar View (`agentPanelView.ts`, `AgentIconRail.tsx`, `[NEW] lazy AgentArchivedChatsView.tsx`, `AgentRailSections.tsx`):**
   - Extend `AgentPanelView = "home" | "recent" | "projects" | "archived"`.
   - Clicking `Archived chats` in `AgentIconRail.tsx` sets `view = "archived"` inline (removes `openSettings("Archived chats")` hijack).
   - `AgentArchivedChatsView.tsx` (< 220 lines): project scope `<select>` (`All projects`, active, others capped 200, unscoped), filter input (`maxLength={128}`), **50 rows/page pagination**, 1-click **Restore** (`RotateCcw`), **Delete permanently** (`Trash2` + `ConfirmDialog`), and quiet footer link `"Bulk cleanup in Settings…"` -> Unified Settings `data` page.
3. **Consolidate Bottom Rail Telemetry (`AgentIconRail.tsx`, `ProviderUsageRings.tsx`):**
   - Collapse 3 separate 26px quota rings + standalone `Laptop` host button into **1 grouped `28×28` `Harnesses & Host` summary ring** (reducing rail icon count from 11 -> **8**). Displays peak quota tone (`ur-ok`/`ur-warn`/`ur-bad`) + attention dot if any installed harness needs sign-in.
   - Opens one lazy unified `RailStatusPopover` (`width: 300px`): local host header (`<Laptop /> hostName · Running locally`) + divider + `<ProviderUsageRings />` showing all providers with sign-in/refresh controls.
4. **Strict Separation of `Overview` vs. `+` Launcher (`AgentResourcesPopover.tsx`, `AgentPaneLauncher.tsx`, `BrowserNewTab.tsx`):**
   - **`Overview` (`AgentResourcesPopover.tsx`) = Session Status ONLY:** Remove all launcher rows (`Changes`, `Open file`, `Browser`, `Terminal`). Render non-empty sections in order: (1) Session card (Harness + formatted Model + Effort + Workspace + bounded MCP/Tool chips max 12), (2) Plan/Progress, (3) Subagents & Sub-threads (formatted model names), (4) Changed files summary (max 6 rows; click peeks Diff; `"View all in Changes"`), (5) Artifacts/PRs/Sources/Background tasks, (6) Active background chats (max 8). Empty draft shows `"Start a prompt to see session details."`.
   - **`+` Launcher (`AgentPaneLauncher.tsx` + `BrowserNewTab.tsx`) = Open New Tab ONLY:** Remove `AgentOverviewEntries`, `ChatChangesSection`, and the disabled `Side chat` tile. Keep URL bar + 5 crisp tiles (`Changes` `Ctrl+Shift+G`, `Files` `Ctrl+Shift+O`, `Browser tab`, `Artifacts`, `Terminal` ``Ctrl+` ``) with **inline disabled reasons** rendered inside each disabled tile (`"Open a chat first"`, `"No artifacts yet"`, `"Browser tab limit (64)"`, `"Desktop app only"`) + Recent Chat Artifacts (max 4) + Suggested sites.

---

### Workstream E: Unified Visual Grammar, Sage Dark/Light Themes & Unified Settings (`F1`, `F5`, `F13`, `F15`)

#### E.1 Unified Visual Grammar & Authored Sage Dark / Light Palette (`F1`)

**One Workbench, Two Densities (Compliant with `scripts/css-hygiene-policy.mjs`):**
- Shared foundation (`global.css`): mineral-sage neutral ramp, verdigris-sage teal accent, `Google Sans Flex` + monospace stack, unified focus ring (`var(--focus-ring)`), unified inner radius scale (`--radius-xs`..`--radius-pill`).
- **Editor chrome unification (`editor-visual-reference.css`, `editor-activity-bar.css`, `editor-highlight-language.css`, `workbench-chrome.css`):**
  - Keep `.center-region` full-bleed with crisp `--color-hairline-strong` edges (zero per-corner `border-top-left-radius` — honoring `css-hygiene-policy.mjs` `CORNER_RADIUS` ban!).
  - Upgrade 48px Editor activity rail buttons from `0px` to `36×36px` centered targets with `--radius-md` (`8px`) and a `3×18px` `--radius-pill` active indicator on the leading edge.
  - Upgrade Editor active tab top accent (`editor-highlight-language.css:9`) from `1px` -> `2px` (`inset 0 2px 0 var(--color-accent)`).
  - Style Editor inline review bar buttons with `--radius-sm` (`6px`) instead of `999px` pills; align docked `EditorChatPopover` header to `var(--tab-height)` (`35px`).
  - Remove hardcoded hex overrides (`--status-bar-fill: #1f1f1f` -> `var(--color-window)`, `--agent-pane-deletions: #fa423e` -> `var(--color-diff-delete)` in `workbench-chrome.css`, and redundant `font-family` override in `editor-visual-reference.css:14`).
- **Agent Card Top-Edge Step Misalignment Fix (`src/workbench/agent-shell.css`, `src/styles/chat-surface.css`):**
  - *Root cause (pixel-verified across `real-sage-01` & fractional Windows DPI):* `.agent-chat-center` (`agent-shell.css:93-96`) and `.agent-artifact-pane` (`agent-shell.css:202-208`) both draw `box-shadow: inset 0 0 0 0.5px var(--agent-card-edge);` underneath children. Inside `.agent-chat-center`, `.chat-surface` (`chat-surface.css:23`) paints an opaque `background: var(--agent-shell-center)` covering the top `0.5px` inset edge, whereas `.agent-artifact-pane .tab-strip` (`AgentArtifactPaneTabs.css:16`) is `background: transparent` so the `0.5px` edge shows through (anti-aliasing 1–2px at fractional DPI), creating a visible top-edge step between the Chat card and the right pane. Meanwhile `.workbench-sidebar-splitter--trailing` (`agent-shell.css:210-213`) paints `var(--workbench-card-fill)` with no top/bottom edge, and `.agent-artifact-pane`'s 4-sided inset shadow draws a stray vertical left seam inside the joined card.
  - *Exact fix:*
    1. Set `.workbench--agent .agent-chat-center .chat-surface { background: transparent; }` so `.agent-chat-center` owns the card fill and its top edge is never covered by child backgrounds.
    2. Replace the 4-sided `inset` box-shadow on joined panes with side-accurate outer/top/bottom hairlines (omitting the inner touching vertical edges of `.agent-chat-center` and `.agent-artifact-pane`), and add top/bottom hairlines to the joining splitter:
       ```css
       .workbench--agent
         .workbench__body:has(> .workbench-sidebar-splitter--trailing)
         .agent-chat-center {
         box-shadow:
           inset 0 0.5px 0 var(--agent-card-edge),
           inset 0 -0.5px 0 var(--agent-card-edge),
           inset 0.5px 0 0 var(--agent-card-edge);
       }
       .workbench--agent .workbench-sidebar-splitter--trailing {
         box-shadow:
           inset 0 0.5px 0 var(--agent-card-edge),
           inset 0 -0.5px 0 var(--agent-card-edge);
       }
       .workbench--agent
         .workbench__body:has(> .workbench-sidebar-splitter--trailing)
         .agent-artifact-pane:not(.agent-artifact-pane--maximized) {
         box-shadow:
           inset 0 0.5px 0 var(--agent-card-edge),
           inset 0 -0.5px 0 var(--agent-card-edge),
           inset -0.5px 0 0 var(--agent-card-edge);
       }
       ```
    3. Result: the top edge across **Chat + Splitter + Right Pane** forms one continuous, razor-straight line at 100%, 125%, 150%, and 200% Windows DPI with zero stray interior vertical seam (and stays 100% compliant with `scripts/css-highlight-policy.mjs`).

**Authored Sage Dark & Sage Light Core Token Table (`src/styles/global.css` — WCAG 2.1 AA Verified `>= 4.5:1` Text, `>= 3.0:1` UI):**

| Token | Sage Dark (`:root`, `[data-theme="dark"]`) | Sage Light (`[data-theme="light"]`) | Contrast Verification |
|---|---|---|---|
| `color-scheme` | `dark` | `light` | Native scrollbars & controls synced |
| `--color-window` (`--color-canvas`, `--color-panel`, `--title-bar-fill`, `--status-bar-fill`) | `#111413` | `#f2f4f2` | Mineral-sage slate vs studio paper |
| `--color-card` (`--agent-shell-center`, Editor active tab) | `#0a0c0b` | `#fcfdfc` | Calm figure/ground separation |
| `--color-raised` (`--color-surface`, `--agent-shell-user-bubble`) | `#161a18` | `#ffffff` | Popovers, settings cards, user bubbles |
| `--color-row-selected` (`--agent-shell-selected`) | `#202724` | `#e1e9e5` | Selected chat/tree/list rows |
| `--composer-fill` / `--composer-frame` | `#181d1b` / `#0f1211` | `#ffffff` / `#e9eeeb` | Single composer card + integrated location bar |
| `--color-hairline` / `--color-hairline-strong` | `rgb(232 245 240 / 7%)` / `11%` | `rgb(18 32 26 / 9%)` / `15%` | Crisp borders in both themes |
| `--color-text-primary` / `--color-text-secondary` | `#f4f6f5` / `#bcc5c0` | `#141a17` / `#3b4641` | 18.08:1 / 11.10:1 (Dark); 17.31:1 / 9.63:1 (Light) |
| `--color-text-muted` / `--color-text-placeholder` | `#8c9892` / `#85918b` | `#54615b` / `#5c6963` | >= 5.10:1 on selected row; >= 4.5:1 on composer |
| `--color-accent` / `--color-accent-hover` | `#52b3a8` / `#76ccc2` | `#1b6e66` / `#145750` | 6.08:1 / 10.45:1 (Dark); 4.90:1 / 8.21:1 (Light) |
| `--color-accent-muted` / `--color-accent-foreground` | `#1c3d39` / `#071413` | `#d4eae7` / `#ffffff` | 7.49:1 Dark / 6.05:1 Light on `--color-accent` |
| `--color-selection` | `#1f4743` | `#c4e2de` | Primary text: 9.48:1 Dark / 12.84:1 Light |
| **`--color-focus-ring`** (`--highlight-focus-edge`) | `var(--color-accent-hover)` (`#76ccc2`) | `var(--color-accent-hover)` (`#145750`) | **10.45:1 Dark / 8.21:1 Light** on card (2px solid) |
| `--color-success` / `--color-warning` / `--color-danger` | `#72ba76` / `#e8c04d` / `#ea6863` | `#256d34` / `#855900` / `#b82e2b` | All >= 4.85:1 on muted & base surfaces |
| `--diff-add` / `--diff-delete` | `#5fd17c` / `#f06e68` | `#1f6e38` / `#b82e2b` | 10.18:1 / 6.67:1 (Dark); 6.16:1 / 5.95:1 (Light) |
| `--color-brand-claude` / `codex` / `antigravity` | `#eb8a60` / `#75b4f7` / `#a78bfa` | `#c25124` / `#1d5fb8` / `#6441c4` | Distinct brand cues at AA contrast |
| `--doc-code-foreground` / `--doc-syntax-keyword` / `--doc-syntax-string` / `--doc-syntax-comment` | `#d1dad5` / `#c996eb` / `#9fd98a` / `#7d8b85` | `#1b2420` / `#7a35a6` / `#266b2e` / `#5d6b65` | Full `--doc-*` Light overrides live-sync CodeMirror with 0 view recreation |

- **Live Sync & Persistence (`uiAppearance.ts`, `uiAppearanceStore.ts`, `main.tsx`, `CodeMirrorEditorRuntime.ts`, `TerminalDock.tsx`, `AgentAppearanceSettings.tsx`, `src-tauri/src/settings_store.rs`):**
  - Extend `UiAppearance` with `theme: "dark" | "light" | "system"` (default `"dark"`).
  - Rust: generalize `table_has_column(conn, table, column)` in `src-tauri/src/settings_store.rs`, run idempotent `ALTER TABLE ui_appearance ADD COLUMN theme TEXT NOT NULL DEFAULT 'dark' CHECK (theme IN ('dark', 'light', 'system'))`, update `ui_appearance()` / `set_ui_appearance()` — **reuses existing `get_ui_appearance` / `set_ui_appearance` IPC with zero new commands**.
  - `projectUiAppearance`: sets `document.documentElement.dataset.theme`, `style.colorScheme`, manages a single `matchMedia("(prefers-color-scheme: light)")` listener when `"system"`, dispatches `CustomEvent("sage:theme-change", { detail: { theme: resolved } })`, writes disposable FOUC hint `localStorage["sage:resolved-theme"]` read by a 4-line helper in `src/main.tsx`, and calls `getCurrentWindow().setTheme(...)` in Tauri.
  - **CodeMirror:** Add `themeModeCompartment` in `CodeMirrorEditorRuntime.ts` reconfiguring `EditorView.theme({}, { dark: resolved === "dark" })` on `sage:theme-change`.
  - **xterm.js (`TerminalDock.tsx`):** Declare `--term-black`..`--term-bright-white` in `global.css` for Dark & Light; subscribe `followTheme` to `useUiAppearanceStore` + `sage:theme-change`; leave ANSI tokens `undefined` under `(forced-colors: active)`.
  - **UI Control (`AgentAppearanceSettings.tsx`):** Add segmented `Dark | Light | System` `<button role="radio" aria-checked>` control as row 1 of Appearance settings.

#### E.2 Unified Searchable Settings Architecture (`F5`, `F15`)

- **Preserves `AGENTS.md` Invariant:** Keep two thin hosts — `AgentSettingsSurface` (ModalDialog in Agent, `initialPage="appearance"`) and `SettingsSurface` (Editor Settings tab in Editor, `initialPage="editor"`) — sharing ONE `[NEW] src/features/settings/UnifiedSettingsBody.tsx` (~220 lines).
- **9 Globally Searchable, Per-Page Lazy Sections (`src/domain/settingsNavigation.ts`):**
  1. `appearance` (`Appearance`)
  2. `editor` (`Editor` — lazy `SettingsEditorPage`)
  3. `keyboard` (`Keyboard Shortcuts` — lazy `SettingsKeyboardPage` + `SettingsBrowserShortcuts`, displaying all updated Global/Agent/Editor/Browser chords!)
  4. `harnesses` (`Harnesses` — lazy `AgentHarnessSettings`; mounts lazy `AgentSettingsExecution` boundary ONLY when `activePage === "harnesses" | "chats"`, so Editor Settings NEVER pulls Agent/Harnesses chunks!)
  5. `chats` (`Chats` — lazy `AgentChatSettings`)
  6. `voice` (`Voice` — lazy `AgentVoiceSettings`)
  7. `browser` (`Browser` — lazy `AgentBrowserSettings`)
  8. `passwords` (`Passwords` — lazy `SettingsPasswordsPage`)
  9. `data` (`Data` — lazy `AgentArchivedSettings` / local data cleanup; `"Archived chats"` removed from Settings left-nav per Workstream D)
- **Layout & Copy (`settings-surface.css`, `src/domain/editorSettingsCopy.ts`):**
  - Center `.unified-settings` at `max-width: 940px; margin-inline: auto;` with `200px` nav (`152px` at `<= 760px`), bounded `640px` search bar + `.settings-card` containers (`grid-template-columns: minmax(0, 1fr) auto; gap: var(--space-4)` — eliminates the 1,540px search bar and ~600px horizontal gulf).
  - Delete dead-end `.settings-surface__scope` text (`"Editor settings. Agent settings open from Agent mode."`) and `"Editor settings >"` exit link in `AgentSettingsSurface.tsx`.
  - Rewrite all 24 tautological/terse descriptions in `EDITOR_SETTING_COPY` (`src/domain/editorSettingsCopy.ts`) so zero descriptions restate their label (e.g., `editor.lineHeight`: `"Vertical spacing between lines, as a multiple of font size."`, `editor.highlightActiveLine`: `"Adds a subtle background tint to the line containing the cursor."`, `editor.indentGuides`: `"Draws subtle vertical guides at each indentation level."`, `editor.autoClosingBrackets`: `"Automatically inserts matching brackets and quotes while typing."`, `files.trimTrailingWhitespace`: `"Removes trailing spaces and tabs from lines when saving a file."`).

#### E.3 Editor Tab Strip Overflow, Tab Identity, SCM Row Width & `Problems` Gap (`F13`)

1. **Trailing Tab-Overflow Picker (`TabStrip.tsx`, `useResourceTabStrip.ts`, `[NEW] lazy TabOverflowPicker.tsx`, `[NEW] tabBatchClose.ts`):**
   - `useResourceTabStrip` tracks `isOverflowing` (`scrollWidth - clientWidth > EDGE_TOLERANCE_PX`).
   - Render trailing `.tab-strip__overflow` button after `.tab-strip__scroll` whenever `visibleTabs.length > 0`: subtle `ChevronDown` at rest, compact tabular count `42 ▾` + left hairline divider when overflowing.
   - Lazy `TabOverflowPicker.tsx` (~190 lines, `MenuPopover` `role="dialog"`, `min(340px, calc(100vw - 24px))`): filter input (`aria-activedescendant` keyboard navigation), `role="listbox"` showing kind icon, title + `(Diff)` tag, muted folder path, dirty dot, active indicator, hover/focus `X` close, plus `Close Saved` / `Close Others` batch actions sharing extracted `src/workbench/tabBatchClose.ts` with `TabContextMenu.tsx`.
2. **Diff vs. File Tab Identity & Basename Disambiguation (`TabStrip.tsx`, `[NEW] tabDisambiguation.ts`):**
   - Diff tabs render `<span className="tab__kind-tag" aria-hidden="true">Diff</span>` + `aria-label="${tab.title} (Diff)"`.
   - `disambiguateTabFolders(tabs)` computes shortest unique trailing directory segment when 2+ tabs of the same `kind` share `tab.title`, rendering muted `.tab__dir-hint`.
3. **Source Control Row Truncation Fix (`SourceChangeRow.tsx`, `src/styles/source-control-changes.css`):**
   - Under `@media (hover: hover)`: change resting `.source-change-row` grid to `minmax(0, 1fr) auto` (reclaiming ~72px for readable file paths!), and position `.source-change__actions:not(:has(.source-change__resolve))` as a trailing fade-gradient overlay anchored immediately left of `.source-change__status`, revealed smoothly on `:hover` / `:focus-within` with zero layout shift. Keep conflict `Ours`/`Theirs` inline and keep `@media (hover: none)` inline.
4. **`Problems` Tool Rail Resolution (`RightSidebar.tsx`, `AGENTS.md`):**
   - **Default (Recommended):** Sage currently has zero diagnostics backend and `RightSidebar.test.tsx:37` enforces exposing only backed tools. Update `AGENTS.md` to clarify `"Explorer, Search, Git, Outline (and Problems once a diagnostics backend is admitted)"` and track a separate diagnostics-backend ticket.
   - **Contingency (if owner requires `Problems` now):** Bounded `src/app/diagnosticsStore.ts` (max 500 entries, sourced from active Lezer syntax error nodes + Git merge conflicts) + lazy `ProblemsSurface.tsx` registered on `RightSidebar.tsx`.

---

### Workstream F: Copy Alignment, Shared Model Formatter, Empty States & Detector Cleanup (`F11`, `F16`, `F17`, `F18`)

#### F.1 Canonical Terminology & Shared Model Formatter (`F11`)

- **Shared Pure Formatter (`[NEW] src/domain/modelDisplayName.ts`, ~80 lines; re-exported from `src/features/chat/composerModelName.ts`):**
  - Exports `formatModelDisplayName(raw, { sessionConfig?, knownModels? })` and `formatEffortDisplayName(raw, sessionConfig?)`.
  - Resolution order: (1) exact `sessionConfig.configOptions` (`"model"`) choice name, (2) exact or unique family match in `knownModels` (resolving `"opus"` -> `"Claude Opus 4.5"` when active/catalogued), (3) deterministic humanization (`^(opus|sonnet|haiku)...` -> `"Claude <Family>..."`, `claude-*`, `gpt-*`, `gemini-*`, `o[134]*`, Title-Case fallback).
  - Consumed uniformly by `ChatHarnessControls.tsx`, `AgentResourcesPopover.tsx`, `SubagentSurface.tsx`, `DelegatedSubthreads.tsx`, and `ChatHome.tsx`.
- **Mandatory Copy Alignments (`CONTEXT.md`):**
  - `AgentRailSections.tsx:342,360,365`: `"Conversations"` -> `"Chats"`, `"New conversation"` -> `"New chat"`.
  - `AgentRailOptionsPopover.tsx:129`: `"Sort Conversations"` -> `"Sort Chats"`.
  - `SettingsKeyboardPage.tsx:11` & `keymapDescriptions.ts:12`: `"Agents"` -> `"Agent mode"`.
  - Right-pane canonical name across `AgentArtifactCollapsedPane.tsx`, `AgentArtifactPane.tsx`, `AgentArtifactTabStrip.tsx`, `AgentArtifactPaneControls.tsx`, `AgentWorkbenchBodyView.tsx`: sentence-case **`Files & preview`** (`"Show files & preview"`, `"Hide files & preview"`, `aria-label="Files & preview"`, `aria-label="Files & preview tabs"`, `aria-label="Resize files & preview"`).

#### F.2 Enriched Empty States (`F16`)

- **`ChatHome.tsx` (`chat-home.css`, `NewChatDraftSurface.tsx`, `ChatTranscript.tsx`):**
  - Displays `<SageMark />`, `"What should we work on?"`, context pill (`ProjectScopeChip` + formatted `Harness · Model`), max **3** non-auto-sending starter pills (`"Explain this codebase"`, `"Review uncommitted changes"`, `"Help debug an issue"` — clicking fills & focuses composer), and orientation hint with dynamic `<kbd>` badges from `keymapRegistry.ts`: `"Switch to Editor "` `<kbd>Ctrl+Shift+E</kbd>` `" · Command Palette "` `<kbd>Ctrl+Shift+P</kbd>`.
- **`EditorWelcome.tsx` (`editor-interactions.css`, `src/app/editorHistory.ts`):**
  - Action list with dynamic `<kbd>` hints: `Browse files` (`toggleSidebar`), `Quick Open file` (`quickOpen`), `Command Palette` (`commandPalette`), `Switch to Agent` (`toggleWindowMode`: `Ctrl+Shift+E`).
  - Bounded **Recent** files list (<= 5 entries via new pure `recentEditorFiles(projectId, 5)` helper in `src/app/editorHistory.ts`).
  - Clickable inline `"Settings"` link (`Ctrl+,`) opening Unified Settings.

#### F.3 Impeccable Detector True-Positive Cleanup (`F17`, `F18`)

- **`F17` (`nested-cards` on `.chat-dock-shell` -> `.chat-dock`):**
  - In `ChatComposerRegion.tsx:179-191`: move `{newChat && !hidden ? <LocationPart ... /> : null}` **inside** `.chat-dock.surface.surface--dock` as its first child; remove painted outer wrapper `.chat-dock-shell` (if retained as a layout hook for tests, set `padding: 0; border: 0; border-radius: var(--radius-none); background: transparent; box-shadow: none;`).
  - In `surface.css` / `composer-surface.css`: `.surface--dock` uses `--surface-radius: var(--radius-xl)` (`16px`) and `.chat-dock > .composer-location` renders as an integrated `32px` top strip with `border-bottom: 1px solid var(--color-hairline)`. Result: **0** `nested-cards` findings.
- **`F18` (`side-tab` on `.project-chat-row--active` & `.tree__row--selected` + `--font-size-count`):**
  - Remove `box-shadow: inset 2px 0 0 var(--color-accent)` from `.project-chat-row--active` (`chat-navigation-surface.css:23-26`) and remove `--row-selected-shadow` / inset left `box-shadow` from `.tree__row--selected` (`explorer-surface.css:133-137`, `editor-visual-reference.css:129-130`).
  - Replace with a non-clipping inset floating pill via `::after` (`position: absolute; left: 3px; top: 7px; bottom: 7px; width: 2.5px; border-radius: var(--radius-pill); background: var(--color-accent);` — `.tree__row::before` owns indent guides so `::after` has zero collision; `forced-colors: active` uses `Highlight`).
  - In `src/styles/global.css:343`: bump `--font-size-count: 10px;` -> **`11px`**.

---

## 4. Cross-Cutting Invariants, Policy Gates, Bundle Budgets & Rust/SQLite Boundaries

### 4.1 Automated Policy Gates Enforced by `npm run check`

Every implementer MUST observe these exact automated repo policies verified in `scripts/check-policy.mjs`:

| Policy Script | Enforced Rule | Spec Guardrail |
|---|---|---|
| `scripts/css-hygiene-policy.mjs` | 1. **No raw hex/rgb colors** outside `global.css` (and `browser-device.css` / `workbench-chrome.css`).<br>2. **No raw `border-radius` values** outside `global.css` (must be `var(--radius-*)`, including `var(--radius-none)` instead of `0`).<br>3. **No per-corner radius longhands** (`border-top-left-radius`, etc.) unless value is `var(--radius-none)`.<br>4. **No raw `z-index` integers** (must use `var(--z-*)`).<br>5. **No `!important`** outside `prefers-reduced-motion: reduce` or `forced-colors: active`. | All Dark/Light colors live in `global.css`; Editor `.center-region` stays crisp full-bleed (no `border-top-left-radius`); `.chat-dock-shell` uses `var(--radius-none)` or is removed. |
| `scripts/css-highlight-policy.mjs` | Forbids literal `outline: 2px|3px ...` and 4-length zero-blur `box-shadow: 0 0 0 2px|3px` outside `@media (forced-colors: active)`. | Always write `outline: var(--focus-ring)` (`--focus-ring-width: 2px` in `global.css`) and `1px` body outline / 3-length directional top hairline (`inset 0 2px 0`) on focused split panes. |
| `scripts/css-scale-policy.mjs` | Forbids literal `font-size: Npx` outside `global.css` AND restricts `@media (min/max-width)` strictly to **`640px`, `760px`, `960px`**. | Use `var(--font-size-*)` everywhere; use `@container` queries (`380px`, `420px`) for all pane-specific width adaptations. |
| `scripts/css-token-policy.mjs` | Every `var(--x)` without fallback must be defined in CSS or set by literal name in script. | Define all new tokens (`--color-focus-ring`, `--term-*`, etc.) in `global.css`. |
| `scripts/css-inline-control-policy.mjs` | Forbids `position: absolute` with `left/right: ±100%` beside parent. | `SourceChangeRow` overlay stays strictly inside parent (`right: calc(var(--editor-scm-decoration-size) + var(--space-1))`). |
| `scripts/workbench-transport-parity.mjs` | **`BootstrapSnapshot` fields are FROZEN.** | Do **NOT** add `agentChatSplit` to `BootstrapSnapshot`; hydrate via `get_agent_chat_split(projectId)` on project ready. |
| `scripts/verify-web-bundle.mjs` + `docs/performance/budgets.json` | Strict masked gzip budgets:<br>• `initial`: **97,452 B** (~485 B margin)<br>• `agentOneChat`: **207,700 B**<br>• `editorShell`: **187,377 B**<br>• `editorDiff`: **190,521 B**, `editorFile`: **289,989 B**<br>• `webTotalJsGzipBytes`: **461,200 B**<br>• Individual `lazyFeatureChunks` caps (e.g. `ProjectChatNavigation.tsx` 3,500 B, `AgentArchivedSettings.tsx` 1,820 B). | Keep `QuickOpenHost`, `openAgentInEditor.ts`, `AgentSplitChatPicker`, `AgentArchivedChatsView`, `RailStatusPopover`, `UnifiedSettingsBody`, `TabOverflowPicker` strictly off `initial` & `agentOneChat` static closures (lazy dynamic imports / `vite.config.ts` `deferred-js`). Run `npm run build && npm run test:web-bundle` at the end of EVERY phase. |

### 4.2 Module Size Watchpoints (`< 400` Non-Comment Lines Rule)

| Existing File | Current Lines | Required Strategy to Stay Within Budget |
|---|---|---|
| `src/workbench/Workbench.tsx` | 391L | Keep `returnToAgentMode` & `AgentRightPaneStateController` in `workbenchWindowMode.ts`; keep `Workbench.tsx` delta `<= +8L`. |
| `src/workbench/AgentArtifactPane.tsx` | 395L | Deleting `onToggleFullView` / `maximized` subagent props offsets the focused-chat context chip (`net ~0L`). |
| `src/workbench/AgentRailSections.tsx` | 386L | Put inline Archived view in dedicated lazy `[NEW] AgentArchivedChatsView.tsx` (`net ~+6L`). |
| `src/workbench/AgentChatPanes.tsx` | 372L | Put split state/persistence/slot logic in `[NEW] agentChatSplitStore.ts` and header picker in `[NEW] AgentSplitChatPicker.tsx`. |
| `src/features/chat/acp/TurnEditSummary.tsx` | 372L | Delegate trailing button directly to `openAgentInEditor` (`net +4L`). |
| `src/features/diff/ChangesSurface.tsx` | 416L | Removing `.changes-pane__hint` & delegating to `openAgentInEditor` **shrinks** file by ~20L (below 400L!). |
| `src/features/quickOpen/QuickOpen.tsx` | 433L | Extract `focusBack` / mode-aware `openMatch` helper if diff exceeds 10L so file trends down below 400L. |

### 4.3 Rust / SQLite Boundary Summary

- **Exact Cargo package name:** `sage` (`src-tauri/Cargo.toml`: `name = "sage"`). Always run `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test -p sage ...`.
- **Only TWO durable schema additions across the entire redesign:**
  1. `ui_appearance` table (`src-tauri/src/settings_store.rs`): idempotent `ALTER TABLE ui_appearance ADD COLUMN theme TEXT NOT NULL DEFAULT 'dark' CHECK (theme IN ('dark', 'light', 'system'))`, exposed through existing `get_ui_appearance` / `set_ui_appearance` commands (zero new IPC commands).
  2. `agent_chat_splits` STRICT table (`[NEW] src-tauri/src/settings_store/agent_chat_split.rs`): bounded 32-project LRU table with 3 typed commands (`get_agent_chat_split`, `set_agent_chat_split`, `clear_agent_chat_split`).
- **Zero generic shell or filesystem IPC commands; Tauri CSP untouched.**

---

## 5. Phased Implementation Roadmap (Phase 1 -> Phase 6)

```mermaid
flowchart LR
    P1["Phase 1: Shell Anchors,\nGlobal Keys & P0 A11y\n(F2, F6, F14)"] --> P2["Phase 2: Unified Review Bridge\n& Companion Chat\n(F3, F4, F12)"]
    P2 --> P3["Phase 3: Quick-Peek Right Pane,\nLeft Rail & Overview/Launcher\n(F7, F8, F10, F16-partial)"]
    P3 --> P4["Phase 4: Explicit Persistent\n2-Chat Split (Rust + UI)\n(F9)"]
    P1 --> P5["Phase 5: Sage Dark/Light Palette,\nUnified Settings & Editor Polish\n(F1, F5, F13, F15)"]
    P4 --> P6["Phase 6: Copy/Model Formatter,\nEmpty States & Detector Cleanup\n(F11, F16, F17, F18)"]
    P5 --> P6
```

*(Phases 2–4 and Phase 5 can proceed sequentially on a single writer checkout in numerical order 1 -> 2 -> 3 -> 4 -> 5 -> 6 per `AGENTS.md`'s single-writer rule; Phase 1 MUST land first because every later phase depends on stable TitleBar anchors, global shortcuts, and `2px` focus ring tokens.)*

### Phase 1 — TitleBar Pixel Lock, Global Shortcuts & P0 Accessibility (`F2`, `F6`, `F14`)
- **Files:** `TitleBar.tsx`, `TitleBarEditorControls.tsx`, `workbenchWindowMode.ts`, `Workbench.tsx`, `workbench-chrome.css`, `agent-shell.css`, `workbench-window-mode.css`, `editor-visual-reference.css`, `keymapRegistry.ts`, `keymapDescriptions.ts`, `useWorkbenchKeys.ts`, `AgentToolsProvider.tsx`, `paletteCommands.ts`, `QuickOpenHost.tsx`, `QuickOpen.tsx`, `RightSidebar.tsx`, `SettingsSurface.tsx`, `settingsPageRequest.ts`, `global.css`, `composer-surface.css`.
- **Acceptance Gates:**
  - `npm run check` passes (including `css-highlight-policy`, `css-hygiene-policy`, `verify-web-bundle`).
  - Live `sage.exe` check: clicking `Editor` moves `[Agent | Editor]` by `0px` and `Toggle Left Sidebar` stays at `x = 8px`; `Ctrl+Shift+E` toggles modes globally; `Ctrl+Shift+P` / `Ctrl+P` work in both modes; Windows UIA confirms `RadioButton` invoke on `[Agent | Editor]`, no `menubutton` on `RightSidebar`, crisp `2px` `#75b4f7` focus rings, and no `autoFocus` hijack when arrowing onto `Settings` tab.

### Phase 2 — Unified Agent <-> Editor Review Bridge & Companion Chat (`F3`, `F4`, `F12`)
- **Depends on:** Phase 1.
- **Files:** `[NEW] src/app/openAgentInEditor.ts`, `openAgentArtifact.ts`, `agentArtifactFollowStore.ts`, `useAgentArtifactFollowLifecycle.ts`, `workbenchWindowMode.ts`, `Workbench.tsx`, `AgentWorkbenchBody.tsx`, `TurnEditSummary.tsx`, `ChangesSurface.tsx`, `editorReviewScopeStore.ts`, `ActiveEditorCanvas.tsx`, `EditorDiffReviewBar.tsx`, `SourceControlScopeBar.tsx`, `EditorChatPopover.tsx`, `editorChatPopoverResize.ts`, `editor-review.css`, `leanIconNodes3.ts`, `useComposerToolbarFit.ts`, `chat-container-controls.css`, `SessionNoticeStripUsageBanner.tsx`, `vite.config.ts`.
- **Acceptance Gates:**
  - `npm run check` passes (`openAgentInEditor.seam.test.ts`, `openAgentArtifact.seam.test.ts`, `editorReviewFlow.test.tsx`, `useComposerToolbarFit` tests, bundle budgets).
  - Live `sage.exe` check: in-chat clicks peek in Agent; all `Open in Editor` paths enter `EditorReviewSession`; review bar & `Back to Agent` persist across File/Diff/Settings/Welcome tabs; zero duplicate `Chat` button in pill mode; closed popover recovers on File tabs via `Show Chat`; `SourceControlScopeBar` `X` clears filter only; `Back to Agent` restores right-pane state twice consecutively; `EditorChatPopover` shows `Opus 5.5 ▾` at `320px`, `PictureInPicture2` icon, `35px` docked header, `Escape` minimize on floating & docked, keyboard `nw` resize, and `sr-only` working/idle announcements.

### Phase 3 — Slim Quick-Peek Right Pane, Left Rail & `Overview` vs. `+` Launcher (`F7`, `F8`, `F10`, `F16` partial)
- **Depends on:** Phase 2.
- **Files:** `ChangesToolbar.tsx`, `ChangesSurface.tsx`, `changes.css`, `AgentArtifactHeader.tsx`, `[DELETE] AgentArtifactOpenMenu.tsx`, `AgentArtifactPane.tsx`, `registeredSurfaces.tsx`, `FileSurface.tsx`, `FileSurfaceContent.tsx`, `ImageFileSurface.tsx`, `agent-right-pane.css`, `SubagentSurface.tsx`, `SubagentChildTranscript.tsx`, `AgentTaskSubagentSummary.tsx`, `AgentToolPanel.tsx`, `workbench-window-mode.css`, `AgentIconRail.tsx`, `agentPanelView.ts`, `[NEW] AgentArchivedChatsView.tsx`, `LeftSidebar.tsx`, `AgentRailSections.tsx`, `TitleBar.tsx`, `ProviderUsageRings.tsx`, `agent-rail-surface.css`, `AgentResourcesPopover.tsx`, `AgentPaneLauncher.tsx`, `BrowserNewTab.tsx`, `AgentArtifactCollapsedPane.tsx`, `AgentArtifactPaneControls.tsx`, `AgentWorkbenchBodyView.tsx`.
- **Acceptance Gates:**
  - `npm run check` passes.
  - Live `sage.exe` check: `ChangesToolbar` is 1 non-wrapping `36px` row (`View options` unclipped, empty scope hides stepper & offers fallback CTA); File peek has 1 slim `36px` bar with 1-click `Open in Editor` and zero duplicate `FileEditorHeader`; Subagent has single expand toggle & sticky `36px` bar; single `Search` button when sidebar expanded (appears in TitleBar when collapsed); `Archived chats` renders inline paginated sidebar view; bottom rail shows single `Harnesses & Host` summary ring opening `RailStatusPopover`; `Overview` and `+` Launcher are strictly separated with zero disabled `Side chat` tile.

### Phase 4 — Explicit-User-Only Persistent 2-Chat Split (`F9`)
- **Depends on:** Phase 2 & Phase 3.
- **Files:** `[NEW] src-tauri/src/settings_store/agent_chat_split.rs`, `src-tauri/src/settings_store.rs`, `src-tauri/src/settings_commands.rs`, `src-tauri/src/ipc_commands.rs`, `[NEW] src/workbench/agentChatSplitStore.ts`, `[NEW] src/workbench/AgentSplitChatPicker.tsx`, `AgentChatPanes.tsx`, `AgentChatPane.tsx`, `AgentChatCenterHeader.tsx`, `AgentTaskHeader.tsx`, `AgentChatSplitter.tsx`, `ProjectChatNavigation.tsx`, `ProjectChatActionPopover.tsx`, `TranscriptSelectionPopover.tsx`, `SideChatChrome.tsx`, `keymapRegistry.ts`, `useWorkbenchKeys.ts`, `paletteCommands.ts`, `agent-chat-panes.css`.
- **Acceptance Gates:**
  - `cargo fmt --check && cargo clippy --all-targets && cargo test -p sage settings_store::agent_chat_split` passes.
  - `npm run check` passes (including `workbench-transport-parity` confirming `BootstrapSnapshot` untouched, plus multi-turn concurrent streaming & cross-chat isolation tests).
  - Live `sage.exe` check: zero auto-splitting on new chat/subagent/project switch; explicit open via sidebar hover, menu, header picker, and `Ctrl+\`; drag splitter, swap, focus switching updates right pane (`For: <Chat>`) & `Open in Editor` cleanly; shrink `< 860px` container width shows switcher pill & unmounts hidden pane; widen restores; app restart restores persisted pair from SQLite; archiving paired chat clears split; `"Ask about selection"` shows visible `Temporary` badge and never creates 3 panes.

### Phase 5 — Sage Dark/Light Visual System, Unified Settings & Editor Polish (`F1`, `F5`, `F13`, `F15`)
- **Depends on:** Phase 1 (can follow Phase 4 cleanly).
- **Files:** `global.css`, `surface.css`, `editor-visual-reference.css`, `editor-activity-bar.css`, `editor-highlight-language.css`, `workbench-chrome.css`, `agent-shell.css`, `chat-surface.css`, `editor-review.css`, `uiAppearance.ts`, `uiAppearanceStore.ts`, `main.tsx`, `CodeMirrorEditorRuntime.ts`, `TerminalDock.tsx`, `AgentAppearanceSettings.tsx`, `src-tauri/src/settings_store.rs`, `[NEW] src/features/settings/UnifiedSettingsBody.tsx`, `AgentSettingsSurface.tsx`, `SettingsSurface.tsx`, `agentSettingsState.ts`, `settingsNavigation.ts`, `editorSettingsCopy.ts`, `settings-surface.css`, `agent-settings.css`, `SettingsKeyboardPage.tsx`, `TabStrip.tsx`, `[NEW] TabOverflowPicker.tsx`, `[NEW] tabBatchClose.ts`, `[NEW] tabDisambiguation.ts`, `TabContextMenu.tsx`, `useResourceTabStrip.ts`, `SourceChangeRow.tsx`, `source-control-changes.css`, `AGENTS.md` (if `Problems` deferral approved).
- **Acceptance Gates:**
  - `cargo fmt --check && cargo clippy --all-targets && cargo test -p sage settings_store` passes (including legacy DB migration without `theme` column).
  - `npm run check` passes (`themeTokens.test.ts` WCAG AA Dark + Light matrix, `TerminalDock.theme.test.tsx`, `SettingsSurface.test.tsx`, `AgentSettingsSurface.test.tsx`, `TabStrip.overflow.test.tsx`, `verify-web-bundle` confirming Editor Settings never loads `agent-workbench`).
  - Live `sage.exe` check: live `Dark` / `Light` / `System` toggle updates shell, CodeMirror, and xterm.js with zero flicker and persists across reload; Agent joined card top edge across Chat + Splitter + Right Pane aligns on one razor-straight horizontal line at 100%/125%/150%/200% DPI with zero interior vertical seam; both Settings hosts render 9 searchable pages in `640px` cards with zero tautological descriptions; 40-tab Editor strip shows overflow count & searchable picker; Diff tabs show `Diff` badge & duplicate basenames show folder hints; SCM rows stay readable at rest and reveal actions smoothly on hover/focus.

### Phase 6 — Shared Model Formatter, Copy Alignment, Empty States & Impeccable Detector Cleanup (`F11`, `F16`, `F17`, `F18`)
- **Depends on:** Phases 3, 4, 5.
- **Files:** `[NEW] src/domain/modelDisplayName.ts`, `composerModelName.ts`, `ChatHarnessControls.tsx`, `AgentResourcesPopover.tsx`, `SubagentSurface.tsx`, `AgentRailSections.tsx`, `AgentRailOptionsPopover.tsx`, `AgentArtifactCollapsedPane.tsx`, `AgentArtifactPane.tsx`, `AgentArtifactTabStrip.tsx`, `ChatHome.tsx`, `chat-home.css`, `NewChatDraftSurface.tsx`, `ChatTranscript.tsx`, `EditorWelcome.tsx`, `editor-interactions.css`, `editorHistory.ts`, `ChatComposerRegion.tsx`, `composer-surface.css`, `chat-navigation-surface.css`, `explorer-surface.css`, `global.css`.
- **Acceptance Gates:**
  - `npm run check` passes (`modelDisplayName.test.ts`, `ChatHome.test.tsx`, `EditorWelcome.test.tsx`, updated copy tests).
  - Re-run `impeccable detect` + live desktop screenshots: **0** `nested-cards` findings on `.chat-dock`, **0** `side-tab` findings on `.project-chat-row--active` / `.tree__row--selected`, **0** `--font-size-count` < 11px warnings, zero raw lowercase `"opus"` anywhere, zero `"Conversations"` / `"Agents"` copy drift.

---

## 6. Master Verification & Live QA Matrix

### 6.1 Automated Test & Gate Commands

| Layer | Exact Command | Mandatory Checks |
|---|---|---|
| **Frontend Full Gate** | `npm run check` | Prettier, ESLint, Vitest unit/seam suite (faking native IPC edge ONLY), performance budgets, `vite build --mode desktop-native`, `verify-web-bundle`, `check:policy` (all 5 CSS policies + transport parity + CSP). |
| **Rust / SQLite Gate** | `cargo fmt --check` (in `src-tauri`), `cargo clippy --all-targets`, `cargo test -p sage settings_store` | `agent_chat_splits` CRUD/validation/32-project LRU cap; `ui_appearance.theme` round-trip & legacy `ALTER TABLE` migration. |
| **Static Design Hygiene** | `impeccable detect` | 0 true positives (`nested-cards`, `side-tab`, tiny count font, contrast). |

### 6.2 Mandatory Live Desktop QA Matrix (`sage.exe` — `AGENTS.md`)

Launch real backend (`npm run dev -- --port <port>` / `sage.exe`), interactively click/hover/keyboard-navigate every added or modified surface, and inspect screenshots across **all 8 viewport × theme cells**:

| Test Scenario | Desktop (`1440×900` / `1872×1080`) | Narrow (`960×720` & `640×720`) | Dark & Light Themes | Multi-State / Lifecycle / UIA Check |
|---|---|---|---|---|
| **TitleBar & Global Keys (`F2, F6, F14`)** | `0px` shift on `[Agent \| Editor]` & `Toggle Left Sidebar` across toggles | `Toggle Left Sidebar` stays visible top-left at `640px` | Crisp `2px` focus rings on both surfaces | Windows UIA (`agent-desktop`): `RadioButton` invoke succeeds; `Ctrl+Shift+E` / `Ctrl+Shift+P` / `Ctrl+P` work in both modes |
| **Direction 1 Review Loop (`F3, F4, F12`)** | Peek -> `Open in Editor` -> File tab -> Pill -> Close -> `Show Chat` -> Dock (`35px` align) -> SCM `X` -> `Back to Agent` | Docked popover overlay at `<= 760px`; `320px` popover preserves `Opus 5.5 ▾` | Review bar, pill & docked card contrast AA | Repeat full loop **twice**; verify **cross-chat isolation** (Chat A -> Chat B); verify active streaming turn announces `"working"` -> `"idle"` via `sr-only` `role="status"`; verify `Escape` minimizes floating & docked + `nw` keyboard resize |
| **Persistent 2-Chat Split (`F9`)** | Sidebar hover, menu, header picker, `Ctrl+\`, drag splitter, swap, `X` unsplit | `< 860px` container collapses to 1 pane + switcher pill; widen restores | Top `2px` accent bar + `1px` body outline clear in both | Stream turns in **both panes concurrently**; switching focus updates right pane (`For: <Chat>`) with 0 artifact bleed; restart app confirms SQLite restore; `"Ask about selection"` stays `<= 2` panes & restores split on close |
| **Quick Peek, Rail, Overview & Launcher (`F7, F8, F10, F16`)** | 1-row `36px` `ChangesToolbar` & `AgentArtifactHeader`; single `Search`; inline `Archived chats`; grouped `Harnesses & Host` popover | `@container` folds `Open in Editor` label cleanly `< 380px`/`420px`; zero popover clipping | All popovers, empty states & disabled reasons legible | Empty `Changes` scope hides stepper & offers fallback CTA; File in Agent hides `FileEditorHeader`, same File in Editor shows it; 50-row archived pagination + restore/delete |
| **Settings, Tabs, SCM & Terminal (`F1, F5, F13, F15, F17, F18`)** | Both Settings hosts `640px` cards, 9 searchable pages; 40-tab overflow picker; SCM hover overlay; CodeMirror & xterm live theme flip; joined Agent Chat + Splitter + Right Pane top edge razor-straight (no 1–2px step) | Settings nav `152px` at `<= 760px`; Tab overflow picker fits `640px` viewport | Live `Dark` -> `Light` -> `System` across shell, CodeMirror, xterm ANSI-16 | Arrow across `TabStrip` onto `Settings` (no `autoFocus` hijack); `Close Saved`/`Close Others` respects dirty dialog; 0 `nested-cards` & 0 `side-tab` artifacts; verify top-edge hairline at 100%/125%/150%/200% DPI |

---

## 7. Complete Critique Traceability Matrix (`F1`–`F18`)

| ID | Pri | Workstream | Phase | Primary Files | Verification Gate |
|---|---|---|---|---|---|
| **F1** | P1 | E (E.1) | Phase 5 | `global.css`, `editor-visual-reference.css`, `editor-activity-bar.css`, `editor-highlight-language.css`, `workbench-chrome.css`, `agent-shell.css`, `chat-surface.css`, `uiAppearance.ts`, `uiAppearanceStore.ts`, `CodeMirrorEditorRuntime.ts`, `TerminalDock.tsx`, `AgentAppearanceSettings.tsx`, `src-tauri/src/settings_store.rs` | `themeTokens.test.ts` (Dark+Light AA), `TerminalDock.theme.test.tsx`, `cargo test -p sage settings_store`, live Dark/Light/System + 100%/125%/150%/200% DPI joined-card top-edge screenshots |
| **F2** | P0 | A (A.1) | Phase 1 | `TitleBar.tsx`, `TitleBarEditorControls.tsx`, `workbench-chrome.css`, `agent-shell.css`, `workbench-window-mode.css`, `editor-visual-reference.css` | `TitleBar.test.tsx`, live `0px` pixel-lock check across modes & `640px` width |
| **F3** | P0 | B (B.1) | Phase 2 | `[NEW] openAgentInEditor.ts`, `openAgentArtifact.ts`, `agentArtifactFollowStore.ts`, `useAgentArtifactFollowLifecycle.ts`, `AgentWorkbenchBody.tsx`, `TurnEditSummary.tsx`, `ChangesSurface.tsx` | `openAgentArtifact.seam.test.ts`, `openAgentInEditor.seam.test.ts`, live 7-path audit |
| **F4** | P0 | B (B.2) | Phase 2 | `ActiveEditorCanvas.tsx`, `EditorDiffReviewBar.tsx`, `SourceControlScopeBar.tsx`, `EditorChatPopover.tsx`, `editorReviewScopeStore.ts`, `workbenchWindowMode.ts`, `useAgentArtifactFollowLifecycle.ts` | `editorReviewFlow.test.tsx` (File/Diff/Settings tabs, 0-file, pill dedup, non-destructive `X`, 2× return round-trip, cross-chat isolation) |
| **F5** | P1 | E (E.2) | Phase 5 | `[NEW] UnifiedSettingsBody.tsx`, `AgentSettingsSurface.tsx`, `SettingsSurface.tsx`, `settingsNavigation.ts`, `agentSettingsState.ts`, `RightSidebar.tsx` | `SettingsSurface.test.tsx`, `AgentSettingsSurface.test.tsx`, `verify-web-bundle` (Editor Settings chunk isolation) |
| **F6** | P1 | A (A.2) | Phase 1 | `keymapRegistry.ts`, `keymapDescriptions.ts`, `useWorkbenchKeys.ts`, `AgentToolsProvider.tsx`, `paletteCommands.ts`, `Workbench.tsx`, `QuickOpenHost.tsx`, `QuickOpen.tsx` | `keymapRegistry.test.ts` (0 collisions), `useWorkbenchKeys.test.tsx`, `paletteCommands.test.ts`, live `Ctrl+Shift+E`/`Ctrl+Shift+P`/`Ctrl+P` check |
| **F7** | P1 | D (D.1) | Phase 3 | `ChangesToolbar.tsx`, `ChangesSurface.tsx`, `changes.css` | `ChangesSurface.test.tsx` (1-row `36px`, scope/view popovers, empty fallback CTA), live narrow-pane screenshot |
| **F8** | P1 | D (D.2) | Phase 3 | `AgentArtifactHeader.tsx`, `[DELETE] AgentArtifactOpenMenu.tsx`, `registeredSurfaces.tsx`, `FileSurface.tsx`, `FileSurfaceContent.tsx`, `ImageFileSurface.tsx`, `SubagentSurface.tsx`, `AgentArtifactPane.tsx`, `agent-right-pane.css`, `workbench-window-mode.css` | `AgentArtifactHeader.test.tsx`, `FileSurface.test.tsx`, `SubagentSurface.test.tsx`, live 71px chrome measurement |
| **F9** | P1 | C (C.1–C.3) | Phase 4 | `[NEW] src-tauri/src/settings_store/agent_chat_split.rs`, `[NEW] agentChatSplitStore.ts`, `[NEW] AgentSplitChatPicker.tsx`, `AgentChatPanes.tsx`, `AgentChatPane.tsx`, `AgentChatCenterHeader.tsx`, `AgentTaskHeader.tsx`, `AgentChatSplitter.tsx`, `ProjectChatNavigation.tsx`, `ProjectChatActionPopover.tsx`, `TranscriptSelectionPopover.tsx`, `SideChatChrome.tsx`, `BrowserNewTab.tsx` | `cargo test -p sage settings_store::agent_chat_split`, `AgentChatPanes.test.tsx`, `agentChatSplitStore.test.ts` (no auto-split, concurrent streaming, narrow sleep, archive cleanup), live restart persistence |
| **F10** | P2 | D (D.3) | Phase 3 | `AgentIconRail.tsx`, `agentPanelView.ts`, `[NEW] AgentArchivedChatsView.tsx`, `LeftSidebar.tsx`, `AgentRailSections.tsx`, `TitleBar.tsx`, `ProviderUsageRings.tsx` | `AgentIconRail.test.tsx`, `AgentArchivedChatsView.test.tsx`, `TitleBar.test.tsx`, live rail & popover inspection |
| **F11** | P2 | F (F.1) | Phase 6 | `[NEW] src/domain/modelDisplayName.ts`, `composerModelName.ts`, `AgentRailSections.tsx`, `AgentRailOptionsPopover.tsx`, `SettingsKeyboardPage.tsx`, `keymapDescriptions.ts`, `AgentResourcesPopover.tsx`, `SubagentSurface.tsx`, `AgentTaskSubagentSummary.tsx`, `AgentToolPanel.tsx`, `AgentArtifactCollapsedPane.tsx`, `AgentArtifactPane.tsx`, `AgentArtifactTabStrip.tsx` | `modelDisplayName.test.ts`, copy tests, zero raw `"opus"` / `"Conversations"` / `"Agents"` / `"128 subagents"` in live app |
| **F12** | P1 | B (B.3) | Phase 2 | `useComposerToolbarFit.ts`, `chat-container-controls.css`, `SessionNoticeStripUsageBanner.tsx`, `EditorChatPopover.tsx`, `leanIconNodes3.ts`, `editor-review.css` | `useComposerToolbarFit` tests, live `320px` floating & `360px` docked screenshots (`Opus 5.5 ▾`, PiP icon, `35px` header alignment) |
| **F13** | P2 | E (E.3) | Phase 5 | `TabStrip.tsx`, `useResourceTabStrip.ts`, `[NEW] TabOverflowPicker.tsx`, `[NEW] tabBatchClose.ts`, `[NEW] tabDisambiguation.ts`, `TabContextMenu.tsx`, `SourceChangeRow.tsx`, `source-control-changes.css`, `RightSidebar.tsx`, `AGENTS.md` | `TabStrip.overflow.test.tsx`, `SourceControlInteractions.test.tsx`, live 40-tab & narrow SCM inspection |
| **F14** | P0 | A (A.3) | Phase 1 | `TitleBar.tsx`, `workbench-window-mode.css`, `global.css`, `editor-visual-reference.css`, `composer-surface.css`, `RightSidebar.tsx`, `EditorChatPopover.tsx`, `editorChatPopoverResize.ts`, `editor-review.css`, `SettingsSurface.tsx`, `settingsPageRequest.ts` | `TitleBar.test.tsx`, `RightSidebar.test.tsx`, `SettingsSurface.test.tsx`, `editorReviewFlow.test.tsx`, live Windows UIA tree & keyboard-only walkthrough |
| **F15** | P2 | E (E.2) | Phase 5 | `SettingsSurface.tsx`, `UnifiedSettingsBody.tsx`, `settings-surface.css`, `agent-settings.css`, `editorSettingsCopy.ts` | `SettingsSurface.test.tsx` (zero tautological descriptions), live `1440×900` & `640×720` card measure inspection |
| **F16** | P2 | D (D.3), F (F.2) | Phases 3 & 6 | `AgentResourcesPopover.tsx`, `AgentPaneLauncher.tsx`, `BrowserNewTab.tsx`, `ChatHome.tsx`, `chat-home.css`, `EditorWelcome.tsx`, `editor-interactions.css`, `editorHistory.ts` | `AgentResourcesPopover.test.tsx`, `AgentPaneLauncher.test.tsx`, `ChatHome.test.tsx`, `EditorWelcome.test.tsx`, live empty-state screenshots |
| **F17** | P2 | F (F.3) | Phase 6 | `ChatComposerRegion.tsx`, `composer-surface.css`, `surface.css` | `impeccable detect` -> **0** `nested-cards` findings on `.chat-dock`, live draft & active chat screenshots |
| **F18** | P3 | F (F.3) | Phase 6 | `chat-navigation-surface.css`, `explorer-surface.css`, `editor-visual-reference.css`, `global.css` | `impeccable detect` -> **0** `side-tab` findings, `themeTokens.test.ts` (`--font-size-count: 11px`), live Dark + Light row screenshots |
