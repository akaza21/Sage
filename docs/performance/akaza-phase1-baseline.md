# Akaza Phase 1 Live E2E Verification & WS-6 Performance Baseline

Committed evidence for Workstream 6 (`WS-6`) of [docs/specs/harness-resilience-and-viewmodel.md](../specs/harness-resilience-and-viewmodel.md) and the Phase 2 GPUI comparison baseline in [docs/specs/gpu-native-ui-evaluation.md](../specs/gpu-native-ui-evaluation.md).

All measurements and live turns below were executed against the **real Rust debug backend** (`npm run dev -- --port 4331`, running Vite + `tauri dev --features browser-bridge` in a disposable throwaway profile outside the repository) and **real locally installed harness CLIs** — zero `ui-fixture` mocks were used.

---

## 1. Machine, Toolchain & Checkout Metadata

| Field | Measured Value |
|---|---|
| **Date (Local / UTC)** | `2026-12-11` (`08:20–08:55 +05:30` / `02:50–03:25 UTC`) |
| **Host Machine** | Akaza — Microsoft Windows 11 Home Single Language `10.0.26100` (Build `26100`) |
| **CPU / Memory** | Intel(R) Core(TM) i7-10750H @ 2.60 GHz (6 cores / 12 logical), `15.78 GB` RAM |
| **Git Branch / HEAD** | `t3/gpu-native-ui-evaluation` @ `b9e6a7ba898f54532b8f56ad25d0af1068362332` (+ uncommitted Phase 1 WS-0..WS-5 working tree) |
| **Build Profile** | `target\debug\sage.exe` (`--features browser-bridge`, `dev` unoptimized + debuginfo) |
| **Rust / Cargo** | `rustc 1.97.1 (8bab26f4f 2026-07-14)` / `cargo 1.97.1 (c980f4866 2026-06-30)` |
| **Node / npm** | `v22.23.5` / `9.8.1` |
| **WebView2 Runtime** | Microsoft EdgeWebView2 `158.0.4370.61` |
| **Disposable Profile** | `C:\Users\HP\.cache\sage-dev\t3-gpu-native-ui-evaluation-dabd8a36f9dcbf2d\profile` |
| **Temp E2E Workspace** | `C:\Users\HP\AppData\Local\Temp\sage-akaza-e2e-8c0cab1d` (seeded with `hello.txt`) |

### Installed Harness CLIs Discovered Live

| Harness | Executable Path | Installed Version | Settings → Harnesses Status |
|---|---|---|---|
| **Antigravity** | `C:\Users\HP\AppData\Local\agy\bin\agy.exe` | `v1.5.28` | `Available` |
| **Claude Code** | `C:\Users\HP\.local\bin\claude.exe` | `v2.1.345` | `Ready` (`Signed in.`) |
| **Codex** | `C:\Users\HP\AppData\Roaming\npm\codex.cmd` | `v0.177.0` | `Available` |
| **Pi** | `C:\Users\HP\AppData\Roaming\npm\pi.cmd` | `v1.5.0` | `Available` |

---

## 2. WS-6 Idle Tauri Baseline (Agent Mode, 0 Browser Tabs, 0 Running Turns)

Captured immediately after `sage.exe` finished boot and initial discovery (`2026-12-11T08:28:51+05:30`), walking only the exact `Win32_Process` process tree rooted at `sage.exe` (excluding unrelated OS WebView2 processes).

### Startup & Pairing Timings (Debug Build)

| Metric | Cold Run 1 (`sage.exe` first boot) | Warm Run 3 (`sage.exe` restart) |
|---|---:|---:|
| `SetupStart` | `19 ms` | `16 ms` |
| `DbReady` | `3,353 ms` | `494 ms` |
| `BackendReady` | `3,373 ms` | `513 ms` |
| `WindowBuilt` | `4,634 ms` | `1,352 ms` |
| `NavigationStart` | `5,320 ms` | `1,373 ms` |
| `FirstPaint` (native WebView2) | *(waited for browser bridge tab)* | `4,860 ms` (`process_age + 4,895 ms`) |
| `FirstInteractive` (native WebView2) | *(waited for browser bridge tab)* | `4,889 ms` (`process_age + 4,924 ms`) |
| Playwright Chromium dev-bridge pair + render | `1,704 ms` | `12,455 ms` *(incl. waiting for Tauri dev restart)* |

### Per-PID Idle Memory Breakdown (7 Processes)

| PID | PPID | Process / Role | PrivateMemorySize64 | WorkingSet64 | WorkingSetPrivate |
|---:|---:|---|---:|---:|---:|
| `24960` | `25628` | `sage.exe` (Rust host) | `15.42 MB` (`16,171,008 B`) | `72.57 MB` (`76,091,392 B`) | `13.98 MB` (`14,655,488 B`) |
| `24628` | `24960` | `msedgewebview2.exe` (`browser`) | `33.13 MB` (`34,742,272 B`) | `116.43 MB` (`122,085,376 B`) | `25.14 MB` (`26,357,760 B`) |
| `29644` | `24628` | `msedgewebview2.exe` (`gpu-process`) | `110.56 MB` (`115,933,184 B`) | `88.12 MB` (`92,405,760 B`) | `21.55 MB` (`22,601,728 B`) |
| `5340` | `24628` | `msedgewebview2.exe` (`renderer`) | `23.76 MB` (`24,915,968 B`) | `58.17 MB` (`60,997,632 B`) | `13.56 MB` (`14,217,216 B`) |
| `12480` | `24628` | `msedgewebview2.exe` (`utility`: NetworkService) | `11.45 MB` (`12,001,280 B`) | `38.15 MB` (`40,005,632 B`) | `6.52 MB` (`6,840,320 B`) |
| `3872` | `24628` | `msedgewebview2.exe` (`utility`: StorageService) | `7.59 MB` (`7,958,528 B`) | `20.06 MB` (`21,037,056 B`) | `3.02 MB` (`3,166,208 B`) |
| `10312` | `24628` | `msedgewebview2.exe` (`crashpad-handler`) | `3.65 MB` (`3,825,664 B`) | `18.58 MB` (`19,480,576 B`) | `2.27 MB` (`2,379,776 B`) |
| **Subtotal** | — | **`sage.exe` (1 process)** | **`15.42 MB` (`7.5%`)** | **`72.57 MB`** | **`13.98 MB`** |
| **Subtotal** | — | **`msedgewebview2.exe` (6 processes)** | **`190.14 MB` (`92.5%`)** | **`339.51 MB`** | **`72.06 MB`** |
| **TOTAL** | — | **Idle Tauri Baseline (7 processes)** | **`205.56 MB`** | **`412.09 MB`** | **`86.04 MB`** |

> **Cross-check with Sage's built-in Resource Monitor (`Settings → Resources`):** Reported `411 MB` Resident Memory across `7` processes (`sage.exe` `77.9 MB` + `WebView` 6 processes `334 MB`), matching PowerShell `WorkingSet64` (`412.09 MB`) within `~1 MB`.

---

## 3. WS-6 Active 4-Harness Baseline (After All 4 Harnesses + Split Panes)

Captured at `2026-12-11T08:51:11+05:30` after executing live turns across Codex `0.177.0`, Claude Code `2.1.345` (2 turns incl. workspace edit & approval), Pi `1.5.0`, and Antigravity `1.5.28`, with 2 persistent chats open in split view (`Agy Live Ok` + `Workspace Echo Command Test`). By capture time, Codex and Claude Code had already parked cleanly via idle release (`parked=1` each), while Antigravity (`agy.exe acp` + 2 Sage MCP stdio helpers) and Pi (`node.exe` RPC) remained resident.

### Per-PID Active Memory Breakdown (13 Processes)

| PID | PPID | Process / Role | PrivateMemorySize64 | WorkingSet64 | WorkingSetPrivate |
|---:|---:|---|---:|---:|---:|
| `29928` | `30008` | `sage.exe` (Rust host) | `45.91 MB` (`48,144,384 B`) | `134.62 MB` (`141,160,448 B`) | `27.06 MB` (`28,377,088 B`) |
| `5224` | `27632` | `sage.exe --sage-browser-mcp-stdio` | `1.82 MB` (`1,912,832 B`) | `50.96 MB` (`53,436,416 B`) | `1.18 MB` (`1,236,992 B`) |
| `11708` | `27632` | `sage.exe --agents-mcp-bridge` | `1.85 MB` (`1,937,408 B`) | `51.25 MB` (`53,739,520 B`) | `1.21 MB` (`1,273,856 B`) |
| `13752` | `29928` | `msedgewebview2.exe` (`browser`) | `30.59 MB` (`32,075,776 B`) | `116.87 MB` (`122,544,128 B`) | `20.57 MB` (`21,565,440 B`) |
| `16016` | `13752` | `msedgewebview2.exe` (`gpu-process`) | `108.57 MB` (`113,848,320 B`) | `78.88 MB` (`82,710,528 B`) | `17.11 MB` (`17,944,576 B`) |
| `8632` | `13752` | `msedgewebview2.exe` (`renderer`) | `23.88 MB` (`25,034,752 B`) | `57.18 MB` (`59,957,248 B`) | `11.12 MB` (`11,657,216 B`) |
| `13596` | `13752` | `msedgewebview2.exe` (`utility`: NetworkService) | `10.86 MB` (`11,386,880 B`) | `38.25 MB` (`40,108,032 B`) | `5.11 MB` (`5,361,664 B`) |
| `16460` | `13752` | `msedgewebview2.exe` (`utility`: StorageService) | `7.61 MB` (`7,974,912 B`) | `20.79 MB` (`21,798,912 B`) | `2.75 MB` (`2,883,584 B`) |
| `27828` | `13752` | `msedgewebview2.exe` (`crashpad-handler`) | `2.99 MB` (`3,133,440 B`) | `13.05 MB` (`13,684,736 B`) | `1.41 MB` (`1,474,560 B`) |
| `27632` | `29928` | `agy.exe acp` (Antigravity harness) | `142.49 MB` (`149,409,792 B`) | `196.22 MB` (`205,750,272 B`) | `109.24 MB` (`114,544,640 B`) |
| `22304` | `29928` | `node.exe` (`pi-coding-agent --mode rpc`) | `87.04 MB` (`91,267,072 B`) | `84.79 MB` (`88,911,872 B`) | `48.80 MB` (`51,167,232 B`) |
| `1108` | `27632` | `conhost.exe` (`agy.exe` child) | `1.12 MB` (`1,171,456 B`) | `6.89 MB` (`7,225,344 B`) | `0.77 MB` (`802,816 B`) |
| `29352` | `22304` | `conhost.exe` (`pi` `node.exe` child) | `1.14 MB` (`1,200,128 B`) | `7.11 MB` (`7,450,624 B`) | `0.80 MB` (`835,584 B`) |
| **Subtotal** | — | **`sage.exe` host + MCP helpers (3)** | **`49.59 MB` (`10.6%`)** | **`236.83 MB`** | **`29.45 MB`** |
| **Subtotal** | — | **`msedgewebview2.exe` (6)** | **`184.49 MB` (`39.6%`)** | **`325.02 MB`** | **`58.07 MB`** |
| **Subtotal** | — | **App + WebView2 (excl. harness CLIs)** | **`234.08 MB`** | **`561.85 MB`** | **`87.52 MB`** |
| **Subtotal** | — | **Active Harness Children (`agy`, `pi`, `conhost`)** | **`231.79 MB` (`49.8%`)** | **`295.01 MB`** | **`159.61 MB`** |
| **TOTAL** | — | **Full Active Tree (13 processes)** | **`465.87 MB`** | **`856.86 MB`** | **`247.12 MB`** |

> **Cross-check with Sage's built-in Resource Monitor (`Settings → Resources`):** Reported `842 MB` Resident Memory across `13` processes (`APP + AGENTS` `512 MB`, `HARNESSES` `91.9 MB`, `WEBVIEW` `330 MB`), closely tracking PowerShell `WorkingSet64` (`856.86 MB`).

---

## 4. Live 4-Harness E2E Verification Matrix

| Surface / Harness | Status | Measured Evidence & Observations |
|---|---|---|
| **Codex (`0.177.0`)** | **PASS** | Admitted via floor policy (`NewerThanTested`, NOT locked to `Read-only`). Access popover offers `Read-only`, `Workspace edits`, and `Full access` (`Ask each time` remains omitted → `CODEX_ASK_NATIVE_APPROVAL_PROVEN` stays `false`, as no native approval flow was exposed/proven). Switching to `Workspace edits` triggered the native confirmation dialog (`"Switch to Workspace edits?"`), persisted `Workspace edits`, and completed `"Reply with only the word CODEX_LIVE_OK"` in `6,087 ms` (`Worked for 4s`). Auto-titled `"Instruction Compliance Check"`, rail updated to `Done`/`Completed`. Additive upstream notification `thread/readState/changed` from Codex `0.177.0` degraded gracefully (`WARN` unprojected, zero teardown). |
| **Claude Code (`2.1.345`)** | **PASS** | Multi-turn verified in `Ask each time` mode (`Opus 5.5 · Default`). **Turn 1:** `"Run echo CLAUDE_CMD_OK in the workspace and reply with CLAUDE_LIVE_OK"` completed in `12,150 ms` (`Worked for 7s`); expanded tool row showed readable `Ran echo CLAUDE_CMD_OK` (NOT `Hidden`). **Turn 2:** `"Edit hello.txt to append a second line 'claude-edit-ok'..."` showed a **single** `"Editing files"` row (WS-0/G10 verified — zero duplicate rows!), readable command `Running dir hello.txt; Get-Content hello.txt`, and readable workspace-relative approval card `Edit hello.txt?` (`Allow once` / `Yes, and accept edits for this turn` / `No`). After clicking `Allow once` → `Submit`, edited `hello.txt`, replied `CLAUDE_EDIT_OK`, and rendered `1 file changed +1 -0 Review` with `Mark reviewed` / `Needs follow-up` buttons (`bottom = 727.4px` vs composer `top = 789px`, `+61.6px` clean clearance — WS-0 #1 verified). |
| **Pi (`1.5.0`)** | **VERIFIED LIVE POST-FIX** *(initial Run 3 reproduced 2 findings; #1 verified fail-closed security invariant, #2 fixed & re-verified live in Section 6)* | Pi launched (`node.exe` RPC) and offered `Read-only` + `Workspace edits`. Selected `Workspace edits` (`[PI ACCESS BEFORE SEND] Workspace edits`), sent `"Reply with only the word PI_LIVE_OK"`. Turn failed in `3,072 ms` because no Pi API key is configured on Akaza:<br>1. **Exact `[path] [path]` diagnostic (Verified Security Invariant):** `No API key found for the selected model. Use /login to log into a provider via OAuth or API key. See: [path] [path]`. Verified directly in installed Pi source (`@earendil-works/pi-coding-agent/dist/core/auth-guidance.js:4-10`): Pi emits two **local filesystem paths** (`join(getDocsPath(), "providers.md")` and `join(getDocsPath(), "models.md")` under `C:\Users\HP\AppData\Roaming\npm\...`), confirming C17 that these are local `$HOME` paths, not URLs.<br>2. **`Workspace edits` retention after failed Turn 1 (VERIFIED LIVE POST-FIX):** Initial Run 3 reproduced silent reversion to `Read-only`. Post-fix live re-verification (Section 6, `19-pi-access-retained-dark-1440.png`) confirmed Turn 1 auth failure settled in `2,564 ms` with `Sign in` rail pill and transcript error card while composer access remained **`Workspace edits`** (`data-selected-id="workspaceWrite"`) after an additional `+2.5s` settle check. |
| **Antigravity (`agy 1.5.28`)** | **PASS** | `Gemini 4 Neon · High` in `Auto` mode completed `"Reply with only the word AGY_LIVE_OK"` in `10,660 ms` (`Worked for 3s`), replied `AGY_LIVE_OK`, auto-titled `"Agy Live Ok"`, and updated rail status to `Done`/`Completed`. |
| **Split Chat Panes (`apply_agent_chat_split_intent`)** | **PASS** | Opened 2 persistent chats side-by-side (`Agy Live Ok` + `Workspace Echo Command Test`: `556px` / `556px`, `aria-valuenow="50"`). Dragged `Resize chat panes` splitter `+130px` right → updated to `aria-valuenow="62"` (`690px` / `422px`) and held cleanly after `1.5s` (zero snap-back). Clicked `Swap split chat panes` → left/right swapped cleanly. Clicked `Close ... from split` → returned cleanly to 1 full-width pane (`1,120px`). Zero overflow or clipping. |
| **Rail Status (`ChatRailStatusViewModel`)** | **PASS** | Verified live transitions across all 4 chats: `Awaiting approval` green badge + amber dot during Claude permission prompt, `Sign in` red badge on failed Pi auth, and `Done`/`Completed` timestamps on Codex, Claude, and Antigravity. |
| **Settings → Harnesses & Resources** | **PASS** | All 4 harnesses discovered live with disambiguated ARIA labels (`Set active: Antigravity`, `Configure Antigravity`, `Set active: Claude Code`, `Configure Claude Code`, `Set active: Codex`, `Configure Codex`, `Configure Pi`, etc. — WS-0 #5). Resource timeline rendered 1 initial sample at `19.6px` width inside a `606px` chart (`--chart-slots: 30`) with zero solid-block stretching (WS-0 #4). |
| **Backend Tracing Log Hygiene** | **PARTIAL (1 Open Finding)** | **`ERROR` count: `0`** across all 167 lines of `dev-live-run3.log` and 120 lines of `sage.log`. **`reader.rs` downgrade verified:** both `ACP child root exit observed` (2×) and `ACP stdout EOF observed` (2×) now log at **`DEBUG`** (not `WARN`). **`live_runner.drive.*` count: `0`**. **Open idle-park `WARN` + `ProtocolFailure` finding (2×):** Both idle parks (Codex at `03:16:36Z`, Claude at `03:19:51Z`) succeeded with `parked=1`, `root_exit=Cancelled`, `sage_requested_termination=true`, yet `sage_acp_runtime::process_driver::live_runner::shutdown:112` STILL emitted `WARN ACP runner reached process-tree zero root_exit=Cancelled sage_requested_termination=true stderr_summary=Some(SafeDiagnostic { code: ProtocolFailure, observed_bytes: 0, truncated: false })` without logging line 45 or line 53 (indicating `already_closed == true` with `ShutdownObservability::Failure`). |

### Verbatim Backend Log Excerpts (`sage.log`, Run 3)

```text
2026-12-11T03:13:52.365168Z  WARN sage_binding_codex::incoming: Codex emitted a message Sage does not project codex_method=thread/readState/changed
2026-12-11T03:16:36.218730Z DEBUG sage_acp_runtime::process_driver::reader: ACP child root exit observed root_exit=Cancelled sage_requested_termination=true
2026-12-11T03:16:36.218730Z DEBUG sage_acp_runtime::process_driver::reader: ACP stdout EOF observed
2026-12-11T03:16:36.322322Z  WARN sage_acp_runtime::process_driver::live_runner::shutdown: ACP runner reached process-tree zero root_exit=Cancelled sage_requested_termination=true stderr_summary=Some(SafeDiagnostic { code: ProtocolFailure, observed_bytes: 0, truncated: false })
2026-12-11T03:16:36.323011Z  INFO sage_lib::state: released idle Chats' runtimes parked=1
2026-12-11T03:19:10.987586Z  WARN sage_lib::commands::acp::session_access: Permissive access mode for this turn session_id="session-f6bbb895-f3eb-4123-94a2-c280f30753f0" binding_id="antigravity-acp" mode=Auto session_mode="auto" previous_mode="default" switched=true
2026-12-11T03:19:51.876973Z DEBUG sage_acp_runtime::process_driver::reader: ACP stdout EOF observed
2026-12-11T03:19:51.906500Z DEBUG sage_acp_runtime::process_driver::reader: ACP child root exit observed root_exit=Cancelled sage_requested_termination=true
2026-12-11T03:19:51.944226Z  WARN sage_acp_runtime::process_driver::live_runner::shutdown: ACP runner reached process-tree zero root_exit=Cancelled sage_requested_termination=true stderr_summary=Some(SafeDiagnostic { code: ProtocolFailure, observed_bytes: 0, truncated: false })
2026-12-11T03:19:51.944702Z  INFO sage_lib::state: released idle Chats' runtimes parked=1
```

**Log Counter Summary (Run 3):**
- `ERROR`: **0**
- `WARN`: **4** (1× Codex additive `thread/readState/changed`, 1× Antigravity `Permissive access mode for this turn`, 2× idle-park `ACP runner reached process-tree zero` with `ProtocolFailure`)
- `ACP child root exit observed`: **2** (both `DEBUG`)
- `ACP stdout EOF observed`: **2** (both `DEBUG`)
- `live_runner.drive.*`: **0**
- `released idle Chats' runtimes parked=1`: **2**

---

## 5. Visual UI & Theme Verification Matrix (Desktop `1440×900` & Narrow `820×800`)

All 24 screenshots were saved to `scratch/akaza-live-screenshots/` (outside the repo) and visually inspected via `read_file`. Horizontal overflow (`documentElement.scrollWidth > clientWidth`) was **`false`** across every single view, theme, and viewport tested.

| Surface | Theme | Viewport | Overflow | Visual Inspection Result | Screenshot |
|---|---|---|---:|---|---|
| Initial Agent Shell | Dark | `1440×900` | `false` | Clean layout, crisp contrast, zero console errors. | `00-initial-agent-dark-1440.png` |
| Settings → Harnesses | Dark | `1440×900` | `false` | All 4 CLIs discovered (`v1.5.28`, `v2.1.345`, `v0.177.0`, `v1.5.0`); disambiguated ARIA labels verified. | `01-settings-harnesses-dark-1440.png` |
| Settings → Resources | Dark | `1440×900` | `false` | 1-sample timeline bar renders at `19.6px` (`--chart-slots: 30`), no solid-block stretching (WS-0 #4). | `02-settings-resources-dark-1440.png` |
| Codex Access Popover | Dark | `1440×900` | `false` | Offers `Read-only`, `Workspace edits`, `Full access`. Minor polish note: mode labels truncate (`Worksp...`, `Full acc...`) beside long descriptions. | `03-codex-access-popover-dark-1440.png` |
| Codex Live Turn (`CODEX_LIVE_OK`) | Dark | `1440×900` | `false` | Clean transcript, `Workspace edits` retained, `Worked for 4s`. | `04-codex-live-turn-dark-1440.png` |
| Claude Turn 1 (`CLAUDE_LIVE_OK`) | Dark | `1440×900` | `false` | Clean transcript, readable `Ran echo CLAUDE_CMD_OK` when expanded. | `05-claude-live-turn-dark-1440.png` |
| Claude Turn 2 Approval Card | Dark | `1440×900` | `false` | Single `"Editing files"` row (WS-0/G10), readable `Edit hello.txt?` & `Running dir hello.txt; Get-Content hello.txt`, live `Awaiting approval` rail pill. | `05b-claude-approval-1-dark-1440.png` |
| Claude Turn 2 Edit Summary (Collapsed & Expanded) | Dark | `1440×900` | `false` | `1 file changed +1 -0`, `Mark reviewed` & `Needs follow-up` sit `+61.6px` above composer with zero clipping (WS-0 #1). | `05c-claude-edit-summary-dark-1440.png`, `05d-claude-edit-summary-expanded-dark-1440.png` |
| Pi Access Popover & Failed Turn | Dark | `1440×900` | `false` | Reproduces `See: [path] [path]`, `Sign in` rail pill, and silent `Workspace edits` → `Read-only` reversion. | `06a-pi-access-popover-dark-1440.png`, `06-pi-live-turn-dark-1440.png` |
| Antigravity Live Turn (`AGY_LIVE_OK`) | Dark | `1440×900` | `false` | Clean `Worked for 3s`, `AGY_LIVE_OK`, `Auto`. | `07-agy-live-turn-dark-1440.png` |
| Split Chat Panes (Open, Resized 62%, Swapped) | Dark | `1440×900` | `false` | Side-by-side layout crisp, resize persisted without snap-back, swap clean. | `08-split-panes-dark-1440.png`, `08b-split-panes-resized-dark-1440.png`, `09-split-panes-swapped-dark-1440.png` |
| Split Chat Panes + Access Popover | Dark | `820×800` | `false` | Collapses cleanly to 1 pane + titlebar split switcher pill (`Workspace Echo Co... ⇄ ×`); popover fits in viewport (minor label ellipsis `Accept e...`, `A...`). | `10-split-panes-dark-820.png`, `11-access-popover-dark-820.png` |
| Settings → Harnesses & Resources | Light | `1440×900` | `false` | Crisp contrast, zero clipping. | `12-settings-harnesses-light-1440.png`, `13-settings-resources-light-1440.png` |
| Settings → Resources & Harnesses | Light | `820×800` | `false` | Minor polish note: modal close `×` slightly overlaps the right border of `Search settings` input at `820px`, and `HARNESSES` `2 processes` pill touches column divider. | `14-settings-resources-light-820.png`, `15-settings-harnesses-light-820.png` |
| Split Chat Panes & Access Popover | Light | `1440×900` | `false` | User bubble (`rgb(230, 232, 238)`) clearly distinct from white card (`rgb(255, 255, 255)`) — WS-0 #2 verified. | `16-split-panes-light-1440.png`, `17-access-popover-light-1440.png` |
| Split Chat Panes (Collapsed Narrow) | Light | `820×800` | `false` | Clean narrow layout, crisp Light user bubble contrast, zero overflow. | `18-split-panes-light-820.png` |

### Summary of Open Follow-Ups Discovered During Live E2E & Resolutions

1. **Pi (`1.5.0`) `See: [path] [path]` (Verified Security Invariant):** Confirmed raw input is two local `$HOME` doc paths from `@earendil-works/pi-coding-agent/dist/core/auth-guidance.js` (`providers.md`, `models.md`) rather than URLs (confirming C17). `crates/sage-acp-core/src/redaction/corpus_data.rs` explicitly mandates redacting local OS paths in `PathMode::Diagnostic` to `[path]` to prevent leaking local usernames/filesystem layouts; kept fail-closed by design.
2. **Pi (`1.5.0`) `Workspace edits` → `Read-only` silent reversion (VERIFIED LIVE POST-FIX):** Root cause was `ChatAccessView.tsx` falling through to `ChatAccessDraftSelection` whenever `sessionConfig == null` even though `page.currentSessionId` held a live Pi session (`pi-rpc` has no ACP `session.modes`). Fixed by plumbing `liveSessionId` from `useChatSurfaceModel.ts` through `ChatHarnessControls.tsx` / `ChatAccessView.tsx` into `LiveChatAccess` with regression coverage in `ComposerAccessAfterFailure.test.tsx`, and re-verified live against the real debug backend in Section 6 (`19-pi-access-retained-dark-1440.png`).
3. **Idle-park `WARN` + `ProtocolFailure` (FIXED post-capture):** Root cause was `crates/sage-acp-runtime/src/process_driver/live_runner.rs::requested_shutdown` returning `TreeExit::ParentShutdown` instead of `TreeExit::Cancelled` when `state` was already `FirstTurnWorkerState::Closed` (causing `shutdown_observability` to classify clean idle parks as `Failure`). Fixed to return `TreeExit::Cancelled` for `FirstTurnWorkerState::Closed` in `requested_shutdown` (preserving `observability.rs:131-142` unsolicited-exit recovery green) with a direct `requested_shutdown(TestWorkerState::Closed, ...)` reproducer in `cancel_shutdown_tests.rs`.
4. **Minor UI Polish:**
   - **Access selector popover label truncation (`03`, `06a`, `11`, `17`) (VERIFIED LIVE POST-FIX):** Raised `.composer-access-menu .composer-access-menu__option` specificity in `src/styles/harness-picker.css` so its 2-row grid layout is not overridden by `.menu-item`'s `display: flex`. Re-verified live across all 4 viewport×theme combinations (`1440×900` & `820×800`, Dark & Light) for both Codex and Claude Code in Section 6 (`20`–`23`).
   - **Settings modal at narrow `820×800` (`14`, `15`) (Non-blocking follow-up):** Top-right modal close `×` slightly overlaps the right border of `Search settings`, and the `HARNESSES 2 processes` pill crowds its card divider.

---

## 6. Post-Fix Live Re-Verification (B2)

Executed against the **real Rust debug backend** (`npm run dev -- --port 4331`, disposable profile `C:\Users\HP\.cache\sage-dev\t3-gpu-native-ui-evaluation-dabd8a36f9dcbf2d\profile`, zero `ui-fixture` mocks) to verify the Pi access retention fix and the access popover CSS specificity fix live.

- **Date / Timestamp (Local / UTC):** `2026-12-11` (`09:44:22–09:47:17 +05:30` / `04:14:22–04:17:17 UTC`)
- **Console Errors / Uncaught Page Errors:** **`0`** / **`0`**
- **Screenshots (`19`–`23`):** Saved in `scratch/akaza-live-screenshots/` (outside repo) and visually inspected via `read_file`.

| Check | Harness & Surface | Theme / Viewport | Measured Programmatic Evidence | Overflow / In-Viewport | Console Errors | Screenshot |
|---|---|---|---|---|---:|---|
| **Pi Access Retention (Post-Failure)** | **Pi (`1.5.0`)** — Turn 1 `"Reply with only the word PI_LIVE_OK"` | Dark / `1440×900` | Initial: `Read-only` → Before send: **`Workspace edits`** (`workspaceWrite`) → Turn 1 auth error settled in `2,564 ms` (`Sign in` rail pill + `No API key found... See: [path] [path]` card visible) → After failure (`+2.5s`): **`Workspace edits`** (`workspaceWrite`, retained, zero reversion). | `overflow: false` | `0` | `19-pi-access-retained-dark-1440.png` |
| **Access Popover CSS (Desktop Dark)** | **Claude Code** (5 options: `Ask each time`, `Accept edits`, `Plan`, `Auto`, `Bypass permissions`) & **Codex** (3 options: `Read-only`, `Workspace edits`, `Full access`) | Dark / `1440×900` | Every `.composer-access-menu__option` computed `display: grid` (`14px 350px 14px`), 2-row layout (`true`), every label `scrollWidth = 350` vs `clientWidth = 350` (**0 truncated**). Popover rect: Claude `[765, 550.5, 1185, 841]` (`420×290.5`), Codex `[765, 652.5, 1185, 841]` (`420×188.5`). | `overflow: false`, `withinViewport: true` | `0` | `20-access-popover-fixed-dark-1440.png` |
| **Access Popover CSS (Narrow Dark)** | **Claude Code** (5 options) & **Codex** (3 options) | Dark / `820×800` | Every option `display: grid` (`14px 350px 14px`), 2-row layout (`true`), every label `scrollWidth = 350` vs `clientWidth = 350` (**0 truncated**). Popover rect: Claude `[328, 476.5, 748, 767]` (`420×290.5`), Codex `[328, 552.5, 748, 741]` (`420×188.5`). | `overflow: false`, `withinViewport: true` | `0` | `21-access-popover-fixed-dark-820.png` |
| **Access Popover CSS (Desktop Light)** | **Claude Code** (5 options) & **Codex** (3 options) | Light / `1440×900` | Every option `display: grid` (`14px 350px 14px`), 2-row layout (`true`), every label `scrollWidth = 350` vs `clientWidth = 350` (**0 truncated**). Popover rect: Claude `[765, 550.5, 1185, 841]` (`420×290.5`), Codex `[765, 652.5, 1185, 841]` (`420×188.5`). Crisp Light contrast on white card. | `overflow: false`, `withinViewport: true` | `0` | `22-access-popover-fixed-light-1440.png` |
| **Access Popover CSS (Narrow Light)** | **Claude Code** (5 options) & **Codex** (3 options) | Light / `820×800` | Every option `display: grid` (`14px 350px 14px`), 2-row layout (`true`), every label `scrollWidth = 350` vs `clientWidth = 350` (**0 truncated**). Popover rect: Claude `[328, 476.5, 748, 767]` (`420×290.5`), Codex `[328, 552.5, 748, 741]` (`420×188.5`). Crisp Light contrast, zero clipping. | `overflow: false`, `withinViewport: true` | `0` | `23-access-popover-fixed-light-820.png` |
